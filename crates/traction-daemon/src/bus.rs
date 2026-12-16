//! The Local Ingestion Bus request pipeline, shared by every transport
//! (loopback HTTP and, on macOS/Linux, the Unix socket).
//!
//! Checks run in a fixed order and the first failure answers the request:
//!
//! 1. `Host` allowlist (HTTP only)        -> `403 forbidden_host`
//! 2. `Origin` allowlist                  -> `403 forbidden_origin`
//! 3. bearer token                        -> `401`
//! 4. route (`POST /v1/event`, `POST /v1/project`,
//!    `POST /v1/hooks/claude-code`)       -> `404`, or `405`
//! 5. body size cap                       -> `413` (8 MiB for the hook
//!    route, [`MAX_BODY_BYTES`] otherwise)
//!
//! Then, for `/v1/event`:
//!
//! 6. deserialize + validate              -> `400` with a reason code
//! 7. bus policy (see [`check_policy`])   -> `400` with a reason code
//! 8. enqueue to the Project Router       -> `503` when full, else `202`
//!
//! The bus answers as soon as the event is queued: routing (Git calls
//! included) happens later on the Router thread.
//!
//! And for `/v1/project` (`{"path": "<absolute folder>"}`):
//!
//! 6. deserialize (unknown fields refused) -> `400 malformed_registration`
//! 7. absolute, bounded path               -> `400 invalid_path`
//! 8. the Router registers it              -> `422` with a reason code, `503`
//!    when busy, else `200 {"project_id": "..."}`
//!
//! And for `/v1/hooks/claude-code` (a Claude Code native hook payload):
//!
//! 6. map to at most one content-free Traction Event (or a `DirectoryAdded`
//!    registration); the body buffer is dropped right after
//! 7. queue ordinary events without waiting. Pause commands await a commit
//! 8. `200 {}`: an unusable payload, a hook outside the mapping and a full
//!    Router queue (the event is dropped and counted in the log) all get
//!    the same non-blocking answer. The one exception is a `UserPromptSubmit`
//!    that is exactly `/stop-track` or `/resume-track` (Session Pause): it
//!    gets `200 {"decision":"block","reason":"..."}`, so the command never
//!    reaches the model, and stores no event
//!
//! And for `/v1/hooks/opencode` (a Traction OpenCode plugin post):
//!
//! 6. map to at most one content-free Traction Event (see
//!    [`crate::opencode::plugin`]); the body buffer is dropped right after
//! 7. queue ordinary events without waiting. Pause commands await a commit
//! 8. `200 {}`: an unusable post, a kind outside the mapping and a full
//!    Router queue all get the same non-blocking answer. The exception is a
//!    `pause` / `resume` post (Session Pause), which gets
//!    `200 {"paused":true}` / `200 {"resumed":true}` once committed, or
//!    `503 busy` if the Router cannot acknowledge in time and
//!    `503 pause_storage_failed` if SQLite cannot commit the command
//!
//! And for `/v1/review` (`{"project_id": "<id>"}`): a one-time code that
//! opens the Review & Redact page, `200 {"code": "<32 hex>"}`, or `422
//! unknown_project` (see [`crate::review`]).
//!
//! Requests under `/submit` (the Review & Redact page) take the `Host`
//! check and then [`crate::review`]'s own pipeline: session cookie instead
//! of the bearer token, stricter `Origin` rules. Over the Unix socket they
//! are `404`: the page is for a browser on loopback HTTP only.
//!
//! And for the Device Pause routes (`POST /v1/pause`, `POST /v1/resume`,
//! `GET /v1/pause`; same checks, same body cap):
//!
//! 6. `POST /v1/pause` body `{"for": "30m" | "2h" | null}`, unknown fields
//!    refused (`400 malformed_pause`); any other duration is `400
//!    invalid_duration`. A missing `for` is `400 malformed_pause`; only an
//!    explicit `null` means until Resume. The times are the daemon's own
//!    wall clock.
//! 7. the Router applies it and the answer waits for the commit: `200
//!    {"paused":true,"from_ms":<i64>,"until_ms":<i64|null>}` (`POST
//!    /v1/resume` answers `200 {"paused":false}`, and is idempotent;
//!    `GET /v1/pause` answers either shape and changes nothing), or `503
//!    busy` when the Router is full, gone or slow, or `503
//!    pause_storage_failed` when the change cannot be committed
//!
//! Responses never echo the request: every body is a fixed reason code.
//!
//! A request refused before its body is fully read has the rest of the body
//! read and discarded (bounded in bytes and time) before the reply. Closing
//! with unread bytes makes the kernel reset the connection, and a reset can
//! destroy the reply before the caller reads it (always on Windows).

