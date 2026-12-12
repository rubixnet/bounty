//! `traction-daemon submit --project <id>`: sends one Project's Audit Bundle
//! to the server (Step 4, S3a, `docs/protocol.md` section 5).
//!
//! 1. Exports the `.traction-bundle` archive (spec choice D: the server
//!    accepts only the archive) with the same read-only export as
//!    `export-bundle`, in memory.
//! 2. `POST /v1/bundles` (device token) returns `{bundle_id, put_url}`.
//! 3. `PUT`s the bytes to `put_url`: the presigned URL carries its own
//!    authority, so the device token is **never** sent to the blob store.
//! 4. `POST /v1/bundles/{id}/complete` (device token). The server verifies
//!    and triages; the submitter is only told the bundle was received.
//!
//! The token and the bundle bytes are never printed or logged.
//!
//! `submit --review --project <id> [--no-browser] [--port <n>]` instead
//! opens the Review & Redact page of the **running** daemon (Step 3 S4): it
//! asks the daemon over the bus (bearer token) for a one-time code, builds
//! `http://127.0.0.1:<port>/submit?k=<code>`, checks that URL with
//! [`traction_core::secure_http_url`] here at the call site (refusing, exit
//! 1, if it fails) and only then hands it to [`crate::login::open_in_browser`].
//! `--no-browser` prints the URL instead. The page's **Submit** runs
//! [`submit_archive`] on the archive its **Export** wrote.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use traction_core::sync::codes::UNANCHORED_TAIL_TOO_LARGE;
use traction_core::sync::{
    BundleCompleteResponse, BundleStartRequest, BundleStartResponse, ErrorBody,
};

use crate::audit::{Container, Outcome, export_bundle_bytes};
use crate::clock::now_ms;
use crate::sync::{SERVER_TOKEN_FILE, SERVER_URL_FILE, post_json};

/// Network timeout of each step (the upload may carry up to 64 MB).
pub const SUBMIT_TIMEOUT: Duration = Duration::from_secs(120);

const USAGE: &str = "usage: traction-daemon submit --project <project_id> [--data-dir <path>]\n       \
    traction-daemon submit --review --project <project_id> [--no-browser] [--port <n>] \
    [--data-dir <path>]";
/// How long the daemon gets to issue a review code.
const REVIEW_CODE_TIMEOUT: Duration = Duration::from_secs(5);
/// The value-free refusal when the review URL fails the URL policy.
const INSECURE_REVIEW_URL: &str =
    "refusing to open the review page: its URL is not loopback http:// or https://";
const UNANCHORED_TAIL_HELP: &str = concat!(
    "Too many Sealed Windows are waiting to sync. Reconnect and keep Traction running until ",
    "it syncs. Run `traction-daemon submit --review --project <project_id>` for this Project, ",
    "review the Frames, export a fresh bundle, and submit it. Your previous Redactions are saved."
);

fn read_trimmed(dir: &Path, name: &str, what: &str) -> Result<String, String> {
    std::fs::read_to_string(dir.join(name))
        .map(|t| t.trim().to_owned())
        .ok()
        .filter(|t| !t.is_empty())
        .ok_or_else(|| format!("{what} is missing; run `traction-daemon login` first"))
}

/// `PUT` with no credentials and no redirects.
fn put_bytes(url: &str, bytes: &[u8]) -> Result<u16, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(SUBMIT_TIMEOUT))
        .build()
        .into();
    let response = agent
        .put(url)
        .header("content-type", "application/zstd")
        .send(bytes)
        .map_err(|e| e.to_string())?;
    Ok(response.status().as_u16())
}

/// Runs the whole submission; returns the bundle id.
pub fn submit_project(data_dir: &Path, project_id: &str) -> Result<String, String> {
    let server = Server::load(data_dir)?;
    // Frames of this Project are not expired while the submission runs.
    let _pending =
        crate::capture::retention::PendingSubmission::begin(data_dir, project_id, now_ms())
            .map_err(|e| format!("cannot mark the submission pending: {e}"))?;
    let (bytes, _) = export_bundle_bytes(data_dir, project_id, Container::Archive, now_ms())
        .map_err(|e| e.to_string())?;
    server
        .send(project_id, &bytes)
        .map_err(|error| match error {
            SubmitError::UnanchoredTail => UNANCHORED_TAIL_HELP.to_owned(),
            SubmitError::Other(message) => message,
        })
}

