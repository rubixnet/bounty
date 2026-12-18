//! The reviewer UI's gate (spec 5b-1): static assets under `/review/`, a
//! browser session for `reviewer`/`admin` `sub`s, and the session-based
//! viewer that sits beside the device-token `views::viewer`.
//!
//! Sign-in goes through the existing `AuthProvider` (`GET /auth/review`): a
//! listed `sub` gets a hashed server-side session (`[review]` lifetime) whose
//! cookie is `HttpOnly`, `SameSite=Strict` and scoped to `/review` and
//! `/v1/review` (a cookie has one `Path`, so it is set once per path). The
//! `traction_session` cookie (`Path=/auth`) is the provider's and is not used
//! here. Device bearer tokens never gate this UI. State-changing review
//! routes use [`write_viewer`]: double-submit CSRF plus the foreign-`Origin`
//! refusal.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, COOKIE, HOST, LOCATION, ORIGIN,
    REFERRER_POLICY, SET_COOKIE, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde_json::{Value, json};

use crate::app::AppState;
use crate::auth::{
    AuthStep, LoginPurpose, SESSION_COOKIE, cookie_value, csrf_ok, message_page, origin_ok,
    upsert_user,
};
use crate::error::ApiError;
use crate::token::{hash_secret, random_hex};

/// The session cookie (`HttpOnly`).
pub const REVIEW_COOKIE: &str = "traction_review";
/// The double-submit CSRF cookie (readable by the page's script).
pub const REVIEW_CSRF_COOKIE: &str = "traction_review_csrf";
/// The header the page echoes the CSRF cookie in.
pub const CSRF_HEADER: &str = "x-csrf-token";
/// Every path the session cookies are scoped to.
pub const COOKIE_PATHS: [&str; 2] = ["/review", "/v1/review"];

const INDEX: &str = include_str!("../assets/review/index.html");
const SCRIPT: &str = include_str!("../assets/review/app.js");
const STYLE: &str = include_str!("../assets/review/style.css");

/// A signed-in reviewer or admin.
#[derive(Debug, Clone)]
pub struct ReviewViewer {
    pub user_id: String,
    pub sub: String,
    pub display_name: String,
    pub admin: bool,
    session_hash: [u8; 32],
}

fn header(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// The browser session: `401` without a live session, `403` when the
/// session's user no longer holds a review role.
pub async fn session_viewer(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<ReviewViewer, ApiError> {
    let token = cookie_value(header(headers, COOKIE), REVIEW_COOKIE)
        .filter(|t| !t.is_empty() && t.len() <= 256)
        .ok_or_else(ApiError::unauthorized)?;
    let session_hash = hash_secret(token);
    let now = i64::try_from(state.now_ms()).unwrap_or(i64::MAX);
    let row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT u.id, u.sub, u.display_name
         FROM review_sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = $1 AND s.expires_at_ms > $2",
    )
    .bind(session_hash.to_vec())
    .bind(now)
    .fetch_optional(&state.pool)
    .await?;
    let (user_id, sub, display_name) = row.ok_or_else(ApiError::unauthorized)?;
    let roles = &state.config.roles;
    let admin = roles.admins.contains(&sub);
    if !admin && !roles.reviewers.contains(&sub) {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "forbidden"));
    }
    Ok(ReviewViewer {
        user_id,
        sub,
        display_name,
        admin,
        session_hash,
    })
}

/// [`session_viewer`] for a state-changing route: also refuses a foreign
/// `Origin` and a missing or mismatched double-submit CSRF token.
pub async fn write_viewer(state: &AppState, headers: &HeaderMap) -> Result<ReviewViewer, ApiError> {
    let viewer = session_viewer(state, headers).await?;
    let forbidden = || ApiError::new(StatusCode::FORBIDDEN, "forbidden");
    if !origin_ok(header(headers, ORIGIN), header(headers, HOST)) {
        return Err(forbidden());
    }
    let cookie = cookie_value(header(headers, COOKIE), REVIEW_CSRF_COOKIE);
    let field = header(headers, HeaderName::from_static(CSRF_HEADER));
    if !csrf_ok(cookie, field) {
        return Err(forbidden());
    }
    Ok(viewer)
}

fn cookies(
    state: &AppState,
    name: &str,
    value: &str,
    http_only: bool,
    max_age: u64,
) -> Vec<String> {
    let secure = if state.config.server.public_url.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    let http_only = if http_only { "; HttpOnly" } else { "" };
    COOKIE_PATHS
        .iter()
        .map(|path| {
            format!(
                "{name}={value}; Path={path}{http_only}; SameSite=Strict; Max-Age={max_age}{secure}"
            )
        })
        .collect()
}

fn with_cookies(mut response: Response, list: Vec<String>) -> Response {
    for cookie in list {
        if let Ok(value) = HeaderValue::from_str(&cookie) {
            response.headers_mut().append(SET_COOKIE, value);
        }
    }
    response
}