use crate::clock::now_ms;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Bytes, Incoming};
use hyper::header::{ALLOW, AUTHORIZATION, CONTENT_TYPE, EXPECT, HOST, HeaderValue, ORIGIN};
use hyper::http::request::Parts;
use hyper::{Method, Request, Response, StatusCode};
use serde::Deserialize;
use traction_core::{AttributionSource, EventType, HarnessId, MAX_CWD_LEN, TractionEvent};

use crate::claude_code::hook::{self, HOOK_PATH, HookAction, MAX_HOOK_BODY_BYTES};
use crate::claude_code::pause::{BUSY_REASON, PauseAction};
use crate::claude_code::tailer::TranscriptHints;
use crate::device_pause::DevicePauseStatus;
use crate::log;
use crate::opencode::plugin::{self as opencode, MAX_PLUGIN_BODY_BYTES, PLUGIN_PATH, PluginAction};
use crate::review::{REVIEW_CODE_PATH, Review, SUBMIT_PATH};
use crate::router::{DevicePauseCommand, Pause, RouterSender};
use crate::storage::EventRow;
use crate::symbol_index::SymbolIndexes;
use crate::token::BusToken;

pub const EVENT_PATH: &str = "/v1/event";
/// Registers a Project path (`docs/protocol.md` section 2a).
pub const PROJECT_PATH: &str = "/v1/project";
/// Starts or replaces the Device Pause, or (`GET`) reads it.
pub(crate) const RELEASE_STOP_PATH: &str = "/v1/internal/release-stop";
pub(crate) const DOCTOR_PATH: &str = "/v1/internal/doctor";
pub const PAUSE_PATH: &str = "/v1/pause";
/// Ends the Device Pause (idempotent).
pub const RESUME_PATH: &str = "/v1/resume";
/// A Device Pause command still unanswered after this long gets `503 busy`.
const SESSION_PAUSE_TIMEOUT: Duration = Duration::from_millis(750);
const DEVICE_PAUSE_TIMEOUT: Duration = Duration::from_secs(30);
/// What `{"for":"30m"}` and `{"for":"2h"}` mean.
const PAUSE_30M_MS: i64 = 30 * 60 * 1000;
const PAUSE_2H_MS: i64 = 2 * 60 * 60 * 1000;
/// A registration still unanswered after this long gets `503 busy`.
const REGISTER_TIMEOUT: Duration = Duration::from_secs(30);
/// Request bodies above this many bytes are refused with `413`.
pub const MAX_BODY_BYTES: usize = 16 * 1024;

/// After a refusal, at most this many body bytes in total are read (and
/// dropped) before the reply. Discarded chunk by chunk, never buffered.
const DRAIN_MAX_BYTES: usize = 64 * 1024;
/// After a refusal, the rest of the body must arrive within this time.
const DRAIN_TIMEOUT: Duration = Duration::from_millis(100);

pub type BusResponse = Response<Full<Bytes>>;

/// What every transport needs to answer a request.
pub struct Bus {
    token: BusToken,
    router: RouterSender,
    /// The bound loopback HTTP port: the only port allowed in `Host` and
    /// `Origin`.
    port: u16,
    /// Hook events dropped because the Router queue was full.
    dropped_hooks: AtomicU64,
    /// Where hook-reported `transcript_path`s go (absent without a tailer).
    transcript_hints: Option<TranscriptHints>,
    /// File-name indexes, for a hook prompt's `repo_symbol_hits`.
    symbols: SymbolIndexes,
    /// The Review & Redact page (absent: `/submit` and `/v1/review` are
    /// `404`).
    review: Option<Arc<Review>>,
    release_stop: Option<(
        std::path::PathBuf,
        tokio::sync::watch::Sender<Option<String>>,
    )>,
    release_pending: Option<std::path::PathBuf>,
    diagnostics: Option<tokio::sync::watch::Receiver<Option<crate::doctor::RuntimeChecks>>>,
}

