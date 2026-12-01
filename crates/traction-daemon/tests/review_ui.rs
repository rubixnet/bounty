//! Seam (spec "Testing seams", S4): the Review & Redact page at `/submit`
//! through the daemon's real HTTP server, its session cookie and the
//! browser-facing JSON API, on a data folder holding real sealed Frames. No
//! real browser: every request is raw HTTP, as a browser would send it.

mod common;

use std::time::Duration;

use common::chain::ALPHA;
use common::frames::seed_sealed_frames;
use common::{BusCaller, BusResponse, TestDaemon};

/// Frames in the rig: two per sealed window over three windows.
const N: usize = 6;

/// A running daemon on a data folder holding `N` sealed real Frames.
struct Rig {
    daemon: TestDaemon,
    ids: Vec<String>,
}

impl Rig {
    fn new() -> Self {
        Self::with(|_| {})
    }

    fn with(adjust: impl Fn(&mut traction_daemon::DaemonConfig)) -> Self {
        let mut daemon = TestDaemon::start_with(&adjust);
        daemon.shutdown();
        let ids = seed_sealed_frames(daemon.data_dir(), N);
        daemon.restart_in_place(&adjust);
        Self { daemon, ids }
    }

    fn caller(&self) -> BusCaller {
        self.daemon.caller()
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.daemon.addr().port())
    }

    /// `POST /v1/review` with the bearer token: a fresh one-time code.
    fn code(&self) -> String {
        let response = self
            .caller()
            .request("POST", "/v1/review")
            .body(serde_json::json!({ "project_id": ALPHA }).to_string())
            .send();
        assert_eq!(response.status, 200, "{response:?}");
        let value: serde_json::Value = serde_json::from_str(&response.body).unwrap();
        let code = value["code"].as_str().unwrap().to_owned();
        assert_eq!(code.len(), 32, "128 bits, hex");
        assert!(code.bytes().all(|b| b.is_ascii_hexdigit()));
        code
    }

    /// A browser-like request: valid `Host`, no bearer token.
    fn browser(&self, method: &str, path: &str) -> common::BusRequest {
        self.caller()
            .request(method, path)
            .without_header("Authorization")
    }

    /// Redeems `code`; returns the response.
    fn redeem(&self, code: &str) -> BusResponse {
        self.browser("GET", &format!("/submit?k={code}")).send()
    }

    /// A new session: the `name=value` part of its cookie.
    fn session(&self) -> String {
        let response = self.redeem(&self.code());
        assert_eq!(response.status, 303, "{response:?}");
        cookie_pair(&response)
    }
}

/// The `name=value` of a response's `Set-Cookie`.
fn cookie_pair(response: &BusResponse) -> String {
    let cookie = response.header("set-cookie").expect("a session cookie");
    cookie.split(';').next().unwrap().trim().to_owned()
}

#[test]
fn a_code_is_single_use_and_becomes_a_strict_session_cookie() {
    let rig = Rig::new();
    let code = rig.code();

    let first = rig.redeem(&code);
    assert_eq!(first.status, 303, "{first:?}");
    assert_eq!(first.header("location"), Some("/submit"));
    let cookie = first.header("set-cookie").unwrap();
    for attribute in [
        "HttpOnly",
        "SameSite=Strict",
        "Path=/submit",
        "Max-Age=1800",
    ] {
        assert!(cookie.contains(attribute), "{cookie} lacks {attribute}");
    }
    let pair = cookie_pair(&first);
    assert!(!pair.contains(&code), "the cookie is not the code");

    // Single use: the same code again gets only the "run the command" page.
    let again = rig.redeem(&code);
    assert_eq!(again.status, 401, "{again:?}");
    assert!(again.header("set-cookie").is_none());
    assert!(again.body.contains("traction-daemon submit --review"));

    // The cookie opens the page.
    let page = rig.browser("GET", "/submit").header("Cookie", &pair).send();
    assert_eq!(page.status, 200, "{page:?}");
    assert!(page.body.contains("<title>"), "{}", page.body);
    let _ = &rig.ids;
}