/// Submits an archive already exported (the `/submit` page's **Submit**,
/// after its **Export**); returns the bundle id.
pub(crate) fn submit_archive(
    data_dir: &Path,
    project_id: &str,
    bytes: &[u8],
) -> Result<String, SubmitError> {
    let server = Server::load(data_dir)?;
    let _pending =
        crate::capture::retention::PendingSubmission::begin(data_dir, project_id, now_ms())
            .map_err(|e| format!("cannot mark the submission pending: {e}"))?;
    server.send(project_id, bytes)
}

pub(crate) enum SubmitError {
    UnanchoredTail,
    Other(String),
}

impl From<String> for SubmitError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

/// The paired server (`login` wrote both files).
struct Server {
    base: String,
    token: String,
}

impl Server {
    fn load(data_dir: &Path) -> Result<Self, String> {
        let base = read_trimmed(data_dir, SERVER_URL_FILE, "the server URL")?;
        let token = read_trimmed(data_dir, SERVER_TOKEN_FILE, "the device token")?;
        Ok(Self {
            base: base.trim_end_matches('/').to_owned(),
            token,
        })
    }

    /// Steps 2-4 of the module docs.
    fn send(&self, project_id: &str, bytes: &[u8]) -> Result<String, SubmitError> {
        let (base, token) = (self.base.as_str(), self.token.as_str());

        let request = serde_json::to_vec(&BundleStartRequest {
            project_id: project_id.to_owned(),
            size_bytes: bytes.len() as u64,
        })
        .map_err(|e| e.to_string())?;
        let started = post_json(
            &format!("{base}/v1/bundles"),
            Some(token),
            &request,
            SUBMIT_TIMEOUT,
        )?;
        if started.status != 200 {
            return Err(refusal_message(started.status, &started.body).into());
        }
        let started: BundleStartResponse = serde_json::from_slice(&started.body)
            .map_err(|_| "the server's answer was not understood".to_owned())?;

        let status = put_bytes(&started.put_url, bytes)?;
        if status != 200 {
            return Err(format!("the upload was refused ({status})").into());
        }

        let done = post_json(
            &format!("{base}/v1/bundles/{}/complete", started.bundle_id),
            Some(token),
            b"",
            SUBMIT_TIMEOUT,
        )?;
        if done.status != 200 {
            return Err(completion_refusal(done.status, &done.body));
        }
        let done: BundleCompleteResponse = serde_json::from_slice(&done.body)
            .map_err(|_| "the server's answer was not understood".to_owned())?;
        Ok(done.bundle_id)
    }
}

fn completion_refusal(status: u16, body: &[u8]) -> SubmitError {
    if status == 409
        && serde_json::from_slice::<ErrorBody>(body)
            .is_ok_and(|body| body.error == UNANCHORED_TAIL_TOO_LARGE)
    {
        return SubmitError::UnanchoredTail;
    }
    SubmitError::Other(format!(
        "the server could not complete the submission ({status}){}",
        error_code(body)
    ))
}

/// What `POST /v1/bundles` refusing means for the user. The two Submission
/// Eligibility codes (ADR 0002) get a sentence saying what to do; anything
/// else keeps the generic status and code.
fn refusal_message(status: u16, body: &[u8]) -> String {
    let code = serde_json::from_slice::<traction_core::sync::ErrorBody>(body)
        .map(|e| e.error)
        .unwrap_or_default();
    match (status, code.as_str()) {
        (422, "not_linked") => "this Project is not linked to a GitHub repository, so it cannot \
            be submitted; tracking is unaffected. Link it to a public repository you can push \
            to, then submit again"
            .to_owned(),
        (422, "repo_not_public") => "this Project's GitHub repository is private, so it cannot \
            be submitted; tracking is unaffected. Make the repository public (or link a \
            public one), then submit again"
            .to_owned(),
        _ => format!(
            "the server refused the submission ({status}){}",
            error_code(body)
        ),
    }
}