fn redirect(to: &'static str) -> Response {
    let mut response = StatusCode::FOUND.into_response();
    response
        .headers_mut()
        .insert(LOCATION, HeaderValue::from_static(to));
    response
}

/// `GET /auth/review`: signs a reviewer in through the `AuthProvider`.
pub async fn login(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let provider_session = cookie_value(header(&headers, COOKIE), SESSION_COOKIE);
    let secure = state.config.server.public_url.starts_with("https://");
    let identity = match state.auth.begin(LoginPurpose::Reviewer, provider_session) {
        step @ AuthStep::Redirect { .. } => return Ok(crate::auth::auth_redirect(step, secure)),
        AuthStep::Identified(identity) => identity,
    };
    let roles = &state.config.roles;
    if !roles.reviewers.contains(&identity.sub) && !roles.admins.contains(&identity.sub) {
        let body = message_page("This account is not a reviewer.");
        return Ok((StatusCode::FORBIDDEN, Html(body)).into_response());
    }
    let user_id = upsert_user(&state.pool, &identity).await?;
    let now = i64::try_from(state.now_ms()).unwrap_or(i64::MAX);
    let lifetime_sec = state
        .config
        .review
        .session_lifetime_hours
        .saturating_mul(3600);
    let expires =
        now.saturating_add(i64::try_from(lifetime_sec.saturating_mul(1000)).unwrap_or(i64::MAX));
    let token = random_hex(32);
    let csrf = random_hex(32);
    sqlx::query("DELETE FROM review_sessions WHERE expires_at_ms <= $1")
        .bind(now)
        .execute(&state.pool)
        .await?;
    sqlx::query(
        "INSERT INTO review_sessions (token_hash, user_id, created_at_ms, expires_at_ms)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(hash_secret(&token).to_vec())
    .bind(&user_id)
    .bind(now)
    .bind(expires)
    .execute(&state.pool)
    .await?;
    let mut list = cookies(&state, REVIEW_COOKIE, &token, true, lifetime_sec);
    list.extend(cookies(
        &state,
        REVIEW_CSRF_COOKIE,
        &csrf,
        false,
        lifetime_sec,
    ));
    if provider_session.is_some() {
        list.push(crate::auth::provider_cookie("", 0, secure));
    }
    Ok(with_cookies(redirect("/review/"), list))
}

/// `GET /v1/review/me`: who the session is (and proves the gate).
pub async fn me(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let viewer = session_viewer(&state, &headers).await?;
    Ok(Json(json!({
        "display_name": viewer.display_name,
        "role": if viewer.admin { "admin" } else { "reviewer" },
    })))
}

/// `POST /v1/review/logout`: ends the session (CSRF and `Origin` checked).
pub async fn logout(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let viewer = write_viewer(&state, &headers).await?;
    sqlx::query("DELETE FROM review_sessions WHERE token_hash = $1")
        .bind(viewer.session_hash.to_vec())
        .execute(&state.pool)
        .await?;
    let mut list = cookies(&state, REVIEW_COOKIE, "", true, 0);
    list.extend(cookies(&state, REVIEW_CSRF_COOKIE, "", false, 0));
    list.push(crate::auth::provider_cookie(
        "",
        0,
        state.config.server.public_url.starts_with("https://"),
    ));
    Ok(with_cookies(StatusCode::NO_CONTENT.into_response(), list))
}

pub async fn redirect_to_slash() -> Response {
    with_source_link(redirect("/review/"))
}

fn asset(content_type: &'static str, body: &'static str) -> Response {
    asset_response(content_type, body.into_response())
}

/// Content type and the page security headers shared by every `/review/`
/// response, static or server-rendered.
pub(crate) fn asset_response(content_type: &'static str, mut response: Response) -> Response {
    let h = response.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    // Self-contained: nothing is loaded from anywhere else, and no inline or
    // `eval`-style script runs.
    h.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
             img-src 'self' data:; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
        ),
    );
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn with_source_link(mut response: Response) -> Response {
    response.headers_mut().insert(
        axum::http::header::LINK,
        HeaderValue::from_static(concat!(
            "<",
            env!("TRACTION_SOURCE_URL"),
            ">; rel=\"source\""
        )),
    );
    response
}

pub(crate) fn html_page(html: &str) -> Response {
    let source = crate::flamegraph::escape(env!("TRACTION_SOURCE_URL"));
    let footer = format!(
        "<footer><a id=\"corresponding-source\" href=\"{source}\">Corresponding source</a></footer>\n</body>"
    );
    with_source_link(asset_response(
        "text/html; charset=utf-8",
        html.replacen("</body>", &footer, 1).into_response(),
    ))
}

pub async fn index() -> Response {
    html_page(INDEX)
}

pub async fn script() -> Response {
    asset("text/javascript; charset=utf-8", SCRIPT)
}

pub async fn style() -> Response {
    asset("text/css; charset=utf-8", STYLE)
}