/// Which listener a request arrived on. Only loopback HTTP checks `Host`: a
/// Unix-socket request has no TCP origin, so DNS rebinding cannot reach it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Http,
    /// The macOS/Linux bus socket (no socket on Windows in Step 1a).
    #[cfg(unix)]
    Unix,
}

/// Why a request was refused: a status and a fixed reason code. Holds no
/// request data, so it cannot echo input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rejection {
    pub(crate) status: StatusCode,
    pub(crate) code: &'static str,
    /// The `Allow` header of a `405`.
    allow: &'static str,
}

impl Rejection {
    const FORBIDDEN_HOST: Self = Self::new(StatusCode::FORBIDDEN, "forbidden_host");
    const FORBIDDEN_ORIGIN: Self = Self::new(StatusCode::FORBIDDEN, "forbidden_origin");
    const UNAUTHORIZED: Self = Self::new(StatusCode::UNAUTHORIZED, "unauthorized");
    const NOT_FOUND: Self = Self::new(StatusCode::NOT_FOUND, "not_found");
    const METHOD_NOT_ALLOWED: Self =
        Self::new(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed");
    const METHOD_NOT_ALLOWED_GET_POST: Self = Self {
        allow: "GET, POST",
        ..Self::METHOD_NOT_ALLOWED
    };
    const METHOD_NOT_ALLOWED_GET: Self = Self {
        allow: "GET",
        ..Self::METHOD_NOT_ALLOWED
    };
    const BODY_TOO_LARGE: Self = Self::new(StatusCode::PAYLOAD_TOO_LARGE, "body_too_large");
    const UNREADABLE_BODY: Self = Self::new(StatusCode::BAD_REQUEST, "unreadable_body");
    const BUSY: Self = Self::new(StatusCode::SERVICE_UNAVAILABLE, "busy");
    const PAUSE_STORAGE: Self = Self::new(StatusCode::SERVICE_UNAVAILABLE, "pause_storage_failed");
    const MALFORMED_REGISTRATION: Self = Self::bad_request("malformed_registration");
    const INVALID_PATH: Self = Self::bad_request("invalid_path");
    const MALFORMED_PAUSE: Self = Self::bad_request("malformed_pause");
    const INVALID_DURATION: Self = Self::bad_request("invalid_duration");

    const fn new(status: StatusCode, code: &'static str) -> Self {
        Self {
            status,
            code,
            allow: "POST",
        }
    }

    const fn bad_request(code: &'static str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code)
    }
}

/// What a request that passed every check gets.
enum Reply {
    /// `202`: the event is queued for routing and storage.
    Accepted,
    /// `200`: the path's Project is registered under this ID.
    Registered(String),
    /// `200 {}`: a Claude Code hook, handled or not. Never blocks Claude.
    Hook,
    /// `200 {"decision":"block","reason":<reason>}`: a Session Pause
    /// command, kept from the model.
    BlockHook(&'static str),
    /// A response built in full elsewhere (the review routes).
    Raw(BusResponse),
    /// `200` with a fixed body: an OpenCode plugin post (`{}`, or the
    /// answer to a pause or resume).
    Plugin(&'static str),
    /// `200` with a Device Pause status body.
    DevicePause(DevicePauseStatus),
}

/// The `/v1/project` body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    path: String,
}

/// The `POST /v1/pause` body. `for` is required: `null` is until Resume,
/// a missing field is malformed (the closed set has no default).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PauseRequest {
    #[serde(rename = "for", deserialize_with = "present")]
    duration: Option<String>,
}

/// Deserializes a field that must be present, `null` included (serde
/// treats a missing `Option` as `None` unless the field has a custom
/// deserializer, which makes it required).
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(d)
}

impl Bus {
    pub fn new(token: BusToken, router: RouterSender, port: u16) -> Self {
        Self {
            token,
            router,
            port,
            dropped_hooks: AtomicU64::new(0),
            transcript_hints: None,
            symbols: SymbolIndexes::default(),
            review: None,
            release_stop: None,
            release_pending: None,
            diagnostics: None,
        }
    }