#[test]
fn an_unredeemed_code_and_an_old_cookie_both_expire() {
    let rig = Rig::with(|config| {
        let mut review = traction_daemon::ReviewSettings::default();
        review.code_ttl = Duration::from_millis(300);
        review.session_ttl = Duration::from_millis(900);
        config.review = review;
    });
    let late = rig.code();
    let pair = rig.session();
    assert_eq!(
        rig.browser("GET", "/submit/api/frames")
            .header("Cookie", &pair)
            .send()
            .status,
        200
    );
    std::thread::sleep(Duration::from_millis(1000));

    let redeemed = rig.redeem(&late);
    assert_eq!(redeemed.status, 401, "the code expired: {redeemed:?}");
    let old = rig
        .browser("GET", "/submit/api/frames")
        .header("Cookie", &pair)
        .send();
    assert_eq!(old.status, 401, "the cookie expired: {old:?}");
    assert!(old.body.contains("traction-daemon submit --review"));
}

#[test]
fn no_cookie_a_foreign_origin_or_a_bad_host_is_refused() {
    let rig = Rig::new();
    let pair = rig.session();

    // No session: only the "run the command" page, on every route.
    for path in ["/submit", "/submit/api/frames", "/submit/app.js"] {
        let response = rig.browser("GET", path).send();
        assert_eq!(response.status, 401, "{path}: {response:?}");
        assert!(response.body.contains("traction-daemon submit --review"));
        assert!(!response.body.contains(&rig.ids[0]), "{path}");
    }
    let frame = format!("/submit/api/frames/{}", rig.ids[0]);
    let response = rig.browser("GET", &frame).send();
    assert_eq!(response.status, 401);
    assert!(!response.bytes.starts_with(b"RIFF"));
    let response = rig
        .browser("POST", "/submit/api/redact")
        .header("Origin", &rig.origin())
        .body(serde_json::json!({"frame_ids": [rig.ids[0]], "confirm": true}).to_string())
        .send();
    assert_eq!(
        response.status, 403,
        "the own Origin needs a session: {response:?}"
    );

    // A foreign Origin, even with a valid cookie.
    for origin in ["https://evil.example", "null", "http://127.0.0.1:1"] {
        let response = rig
            .browser("GET", "/submit/api/frames")
            .header("Cookie", &pair)
            .header("Origin", origin)
            .send();
        assert_eq!(response.status, 403, "{origin}: {response:?}");
        assert!(response.body.contains("forbidden_origin"));
    }

    // A rebinding Host, even with a valid cookie.
    let response = rig
        .browser("GET", "/submit/api/frames")
        .header("Cookie", &pair)
        .header("Host", "evil.example")
        .send();
    assert_eq!(response.status, 403, "{response:?}");
    assert!(response.body.contains("forbidden_host"));

    // A state change without the page's own Origin.
    let response = rig
        .browser("POST", "/submit/api/export")
        .header("Cookie", &pair)
        .send();
    assert_eq!(response.status, 403, "{response:?}");

    // The same session with the own Origin works.
    let response = rig
        .browser("GET", "/submit/api/frames")
        .header("Cookie", &pair)
        .header("Origin", &rig.origin())
        .send();
    assert_eq!(response.status, 200, "{response:?}");
}

#[test]
fn a_code_needs_the_bearer_token_and_a_known_project() {
    let rig = Rig::new();
    let no_token = rig
        .browser("POST", "/v1/review")
        .body(serde_json::json!({ "project_id": ALPHA }).to_string())
        .send();
    assert_eq!(no_token.status, 401, "{no_token:?}");
    let unknown = rig
        .caller()
        .request("POST", "/v1/review")
        .body(serde_json::json!({ "project_id": "dir:nobody" }).to_string())
        .send();
    assert_eq!(unknown.status, 422, "{unknown:?}");
    assert!(unknown.body.contains("unknown_project"));
}

#[cfg(unix)]
#[test]
fn the_page_is_not_served_over_the_unix_socket() {
    let rig = Rig::new();
    let pair = rig.session();
    let response = rig
        .caller()
        .via_socket(rig.daemon.socket_path())
        .request("GET", "/submit")
        .without_header("Authorization")
        .header("Cookie", &pair)
        .send();
    assert_eq!(response.status, 404, "{response:?}");
}

impl Rig {
    /// A JSON request carrying the session cookie and the page's Origin.
    fn page(&self, pair: &str, method: &str, path: &str) -> common::BusRequest {
        self.browser(method, path)
            .header("Cookie", pair)
            .header("Origin", &self.origin())
    }

    fn filmstrip(&self, pair: &str) -> serde_json::Value {
        let response = self.page(pair, "GET", "/submit/api/frames").send();
        assert_eq!(response.status, 200, "{response:?}");
        serde_json::from_str(&response.body).unwrap()
    }
}

