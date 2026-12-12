//! The Review & Redact page at `/submit` (Step 3 S4; spec Q13, addition 4,
//! choice A): a vanilla HTML/JS/CSS page embedded in this binary, served on
//! the loopback bus port only.
//!
//! **Session.** `POST /v1/review` (bearer token, `{"project_id": ...}`)
//! returns a one-time code; `GET /submit?k=<code>` swaps it for an
//! `HttpOnly; SameSite=Strict; Path=/submit` cookie and redirects to
//! `/submit`, so the code leaves the address bar. See [`session`].
//!
//! **Checks on every `/submit` request**, after the bus's `Host` check:
//!
//! 1. `Origin`: absent, or exactly the daemon's own; anything else (several,
//!    `null`, foreign) -> `403 forbidden_origin`
//! 2. a same-origin `Origin` is accepted only with a valid session cookie,
//!    and every `POST` must carry one -> else `403 forbidden_origin`
//! 3. no valid session (and no code being redeemed) -> `401` with nothing
//!    but the "run `traction-daemon submit --review`" page
//! 4. route -> `404`, `405`
//!
//! Every response is `Cache-Control: no-store`, with a strict CSP, no
//! framing and no referrer. Frames are decrypted per request and dropped
//! with the response: the daemon holds no pixels while the page is closed.
//! JSON answers carry ids, timestamps, closed enums, counts and
//! percentages only (see [`frames`]).

pub mod frames;
pub mod session;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, COOKIE, HeaderName, HeaderValue,
    LOCATION, ORIGIN, REFERRER_POLICY, SET_COOKIE, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use hyper::http::request::Parts;
use hyper::{Method, Response, StatusCode};
use serde::Deserialize;

use crate::bus::{BusResponse, read_capped_body};
use crate::clock::now_ms;
use crate::log;
use crate::writer::WriterSender;

use self::frames::Failure;
use self::session::Sessions;
pub use self::session::{REVIEW_CODE_TTL, REVIEW_SESSION_TTL, ReviewSettings};

/// The bus route that issues a one-time code.
pub const REVIEW_CODE_PATH: &str = "/v1/review";
/// The page's root; every page route is under it.
pub const SUBMIT_PATH: &str = "/submit";
/// The session cookie's name.
pub const COOKIE_NAME: &str = "traction_review";
/// Body cap of the page's `POST`s (a Redaction lists at most
/// [`frames::MAX_REDACT_IDS`] ids).
const MAX_PAGE_BODY_BYTES: usize = 128 * 1024;

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
                   connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

const PAGE_HTML: &str = include_str!("assets/page.html");
const APP_JS: &str = include_str!("assets/app.js");
const APP_CSS: &str = include_str!("assets/app.css");
const NO_SESSION_HTML: &str = include_str!("assets/no_session.html");

/// What `/submit` needs: the data folder, the single writer and the
/// sessions.
pub struct Review {
    data_dir: PathBuf,
    writer: WriterSender,
    sessions: Sessions,
}

/// `POST /v1/review`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CodeRequest {
    project_id: String,
}

/// `POST /submit/api/redact`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RedactRequest {
    frame_ids: Vec<String>,
    /// Must be `true`: the page asked the user and they agreed that the
    /// pixels are deleted for good.
    confirm: bool,
}

/// `POST /submit/api/submit`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmitRequest {
    export_id: String,
}

impl Review {
    pub fn new(data_dir: PathBuf, writer: WriterSender, settings: ReviewSettings) -> Self {
        Self {
            data_dir,
            writer,
            sessions: Sessions::new(settings),
        }
    }

    /// `POST /v1/review` (already past the bus's Host, Origin and token
    /// checks): a one-time code for a known Project.
    pub async fn issue_code(self: &Arc<Self>, body: &[u8]) -> BusResponse {
        let Ok(request) = serde_json::from_slice::<CodeRequest>(body) else {
            return error(StatusCode::BAD_REQUEST, "malformed_review_request");
        };
        let this = Arc::clone(self);
        let project = request.project_id.clone();
        match blocking(move || frames::project_known(&this.data_dir, &project)).await {
            Ok(true) => {}
            Ok(false) => return error(StatusCode::UNPROCESSABLE_ENTITY, "unknown_project"),
            Err(failure) => return failure_response(failure),
        }
        match self
            .sessions
            .issue_code(&request.project_id, Instant::now())
        {
            Some(code) => json(StatusCode::OK, &serde_json::json!({ "code": code })),
            None => error(StatusCode::SERVICE_UNAVAILABLE, "busy"),
        }
    }