    pub(crate) fn with_diagnostics(
        mut self,
        diagnostics: tokio::sync::watch::Receiver<Option<crate::doctor::RuntimeChecks>>,
    ) -> Self {
        self.diagnostics = Some(diagnostics);
        self
    }

    pub(crate) fn with_release_control(
        mut self,
        data: &std::path::Path,
        stop: tokio::sync::watch::Sender<Option<String>>,
        pending: Option<std::path::PathBuf>,
    ) -> Self {
        self.release_stop = Some((
            data.join(crate::install::release_upgrade::stop_request(
                std::process::id(),
            )),
            stop,
        ));
        self.release_pending = pending;
        self
    }

    /// Serves the Review & Redact page and its code route.
    #[must_use]
    pub fn with_review(mut self, review: Arc<Review>) -> Self {
        self.review = Some(review);
        self
    }

    /// Matches hook prompts against these file-name indexes.
    #[must_use]
    pub fn with_symbols(mut self, symbols: SymbolIndexes) -> Self {
        self.symbols = symbols;
        self
    }

    /// Sends every hook-reported `transcript_path` to the transcript tailer.
    #[must_use]
    pub fn with_transcript_hints(mut self, hints: Option<TranscriptHints>) -> Self {
        self.transcript_hints = hints;
        self
    }

    /// Runs the full check pipeline for one request.
    pub async fn handle(
        &self,
        request: Request<Incoming>,
        transport: Transport,
    ) -> Result<BusResponse, Infallible> {
        Ok(match self.check(request, transport).await {
            Ok(Reply::Accepted) => respond(StatusCode::ACCEPTED, "status", "accepted"),
            Ok(Reply::Registered(project_id)) => respond_registered(&project_id),
            Ok(Reply::Hook) => respond_json(StatusCode::OK, "{}".to_owned()),
            Ok(Reply::BlockHook(reason)) => respond_json(
                StatusCode::OK,
                serde_json::json!({"decision": "block", "reason": reason}).to_string(),
            ),
            Ok(Reply::Raw(response)) => response,
            Ok(Reply::Plugin(body)) => respond_json(StatusCode::OK, body.to_owned()),
            Ok(Reply::DevicePause(status)) => respond_json(StatusCode::OK, pause_body(status)),
            Err(rejection) => {
                let mut response = respond(rejection.status, "error", rejection.code);
                if rejection.status == StatusCode::METHOD_NOT_ALLOWED {
                    response
                        .headers_mut()
                        .insert(ALLOW, HeaderValue::from_static(rejection.allow));
                }
                response
            }
        })
    }

    async fn check(
        &self,
        request: Request<Incoming>,
        transport: Transport,
    ) -> Result<Reply, Rejection> {
        let (parts, mut body) = request.into_parts();
        let mut read = 0;
        let result = self
            .check_parts(&parts, &mut body, &mut read, transport)
            .await;
        // Review and doctor routes may answer without reading their body.
        let unread = result.is_err() || matches!(result, Ok(Reply::Raw(_)));
        if unread && !body.is_end_stream() && !expects_continue(&parts) {
            discard_body(&mut body, read).await;
        }
        result
    }