#[test]
fn frames_are_decrypted_per_request_and_never_stored_by_the_browser() {
    let rig = Rig::new();
    let pair = rig.session();

    let strip = rig.filmstrip(&pair);
    let listed: Vec<&str> = strip["frames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["frame_id"].as_str().unwrap())
        .collect();
    assert_eq!(listed, rig.ids, "every sealed Frame, oldest first");

    for id in &rig.ids {
        let response = rig
            .page(&pair, "GET", &format!("/submit/api/frames/{id}"))
            .send();
        assert_eq!(response.status, 200, "{id}");
        assert_eq!(response.header("cache-control"), Some("no-store"), "{id}");
        assert_eq!(response.header("content-type"), Some("image/webp"));
        let (webp, salt) = common::frames::pixels(rig.daemon.data_dir(), id);
        assert_eq!(response.bytes, webp, "the decrypted WebP, nothing more");
        assert!(!common::frames::contains(&response.bytes, &salt));
    }
    // Every other answer under /submit is no-store too.
    for path in ["/submit", "/submit/app.js", "/submit/api/frames"] {
        let response = rig.page(&pair, "GET", path).send();
        assert_eq!(response.header("cache-control"), Some("no-store"), "{path}");
    }
    let missing = rig
        .page(&pair, "GET", "/submit/api/frames/../../vault.key")
        .send();
    assert_ne!(missing.status, 200, "{missing:?}");
}

/// Gate 2 through the HTTP API: the same result as the CLI's
/// `gate_2_redacting_three_frames_removes_every_byte_of_them`.
#[test]
fn gate_2_via_the_api_redacting_three_frames_removes_every_byte_of_them() {
    let rig = Rig::new();
    let dir = rig.daemon.data_dir().to_path_buf();
    let pair = rig.session();
    let redact: Vec<String> = [0usize, 3, 5].iter().map(|i| rig.ids[*i].clone()).collect();
    let secrets: Vec<(Vec<u8>, Vec<u8>)> = redact
        .iter()
        .map(|id| common::frames::pixels(&dir, id))
        .collect();

    // Without the explicit confirmation nothing happens.
    let unconfirmed = rig
        .page(&pair, "POST", "/submit/api/redact")
        .body(serde_json::json!({"frame_ids": redact, "confirm": false}).to_string())
        .send();
    assert_eq!(unconfirmed.status, 400, "{unconfirmed:?}");
    assert!(unconfirmed.body.contains("confirmation_required"));
    assert!(traction_daemon::frame_path(&dir, &redact[0]).exists());
    // An unknown id redacts nothing.
    let unknown = rig
        .page(&pair, "POST", "/submit/api/redact")
        .body(
            serde_json::json!({"frame_ids": [redact[0], "1800000000000-99"], "confirm": true})
                .to_string(),
        )
        .send();
    assert_eq!(unknown.status, 422, "{unknown:?}");
    assert!(traction_daemon::frame_path(&dir, &redact[0]).exists());

    let applied = rig
        .page(&pair, "POST", "/submit/api/redact")
        .body(serde_json::json!({"frame_ids": redact, "confirm": true}).to_string())
        .send();
    assert_eq!(applied.status, 200, "{applied:?}");
    for id in &redact {
        assert!(
            !traction_daemon::frame_path(&dir, id).exists(),
            "{id} is gone"
        );
        let gone = rig
            .page(&pair, "GET", &format!("/submit/api/frames/{id}"))
            .send();
        assert_eq!(gone.status, 404, "{id}");
    }
    let strip = rig.filmstrip(&pair);
    assert_eq!(strip["redacted_user"], 3);
    assert_eq!(strip["redacted_user_pct"], 50.0);
    let badges: Vec<&str> = strip["frames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["pixels"].as_str().unwrap())
        .collect();
    assert_eq!(
        badges,
        [
            "redacted", "present", "present", "redacted", "present", "redacted"
        ]
    );

    let exported = rig.page(&pair, "POST", "/submit/api/export").send();
    assert_eq!(exported.status, 200, "{exported:?}");
    let value: serde_json::Value = serde_json::from_str(&exported.body).unwrap();
    let export_id = value["export_id"].as_str().unwrap();
    assert_eq!(value["redacted_user"], 3);
    let path = dir
        .join("exports")
        .join(format!("{export_id}.traction-bundle"));
    let bytes = std::fs::read(&path).expect("the archive is in <data-dir>/exports");

    let stream = traction_core::archive::decompress(
        &bytes,
        traction_core::ArchiveLimits::default().max_decompressed_bytes,
    )
    .unwrap();
    for (webp, salt) in &secrets {
        assert!(!common::frames::contains(&stream, webp), "WebP leaked");
        assert!(!common::frames::contains(&stream, salt), "salt leaked");
        assert!(!common::frames::contains(&stream, &webp[webp.len() - 64..]));
    }
    let report = traction_core::verify_bundle(&bytes, &traction_core::BundlePolicy::default())
        .expect("verifies");
    assert_eq!(report.frames.frame_count, N);
    assert_eq!(report.frames.redacted_user, 3);
    assert_eq!(report.frames.redacted_user_pct(), 300.0 / N as f64);
    assert_eq!(report.frames.expired, 0);
}

#[test]
fn submit_sends_exactly_the_exported_archive_through_the_submit_flow() {
    use std::sync::{Arc, OnceLock};

    use common::http_server::{HttpServer, Response};
    use traction_core::sync::{BundleCompleteResponse, BundleStartResponse};

    let rig = Rig::with(|config| config.sync.enabled = false);
    let base: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
    let put_base = Arc::clone(&base);
    let server = HttpServer::start(move |request, _| {
        match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/v1/bundles") => Response::json(
                200,
                &BundleStartResponse {
                    bundle_id: "b-1".into(),
                    put_url: format!("{}/blob/b-1", put_base.get().unwrap()),
                    expires_at_ms: u64::MAX,
                },
            ),
            ("PUT", "/blob/b-1") => Response::json(200, &serde_json::json!({})),
            ("POST", "/v1/bundles/b-1/complete") => Response::json(
                200,
                &BundleCompleteResponse {
                    bundle_id: "b-1".into(),
                    status: "submitted".into(),
                },
            ),
            _ => Response::json(404, &serde_json::json!({"error": "not_found"})),
        }
    });
    base.set(server.url()).unwrap();
    let dir = rig.daemon.data_dir();
    std::fs::write(dir.join(traction_daemon::SERVER_URL_FILE), server.url()).unwrap();
    std::fs::write(dir.join(traction_daemon::SERVER_TOKEN_FILE), "device-token").unwrap();

    let pair = rig.session();
    let exported = rig.page(&pair, "POST", "/submit/api/export").send();
    assert_eq!(exported.status, 200, "{exported:?}");
    let value: serde_json::Value = serde_json::from_str(&exported.body).unwrap();
    let export_id = value["export_id"].as_str().unwrap().to_owned();
    let archive = std::fs::read(
        dir.join("exports")
            .join(format!("{export_id}.traction-bundle")),
    )
    .unwrap();

    // Only this Project's own exports can be submitted.
    let foreign = rig
        .page(&pair, "POST", "/submit/api/submit")
        .body(serde_json::json!({ "export_id": "dir-beta-1" }).to_string())
        .send();
    assert_eq!(foreign.status, 404, "{foreign:?}");

    let submitted = rig
        .page(&pair, "POST", "/submit/api/submit")
        .body(serde_json::json!({ "export_id": export_id }).to_string())
        .send();
    assert_eq!(submitted.status, 200, "{submitted:?}");
    assert!(submitted.body.contains("\"bundle_id\":\"b-1\""));

    let requests = server.requests();
    let put = requests
        .iter()
        .find(|r| r.method == "PUT")
        .expect("the archive was uploaded");
    assert_eq!(put.body, archive, "exactly the exported archive");
    assert_eq!(
        put.header("authorization"),
        None,
        "no token to the blob store"
    );
    assert!(
        requests
            .iter()
            .any(|r| r.path == "/v1/bundles/b-1/complete")
    );
}

#[test]
fn submit_review_prints_a_one_time_loopback_url_that_opens_a_session() {
    let rig = Rig::new();
    let port = rig.daemon.addr().port().to_string();
    let dir = rig.daemon.data_dir().to_str().unwrap().to_owned();
    let run = |project: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_traction-daemon"))
            .args([
                "submit",
                "--review",
                "--project",
                project,
                "--no-browser",
                "--port",
                &port,
                "--data-dir",
                &dir,
            ])
            .output()
            .unwrap()
    };
    let out = run(ALPHA);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let url = String::from_utf8(out.stdout).unwrap().trim().to_owned();
    let prefix = format!("http://127.0.0.1:{port}/submit?k=");
    let code = url.strip_prefix(&prefix).expect(&url);
    assert_eq!(code.len(), 32);
    assert_eq!(rig.redeem(code).status, 303);
    assert_eq!(rig.redeem(code).status, 401, "single use");

    let unknown = run("dir:nobody");
    assert_eq!(unknown.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unknown project id"));
}