/// `: <code>` from an `{"error": "<code>"}` body, or nothing.
fn error_code(body: &[u8]) -> String {
    serde_json::from_slice::<traction_core::sync::ErrorBody>(body)
        .map(|e| format!(": {}", e.error))
        .unwrap_or_default()
}

/// `http://127.0.0.1:<port>/submit?k=<code>`.
pub(crate) fn review_url(port: u16, code: &str) -> String {
    format!(
        "http://127.0.0.1:{port}{}?k={code}",
        crate::review::SUBMIT_PATH
    )
}

/// Checks `url` with [`traction_core::secure_http_url`] and only then hands
/// it to `opener`. A refused URL never reaches the opener.
pub(crate) fn open_review(url: &str, opener: &dyn Fn(&str)) -> Result<(), String> {
    if !traction_core::secure_http_url(url) {
        return Err(INSECURE_REVIEW_URL.to_owned());
    }
    opener(url);
    Ok(())
}

/// Asks the running daemon on `port` for a one-time review code.
fn request_review_code(data_dir: &Path, port: u16, project_id: &str) -> Result<String, String> {
    let token = std::fs::read_to_string(data_dir.join(crate::token::TOKEN_FILE))
        .map(|t| t.trim().to_owned())
        .map_err(|_| "cannot read the daemon token; is the daemon set up?".to_owned())?;
    let body = serde_json::to_vec(&serde_json::json!({ "project_id": project_id }))
        .map_err(|e| e.to_string())?;
    let reply = post_json(
        &format!("http://127.0.0.1:{port}{}", crate::review::REVIEW_CODE_PATH),
        Some(&token),
        &body,
        REVIEW_CODE_TIMEOUT,
    )
    .map_err(|_| format!("the daemon is not answering on 127.0.0.1:{port}; start it first"))?;
    match reply.status {
        200 => {}
        422 => return Err("unknown project id".to_owned()),
        status => return Err(format!("the daemon refused the review ({status})")),
    }
    let code = serde_json::from_slice::<serde_json::Value>(&reply.body)
        .ok()
        .and_then(|v| v["code"].as_str().map(str::to_owned))
        .filter(|c| c.len() == 32 && c.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| "the daemon's answer was not understood".to_owned())?;
    Ok(code)
}