    /// The pipeline proper. `read` counts the body bytes consumed so far.
    async fn check_parts(
        &self,
        parts: &Parts,
        body: &mut Incoming,
        read: &mut usize,
        transport: Transport,
    ) -> Result<Reply, Rejection> {
        if transport == Transport::Http {
            self.check_host(parts)?;
        }
        let path = parts.uri.path();
        if self
            .release_pending
            .as_ref()
            .is_some_and(|path| path.exists())
            && !(path == PAUSE_PATH && parts.method == Method::GET)
            && path != RELEASE_STOP_PATH
            && path != DOCTOR_PATH
        {
            return Err(Rejection::BUSY);
        }
        if is_page_path(path) {
            return match (&self.review, transport) {
                (Some(review), Transport::Http) => Ok(Reply::Raw(
                    review
                        .handle_page(parts, body, read, |origin| self.is_own_origin(origin))
                        .await,
                )),
                _ => Err(Rejection::NOT_FOUND),
            };
        }
        self.check_origin(parts)?;
        self.authorize(parts)?;
        if path == DOCTOR_PATH {
            if parts.method != Method::GET {
                return Err(Rejection::METHOD_NOT_ALLOWED_GET);
            }
            let diagnostics = self.diagnostics.as_ref().ok_or(Rejection::NOT_FOUND)?;
            let diagnostics = diagnostics.borrow();
            let status = diagnostics.as_ref().ok_or(Rejection::BUSY)?.snapshot();
            return Ok(Reply::Raw(respond_json(
                StatusCode::OK,
                serde_json::to_string(&status).expect("diagnostic status serializes"),
            )));
        }
        if path == RELEASE_STOP_PATH {
            if parts.headers.contains_key(ORIGIN) {
                return Err(Rejection::FORBIDDEN_ORIGIN);
            }
            if parts.method != Method::POST {
                return Err(Rejection::METHOD_NOT_ALLOWED);
            }
            let (request, stop) = self.release_stop.as_ref().ok_or(Rejection::NOT_FOUND)?;
            let body = read_capped_body(body, read, 32).await?;
            let permit = std::fs::read_to_string(request).map_err(|_| Rejection::NOT_FOUND)?;
            if permit.len() != 32 || body != permit.as_bytes() {
                return Err(Rejection::NOT_FOUND);
            }
            stop.send_replace(Some(permit));
            return Ok(Reply::Accepted);
        }
        let review = (path == REVIEW_CODE_PATH)
            .then_some(self.review.as_ref())
            .flatten();
        if path != EVENT_PATH
            && path != PROJECT_PATH
            && path != PAUSE_PATH
            && path != RESUME_PATH
            && path != HOOK_PATH
            && path != PLUGIN_PATH
            && review.is_none()
        {
            return Err(Rejection::NOT_FOUND);
        }
        if path == PAUSE_PATH && parts.method == Method::GET {
            read_capped_body(body, read, MAX_BODY_BYTES).await?;
            return self
                .device_pause(DevicePauseCommand::Status { now_ms: wall_ms() })
                .await;
        }
        if parts.method != Method::POST {
            return Err(if path == PAUSE_PATH {
                Rejection::METHOD_NOT_ALLOWED_GET_POST
            } else {
                Rejection::METHOD_NOT_ALLOWED
            });
        }
        if let Some(review) = review {
            let body = read_capped_body(body, read, MAX_BODY_BYTES).await?;
            return Ok(Reply::Raw(review.issue_code(&body).await));
        }
        if path == HOOK_PATH {
            let body = read_capped_body(body, read, MAX_HOOK_BODY_BYTES).await?;
            let mapped = hook::map_hook(&body, now_ms(), &self.symbols);
            drop(body);
            if let (Some(path), Some(hints)) = (mapped.transcript_path, &self.transcript_hints) {
                hints.hint(path);
            }
            return Ok(self.queue_hook(mapped.action).await);
        }
        if path == PLUGIN_PATH {
            let body = read_capped_body(body, read, MAX_PLUGIN_BODY_BYTES).await?;
            let action = opencode::map_post(&body, now_ms(), &self.symbols);
            drop(body);
            return self.queue_plugin(action).await;
        }
        let body = read_capped_body(body, read, MAX_BODY_BYTES).await?;
        if path == PAUSE_PATH {
            return self.pause(&body).await;
        }
        if path == RESUME_PATH {
            let at_ms = wall_ms();
            return self
                .device_pause(DevicePauseCommand::Resume { at_ms })
                .await;
        }
        if path == PROJECT_PATH {
            return self.register(&body).await;
        }
        let event = parse_event(&body).map_err(Rejection::bad_request)?;
        self.router
            .try_route(event)
            .map(|()| Reply::Accepted)
            .map_err(|_| Rejection::BUSY)
    }