    /// Any request under [`SUBMIT_PATH`] on loopback HTTP, after the bus's
    /// `Host` check. `own_origin` says whether an `Origin` value is the
    /// daemon's own.
    pub async fn handle_page(
        self: &Arc<Self>,
        parts: &Parts,
        body: &mut Incoming,
        read: &mut usize,
        own_origin: impl Fn(&[u8]) -> bool,
    ) -> BusResponse {
        let now = Instant::now();
        let mut origins = parts.headers.get_all(ORIGIN).iter();
        let origin = match (origins.next(), origins.next()) {
            (None, _) => None,
            (Some(value), None) if own_origin(value.as_bytes()) => Some(()),
            _ => return error(StatusCode::FORBIDDEN, "forbidden_origin"),
        };
        let path = parts.uri.path();

        // Redeeming a code: a top-level navigation, before any session.
        if path == SUBMIT_PATH
            && parts.method == Method::GET
            && let Some(code) = query_code(parts)
        {
            return match self.sessions.redeem(code, now) {
                Some(session) => redirect_with_cookie(&session),
                None => no_session(),
            };
        }

        let project = cookie_value(parts).and_then(|value| self.sessions.project(value, now));
        let Some(project) = project else {
            if origin.is_some() {
                return error(StatusCode::FORBIDDEN, "forbidden_origin");
            }
            return no_session();
        };
        if parts.method == Method::POST && origin.is_none() {
            return error(StatusCode::FORBIDDEN, "forbidden_origin");
        }

        let route = path.strip_prefix(SUBMIT_PATH).unwrap_or_default();
        match (route, &parts.method) {
            ("", &Method::GET) => self.page(),
            ("/app.js", &Method::GET) => asset(APP_JS, "text/javascript; charset=utf-8"),
            ("/app.css", &Method::GET) => asset(APP_CSS, "text/css; charset=utf-8"),
            ("/api/frames", &Method::GET) => self.filmstrip(project).await,
            ("/api/export", &Method::POST) => self.export(project).await,
            ("/api/redact" | "/api/submit", &Method::POST) => {
                match read_capped_body(body, read, MAX_PAGE_BODY_BYTES).await {
                    Ok(body) if route == "/api/redact" => self.redact(project, &body).await,
                    Ok(body) => self.submit(project, &body).await,
                    Err(rejection) => error(rejection.status, rejection.code),
                }
            }
            (route, &Method::GET) if route.starts_with("/api/frames/") => {
                self.frame(project, &route["/api/frames/".len()..]).await
            }
            (
                "" | "/app.js" | "/app.css" | "/api/frames" | "/api/redact" | "/api/export"
                | "/api/submit",
                _,
            ) => error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed"),
            _ => error(StatusCode::NOT_FOUND, "not_found"),
        }
    }

    /// The page, naming the export folder so it can show where an export
    /// went (the only path it shows; it is the daemon's own folder).
    fn page(&self) -> BusResponse {
        let exports = self.data_dir.join(frames::EXPORTS_DIR);
        let html = PAGE_HTML.replace(
            "{{EXPORTS_DIR}}",
            &escape_html(&exports.display().to_string()),
        );
        asset(html, "text/html; charset=utf-8")
    }

    async fn filmstrip(self: &Arc<Self>, project: String) -> BusResponse {
        let this = Arc::clone(self);
        match blocking(move || frames::filmstrip(&this.data_dir, &project)).await {
            Ok(strip) => json(StatusCode::OK, &strip),
            Err(failure) => failure_response(failure),
        }
    }

    async fn frame(self: &Arc<Self>, project: String, frame_id: &str) -> BusResponse {
        let this = Arc::clone(self);
        let frame_id = frame_id.to_owned();
        match blocking(move || frames::frame_webp(&this.data_dir, &project, &frame_id)).await {
            Ok(Some(webp)) => {
                let mut response = Response::new(Full::new(Bytes::from(webp)));
                response
                    .headers_mut()
                    .insert(CONTENT_TYPE, HeaderValue::from_static("image/webp"));
                harden(response)
            }
            Ok(None) => error(StatusCode::NOT_FOUND, "no_pixels"),
            Err(failure) => failure_response(failure),
        }
    }

    async fn redact(self: &Arc<Self>, project: String, body: &[u8]) -> BusResponse {
        let Ok(request) = serde_json::from_slice::<RedactRequest>(body) else {
            return error(StatusCode::BAD_REQUEST, "malformed_redaction");
        };
        if !request.confirm {
            return error(StatusCode::BAD_REQUEST, "confirmation_required");
        }
        if request.frame_ids.is_empty() || request.frame_ids.len() > frames::MAX_REDACT_IDS {
            return error(StatusCode::BAD_REQUEST, "malformed_redaction");
        }
        let this = Arc::clone(self);
        let count = request.frame_ids.len();
        let result = blocking(move || {
            frames::redact(
                &this.data_dir,
                &this.writer,
                &project,
                &request.frame_ids,
                now_ms(),
            )
        })
        .await;
        match result {
            Ok(()) => json(StatusCode::OK, &serde_json::json!({ "redacted": count })),
            Err(failure) => failure_response(failure),
        }
    }