/// `submit --project <id> [--data-dir <path>]`, or with `--review`.
pub fn run_submit(mut args: impl Iterator<Item = OsString>) -> Result<Outcome, String> {
    let (mut project, mut data_dir) = (None::<String>, None::<PathBuf>);
    let (mut review, mut open_browser, mut port) = (false, true, crate::config::DEFAULT_HTTP_PORT);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--review") => review = true,
            Some("--no-browser") => open_browser = false,
            Some("--port") => {
                port = args
                    .next()
                    .and_then(|v| v.into_string().ok())
                    .and_then(|v| v.parse().ok())
                    .ok_or(USAGE)?;
            }
            Some("--project") => {
                project = Some(
                    args.next()
                        .and_then(|v| v.into_string().ok())
                        .ok_or(USAGE)?,
                );
            }
            Some("--data-dir") => data_dir = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            _ => return Err(USAGE.to_owned()),
        }
    }
    let project = project.ok_or(USAGE)?;
    let data_dir = match data_dir {
        Some(dir) => dir,
        None => crate::DaemonConfig::default_for_user()
            .map(|config| config.data_dir)
            .map_err(|e| e.to_string())?,
    };
    if review {
        let code = request_review_code(&data_dir, port, &project)?;
        let url = review_url(port, &code);
        if !open_browser {
            // Checked the same way before it is shown.
            open_review(&url, &|_| {})?;
            return Ok(Outcome {
                stdout: format!("{url}\n"),
                code: 0,
            });
        }
        open_review(&url, &crate::login::open_in_browser)?;
        return Ok(Outcome {
            stdout: "opened the review page in your browser (the link works once, for 60 s)\n"
                .to_owned(),
            code: 0,
        });
    }
    let id = submit_project(&data_dir, &project)?;
    Ok(Outcome {
        stdout: format!("submitted {project} (bundle {id})\n"),
        code: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> impl Iterator<Item = OsString> {
        list.iter()
            .map(OsString::from)
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn the_project_flag_is_required_and_unknown_flags_are_refused() {
        assert_eq!(run_submit(args(&[])).unwrap_err(), USAGE);
        assert_eq!(run_submit(args(&["--project"])).unwrap_err(), USAGE);
        assert_eq!(run_submit(args(&["--bogus", "x"])).unwrap_err(), USAGE);
    }

    #[test]
    fn without_login_it_says_so_and_sends_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let error = submit_project(dir.path(), "dir:x").unwrap_err();
        assert!(error.contains("login"), "{error}");
    }

    #[test]
    fn a_non_loopback_http_review_url_is_refused_before_the_opener() {
        let opened = std::cell::Cell::new(0);
        let opener = |_: &str| opened.set(opened.get() + 1);
        for url in [
            "http://example.com/submit?k=00",
            "http://192.168.1.2:41937/submit?k=00",
            "javascript:alert(1)",
        ] {
            assert_eq!(
                open_review(url, &opener).unwrap_err(),
                INSECURE_REVIEW_URL,
                "{url}"
            );
        }
        assert_eq!(opened.get(), 0, "the opener was never reached");
        let url = review_url(41937, &"ab".repeat(16));
        assert_eq!(
            url,
            format!("http://127.0.0.1:41937/submit?k={}", "ab".repeat(16))
        );
        open_review(&url, &opener).unwrap();
        assert_eq!(opened.get(), 1);
    }

    #[test]
    fn review_flags_parse_and_a_stopped_daemon_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(crate::token::TOKEN_FILE), "t").unwrap();
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port().to_string();
        drop(free);
        let error = run_submit(args(&[
            "--review",
            "--project",
            "dir:x",
            "--no-browser",
            "--port",
            &port,
            "--data-dir",
            dir.path().to_str().unwrap(),
        ]))
        .unwrap_err();
        assert!(error.contains("not answering"), "{error}");
        assert_eq!(
            run_submit(args(&["--review", "--project", "x", "--port", "nan"])).unwrap_err(),
            USAGE
        );
    }

    #[test]
    fn eligibility_refusals_are_explained_and_other_refusals_keep_their_code() {
        let not_linked = refusal_message(422, br#"{"error":"not_linked"}"#);
        assert!(not_linked.contains("not linked"), "{not_linked}");
        let private = refusal_message(422, br#"{"error":"repo_not_public"}"#);
        assert!(private.contains("private"), "{private}");
        assert!(private.contains("public"), "{private}");
        // Not an eligibility code, or not a 422: the generic message.
        assert_eq!(
            refusal_message(422, br#"{"error":"bad_length"}"#),
            "the server refused the submission (422): bad_length"
        );
        assert_eq!(
            refusal_message(500, br#"{"error":"not_linked"}"#),
            "the server refused the submission (500): not_linked"
        );
        assert_eq!(
            refusal_message(502, b"<html>"),
            "the server refused the submission (502)"
        );
    }

    #[test]
    fn an_error_body_surfaces_only_its_code() {
        assert_eq!(error_code(br#"{"error":"bad_length"}"#), ": bad_length");
        assert_eq!(error_code(b"<html>"), "");
    }

    #[test]
    fn an_over_limit_completion_has_sync_and_fresh_export_guidance() {
        let body = br#"{"error":"unanchored_tail_too_large"}"#;
        assert!(matches!(
            completion_refusal(409, body),
            SubmitError::UnanchoredTail
        ));
        assert!(matches!(
            completion_refusal(500, body),
            SubmitError::Other(_)
        ));
        assert!(matches!(
            completion_refusal(409, br#"{"error":"not_uploaded"}"#),
            SubmitError::Other(_)
        ));
        for action in [
            "until it syncs",
            "submit --review",
            "review the Frames",
            "export a fresh bundle",
            "submit it",
            "Redactions are saved",
        ] {
            assert!(UNANCHORED_TAIL_HELP.contains(action));
        }
    }
}