    /// Queues ordinary hooks immediately and waits for Session Pause commits.
    async fn queue_hook(&self, action: HookAction) -> Reply {
        let queued = match action {
            HookAction::Nothing => return Reply::Hook,
            HookAction::Pause {
                command,
                session_id,
                at_ms,
            } => {
                let pause = Pause {
                    action: command.action,
                    harness: HarnessId::ClaudeCode,
                    session_id,
                    at_ms,
                };
                return Reply::BlockHook(if self.session_pause(pause).await.is_ok() {
                    command.reason
                } else {
                    BUSY_REASON
                });
            }
            HookAction::Event(event) => self.router.try_route(*event),
            // The answer (or refusal) is not waited for: a hook never
            // blocks on a registration.
            HookAction::AddDirectory { path, received_ms } => match registration_path(&path) {
                Some(path) => self.router.try_register_hook(path, received_ms),
                None => return Reply::Hook,
            },
        };
        if queued.is_err() {
            let count = self.dropped_hooks.fetch_add(1, Ordering::Relaxed) + 1;
            log::warn_counted(
                "dropped a Claude Code hook event: the Project Router queue is full",
                count,
            );
        }
        Reply::Hook
    }

    /// Queues ordinary plugin events immediately and waits for Session Pause commits.
    async fn queue_plugin(&self, action: PluginAction) -> Result<Reply, Rejection> {
        let queued = match action {
            PluginAction::Nothing => return Ok(Reply::Plugin("{}")),
            PluginAction::Pause {
                action,
                session_id,
                at_ms,
            } => {
                let pause = Pause {
                    action,
                    harness: HarnessId::OpenCode,
                    session_id,
                    at_ms,
                };
                self.session_pause(pause).await?;
                return Ok(Reply::Plugin(match action {
                    PauseAction::Stop => r#"{"paused":true}"#,
                    PauseAction::Resume => r#"{"resumed":true}"#,
                }));
            }
            PluginAction::Event(event, process) => self.router.try_route_plugin(*event, process),
        };
        if queued.is_err() {
            let count = self.dropped_hooks.fetch_add(1, Ordering::Relaxed) + 1;
            log::warn_counted(
                "dropped an OpenCode plugin event: the Project Router queue is full",
                count,
            );
        }
        Ok(Reply::Plugin("{}"))
    }