    async fn export(self: &Arc<Self>, project: String) -> BusResponse {
        let this = Arc::clone(self);
        match blocking(move || frames::export(&this.data_dir, &project, now_ms())).await {
            Ok((export_id, figures)) => {
                let mut value = serde_json::to_value(&figures).unwrap_or_default();
                value["export_id"] = serde_json::Value::String(export_id);
                json(StatusCode::OK, &value)
            }
            Err(failure) => failure_response(failure),
        }
    }

    async fn submit(self: &Arc<Self>, project: String, body: &[u8]) -> BusResponse {
        let Ok(request) = serde_json::from_slice::<SubmitRequest>(body) else {
            return error(StatusCode::BAD_REQUEST, "malformed_submit");
        };
        let this = Arc::clone(self);
        let result = blocking(move || {
            let bytes = frames::read_export(&this.data_dir, &project, &request.export_id)
                .ok_or(SubmitFailure::UnknownExport)?;
            crate::submit::submit_archive(&this.data_dir, &project, &bytes).map_err(|error| {
                match error {
                    crate::submit::SubmitError::UnanchoredTail => SubmitFailure::UnanchoredTail,
                    crate::submit::SubmitError::Other(_) => SubmitFailure::Failed,
                }
            })
        })
        .await;
        match result {
            Ok(bundle_id) => json(
                StatusCode::OK,
                &serde_json::json!({ "bundle_id": bundle_id }),
            ),
            Err(SubmitFailure::UnknownExport) => error(StatusCode::NOT_FOUND, "unknown_export"),
            Err(SubmitFailure::UnanchoredTail) => error(
                StatusCode::CONFLICT,
                traction_core::sync::codes::UNANCHORED_TAIL_TOO_LARGE,
            ),
            Err(SubmitFailure::Failed) => {
                log::warn("a submission from the review page failed");
                error(StatusCode::BAD_GATEWAY, "submit_failed")
            }
            Err(SubmitFailure::Blocking(failure)) => failure_response(failure),
        }
    }
}

enum SubmitFailure {
    UnknownExport,
    UnanchoredTail,
    /// The submit flow failed; its message stays off the wire (it may name
    /// the server).
    Failed,
    Blocking(Failure),
}

impl From<Failure> for SubmitFailure {
    fn from(failure: Failure) -> Self {
        SubmitFailure::Blocking(failure)
    }
}

/// Runs `work` on the blocking pool (SQLite, the Vault, the writer and the
/// network all block).
async fn blocking<T, E>(work: impl FnOnce() -> Result<T, E> + Send + 'static) -> Result<T, E>
where
    T: Send + 'static,
    E: From<Failure> + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|_| Err(Failure::Internal.into()))
}

/// The `k` of a `?k=<code>` query (the only parameter).
fn query_code(parts: &Parts) -> Option<&str> {
    parts.uri.query()?.strip_prefix("k=")
}

/// The session cookie's value, from any `Cookie` header.
fn cookie_value(parts: &Parts) -> Option<&str> {
    parts
        .headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE_NAME)
        .map(|(_, value)| value)
}

fn redirect_with_cookie(session: &session::Session) -> BusResponse {
    let cookie = format!(
        "{COOKIE_NAME}={}; HttpOnly; SameSite=Strict; Path={SUBMIT_PATH}; Max-Age={}",
        session.cookie,
        session.max_age.as_secs()
    );
    let mut response = Response::new(Full::new(Bytes::new()));
    *response.status_mut() = StatusCode::SEE_OTHER;
    let headers = response.headers_mut();
    headers.insert(LOCATION, HeaderValue::from_static(SUBMIT_PATH));
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        headers.insert(SET_COOKIE, value);
    }
    harden(response)
}

/// `401`: nothing but how to open a session.
fn no_session() -> BusResponse {
    let mut response = asset(NO_SESSION_HTML, "text/html; charset=utf-8");
    *response.status_mut() = StatusCode::UNAUTHORIZED;
    response
}

fn asset(body: impl Into<Bytes>, content_type: &'static str) -> BusResponse {
    let mut response = Response::new(Full::new(body.into()));
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    harden(response)
}

fn json(status: StatusCode, value: &impl serde::Serialize) -> BusResponse {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Full::new(Bytes::from(body)));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    harden(response)
}

fn error(status: StatusCode, code: &'static str) -> BusResponse {
    json(status, &serde_json::json!({ "error": code }))
}

fn failure_response(failure: Failure) -> BusResponse {
    let status = match failure {
        Failure::UnknownProject | Failure::UnknownFrame => StatusCode::UNPROCESSABLE_ENTITY,
        Failure::NothingSealed => StatusCode::CONFLICT,
        Failure::Busy | Failure::RedactionPending => StatusCode::SERVICE_UNAVAILABLE,
        Failure::Internal => StatusCode::INTERNAL_SERVER_ERROR,
    };
    error(status, failure.code())
}

/// The headers every `/submit` response carries.
fn harden(mut response: BusResponse) -> BusResponse {
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
    response
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_is_escaped() {
        assert_eq!(
            escape_html(r#"<a href="x">'&"#),
            "&lt;a href=&quot;x&quot;&gt;&#39;&amp;"
        );
    }
}