    async fn session_pause(&self, pause: Pause) -> Result<(), Rejection> {
        let answer = self.router.try_pause(pause).map_err(|_| Rejection::BUSY)?;
        match tokio::time::timeout(SESSION_PAUSE_TIMEOUT, answer).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(_))) => Err(Rejection::PAUSE_STORAGE),
            Ok(Err(_)) | Err(_) => Err(Rejection::BUSY),
        }
    }

    /// `POST /v1/pause`: the body's closed duration set, then the Router.
    async fn pause(&self, body: &[u8]) -> Result<Reply, Rejection> {
        let request: PauseRequest =
            serde_json::from_slice(body).map_err(|_| Rejection::MALFORMED_PAUSE)?;
        let length = match request.duration.as_deref() {
            None => None,
            Some("30m") => Some(PAUSE_30M_MS),
            Some("2h") => Some(PAUSE_2H_MS),
            Some(_) => return Err(Rejection::INVALID_DURATION),
        };
        let from_ms = wall_ms();
        self.device_pause(DevicePauseCommand::Pause {
            from_ms,
            length_ms: length,
        })
        .await
    }

    /// Sends a Device Pause command to the Router and waits (bounded) for
    /// the status it commits. Never blocks the runtime: the oneshot is
    /// awaited. A full, gone or slow Router is `503 busy`.
    async fn device_pause(&self, command: DevicePauseCommand) -> Result<Reply, Rejection> {
        let answer = self
            .router
            .try_device_pause(command)
            .map_err(|_| Rejection::BUSY)?;
        match tokio::time::timeout(DEVICE_PAUSE_TIMEOUT, answer).await {
            Ok(Ok(Ok(status))) => Ok(Reply::DevicePause(status)),
            Ok(Ok(Err(_))) => Err(Rejection::PAUSE_STORAGE),
            Ok(Err(_)) | Err(_) => Err(Rejection::BUSY),
        }
    }

    /// `/v1/project`: asks the Router to register the body's path.
    async fn register(&self, body: &[u8]) -> Result<Reply, Rejection> {
        let registration: Registration =
            serde_json::from_slice(body).map_err(|_| Rejection::MALFORMED_REGISTRATION)?;
        let path = registration_path(&registration.path).ok_or(Rejection::INVALID_PATH)?;
        let answer = self
            .router
            .try_register(path)
            .map_err(|_| Rejection::BUSY)?;
        match tokio::time::timeout(REGISTER_TIMEOUT, answer).await {
            Ok(Ok(Ok(project_id))) => Ok(Reply::Registered(project_id)),
            Ok(Ok(Err(error))) => Err(Rejection::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                error.code(),
            )),
            Ok(Err(_)) | Err(_) => Err(Rejection::BUSY),
        }
    }

    /// Exactly one `Host` header naming loopback on the bound port. An
    /// absolute-form request target must name the same. Blocks DNS rebinding.
    fn check_host(&self, parts: &Parts) -> Result<(), Rejection> {
        let mut hosts = parts.headers.get_all(HOST).iter();
        let allowed = match (hosts.next(), hosts.next()) {
            (Some(host), None) => self.is_own_authority(host.as_bytes()),
            _ => false,
        };
        let target_ok = parts
            .uri
            .authority()
            .is_none_or(|authority| self.is_own_authority(authority.as_str().as_bytes()));
        if allowed && target_ok {
            Ok(())
        } else {
            Err(Rejection::FORBIDDEN_HOST)
        }
    }

    /// No `Origin` (non-browser callers), or exactly the daemon's own
    /// `http://` origin. Blocks browser CSRF, including `Origin: null`.
    fn check_origin(&self, parts: &Parts) -> Result<(), Rejection> {
        let mut origins = parts.headers.get_all(ORIGIN).iter();
        let allowed = match (origins.next(), origins.next()) {
            (None, _) => true,
            (Some(origin), None) => self.is_own_origin(origin.as_bytes()),
            _ => false,
        };
        if allowed {
            Ok(())
        } else {
            Err(Rejection::FORBIDDEN_ORIGIN)
        }
    }

    /// `http://` plus [`Self::is_own_authority`].
    fn is_own_origin(&self, origin: &[u8]) -> bool {
        origin
            .split_at_checked(HTTP_SCHEME.len())
            .is_some_and(|(scheme, authority)| {
                scheme.eq_ignore_ascii_case(HTTP_SCHEME) && self.is_own_authority(authority)
            })
    }

    /// `127.0.0.1:<port>` or `localhost:<port>` (host case-insensitive).
    fn is_own_authority(&self, authority: &[u8]) -> bool {
        let Some(colon) = authority.iter().rposition(|&b| b == b':') else {
            return false;
        };
        let (host, port) = (&authority[..colon], &authority[colon + 1..]);
        let port_ok = port == self.port.to_string().as_bytes();
        let host_ok = host == b"127.0.0.1" || host.eq_ignore_ascii_case(b"localhost");
        port_ok && host_ok
    }

    fn authorize(&self, parts: &Parts) -> Result<(), Rejection> {
        let presented = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|value| bearer_value(value.as_bytes()));
        match presented {
            Some(token) if self.token.matches(token) => Ok(()),
            _ => Err(Rejection::UNAUTHORIZED),
        }
    }
}

/// Parse a normalized event and apply policy shared by the bus and CLI.
pub(crate) fn parse_event(body: &[u8]) -> Result<TractionEvent, &'static str> {
    let event = TractionEvent::from_json(body).map_err(|error| error.code())?;
    check_policy(&event)?;
    EventRow::check(&event).map_err(|error| error.code())?;
    Ok(event)
}

/// What an external caller may send, on top of `traction-core` validation.
///
/// - Every `FILE_MUTATION` is refused (`external_file_mutation`): in v1 only
///   the daemon's own file watcher produces them, and it never uses the bus.
/// - `file_watcher` is daemon-internal (`internal_attribution_source`). Core
///   already allows it only on a `FILE_MUTATION`, so today this guards
///   against core loosening that rule.
/// - `browser_extension`, `editor_extension` and `manual_pick` are reserved
///   until their sub-step turns them on (`reserved_attribution_source`).
fn check_policy(event: &TractionEvent) -> Result<(), &'static str> {
    if event.event_type == EventType::FileMutation {
        return Err("external_file_mutation");
    }
    match event.attribution_source {
        AttributionSource::HarnessHook
        | AttributionSource::HarnessPlugin
        | AttributionSource::HarnessLog
        | AttributionSource::HarnessDbPoll
        | AttributionSource::CommunityAdapter => Ok(()),
        AttributionSource::FileWatcher => Err("internal_attribution_source"),
        AttributionSource::BrowserExtension
        | AttributionSource::EditorExtension
        | AttributionSource::ManualPick => Err("reserved_attribution_source"),
    }
}

const HTTP_SCHEME: &[u8] = b"http://";

/// The credentials of an `Authorization: Bearer <token>` header.
fn bearer_value(header: &[u8]) -> Option<&[u8]> {
    const SCHEME: &[u8] = b"bearer ";
    let (scheme, rest) = header.split_at_checked(SCHEME.len())?;
    scheme
        .eq_ignore_ascii_case(SCHEME)
        .then(|| rest.trim_ascii())
}

/// `/submit` or anything under `/submit/`.
fn is_page_path(path: &str) -> bool {
    path.strip_prefix(SUBMIT_PATH)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Reads the whole body, refusing it once it passes `limit` bytes. Adds
/// every byte read to `read`, so a refusal can drain the rest.
pub(crate) async fn read_capped_body(
    body: &mut Incoming,
    read: &mut usize,
    limit: usize,
) -> Result<Vec<u8>, Rejection> {
    let mut collected = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| Rejection::UNREADABLE_BODY)?;
        if let Some(data) = frame.data_ref() {
            *read += data.len();
            if *read > limit {
                return Err(Rejection::BODY_TOO_LARGE);
            }
            collected.extend_from_slice(data);
        }
    }
    Ok(collected)
}

/// Reads and drops the rest of a refused request's body until it ends, the
/// total read reaches [`DRAIN_MAX_BYTES`], it fails, or [`DRAIN_TIMEOUT`]
/// passes. Memory stays bounded: each chunk is dropped as it arrives.
async fn discard_body(body: &mut Incoming, mut read: usize) {
    let drain = async {
        while read < DRAIN_MAX_BYTES {
            match body.frame().await {
                Some(Ok(frame)) => read += frame.data_ref().map_or(0, Bytes::len),
                Some(Err(_)) | None => break,
            }
        }
    };
    let _ = tokio::time::timeout(DRAIN_TIMEOUT, drain).await;
}

/// The caller waits for `100 Continue` before sending a body. Reading the
/// body would invite it, so a refused request of this kind is not drained.
fn expects_continue(parts: &Parts) -> bool {
    parts.headers.contains_key(EXPECT)
}

/// A registration path: absolute for this OS, bounded, no control chars.
fn registration_path(path: impl AsRef<Path>) -> Option<PathBuf> {
    let path = path.as_ref();
    let text = path.to_str()?;
    (path.is_absolute() && text.len() <= MAX_CWD_LEN && !text.chars().any(char::is_control))
        .then(|| path.to_path_buf())
}

/// The daemon's wall clock as the signed milliseconds a Device Pause keeps.
fn wall_ms() -> i64 {
    crate::clock::now_ms_i64()
}

/// `{"paused":false}`, or `{"paused":true,"from_ms":..,"until_ms":..|null}`.
/// Numbers only: nothing here comes from the request.
fn pause_body(status: DevicePauseStatus) -> String {
    match (status.paused, status.from_ms) {
        (true, Some(from_ms)) => serde_json::json!({
            "paused": true,
            "from_ms": from_ms,
            "until_ms": status.until_ms,
        })
        .to_string(),
        _ => r#"{"paused":false}"#.to_owned(),
    }
}

/// `200 {"project_id":"<id>"}`. The ID is daemon-derived (`git:`/`dir:`
/// plus hex), never request input.
fn respond_registered(project_id: &str) -> BusResponse {
    respond_json(
        StatusCode::OK,
        format!("{{\"project_id\":\"{project_id}\"}}"),
    )
}

/// A JSON response `{"<key>":"<code>"}` built only from static strings.
fn respond(status: StatusCode, key: &'static str, code: &'static str) -> BusResponse {
    respond_json(status, format!("{{\"{key}\":\"{code}\"}}"))
}

/// A JSON response with `body`, which never holds request data.
fn respond_json(status: StatusCode, body: String) -> BusResponse {
    let mut response = Response::new(Full::new(Bytes::from(body)));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response
}
