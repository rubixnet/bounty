//! Browser sessions for account owners. Axum authenticates the cookie
//! and protects writes. Next.js receives no session credentials.

mod connections;
pub(crate) mod dashboard;
mod visibility;

use std::sync::Arc;

use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, COOKIE, ORIGIN, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::map_response;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;

use crate::app::AppState;
use crate::auth::{AuthStep, Identity, LoginPurpose, auth_redirect, cookie_value, upsert_user};
use crate::error::ApiError;
use crate::oidc::SESSION_TTL_MS;
use crate::token::{hash_secret, hex_encode, random_hex, secure_eq};

pub(crate) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .merge(connections::routes())
        .merge(dashboard::routes())
        .merge(visibility::routes())
        .route("/auth/sign-in", get(sign_in))
        .route("/auth/session", get(current_owner))
        .route("/auth/logout", post(logout))
        .layer(map_response(uncacheable))
}

pub(crate) async fn uncacheable(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn cookie_name(secure: bool) -> &'static str {
    if secure {
        "__Host-traction_owner"
    } else {
        "traction_owner"
    }
}

fn session_cookie(token: &str, lifetime_sec: u64, secure: bool) -> String {
    let name = cookie_name(secure);
    let secure = if secure { "; Secure" } else { "" };
    format!("{name}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={lifetime_sec}{secure}")
}

fn secure(state: &AppState) -> bool {
    state.config.server.public_url.starts_with("https://")
}

fn session_token<'a>(state: &AppState, headers: &'a HeaderMap) -> Option<&'a str> {
    let cookies = headers.get(COOKIE).and_then(|value| value.to_str().ok());
    cookie_value(cookies, cookie_name(secure(state)))
        .filter(|t| t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn now_ms(state: &AppState) -> i64 {
    i64::try_from(state.now_ms()).unwrap_or(i64::MAX)
}

async fn sign_in(State(state): State<Arc<AppState>>) -> Result<Response, ApiError> {
    match state.auth.begin(LoginPurpose::Owner, None) {
        step @ AuthStep::Redirect { .. } => Ok(auth_redirect(step, secure(&state))),
        AuthStep::Identified(_) => Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "oidc_required",
        )),
    }
}

pub(crate) async fn issue_session(
    state: &AppState,
    headers: &HeaderMap,
    identity: &Identity,
) -> Result<String, ApiError> {
    let mut tx = state.pool.begin().await?;
    let user_id = upsert_user(&mut *tx, identity).await?;
    let token = random_hex(32);
    let now = now_ms(state);
    let expires = now.saturating_add(SESSION_TTL_MS as i64);
    let previous = session_token(state, headers).map(hash_secret);
    sqlx::query("DELETE FROM owner_sessions WHERE expires_at_ms <= $1 OR token_hash = $2")
        .bind(now)
        .bind(previous.as_ref().map(<[u8; 32]>::as_slice))
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO owner_sessions (token_hash, user_id, expires_at_ms) VALUES ($1,$2,$3)",
    )
    .bind(hash_secret(&token).as_slice())
    .bind(user_id)
    .bind(expires)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(session_cookie(&token, SESSION_TTL_MS / 1000, secure(state)))
}

pub(crate) struct OwnerSession {
    pub user_id: String,
    pub display_name: String,
    token_hash: [u8; 32],
    csrf_token: String,
    expires_at_ms: i64,
}

pub(crate) async fn session(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<OwnerSession, ApiError> {
    let token = session_token(state, headers).ok_or_else(ApiError::unauthorized)?;
    let token_hash = hash_secret(token);
    let account: Option<(String, String, i64)> = sqlx::query_as(
        "SELECT u.id, u.display_name, s.expires_at_ms FROM owner_sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = $1 AND s.expires_at_ms > $2",
    )
    .bind(token_hash.as_slice())
    .bind(now_ms(state))
    .fetch_optional(&state.pool)
    .await?;
    let (user_id, display_name, expires_at_ms) = account.ok_or_else(ApiError::unauthorized)?;
    // The browser can receive this proof without receiving the HttpOnly token.
    let csrf_token = hex_encode(&hash_secret(&format!("traction-owner-csrf:{token}")));
    Ok(OwnerSession {
        user_id,
        display_name,
        token_hash,
        csrf_token,
        expires_at_ms,
    })
}

pub(crate) async fn write_session(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<OwnerSession, ApiError> {
    let origin = state.config.server.public_url.trim_end_matches('/');
    let forbidden = || ApiError::new(StatusCode::FORBIDDEN, "forbidden");
    let mut origins = headers.get_all(ORIGIN).iter();
    if origins.next().and_then(|value| value.to_str().ok()) != Some(origin)
        || origins.next().is_some()
    {
        return Err(forbidden());
    }
    let session = session(state, headers).await?;
    let csrf = headers.get("x-csrf-token").map(HeaderValue::as_bytes);
    if !csrf.is_some_and(|value| secure_eq(value, session.csrf_token.as_bytes())) {
        return Err(forbidden());
    }
    Ok(session)
}

async fn current_owner(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let owner = session(&state, &headers).await?;
    Ok(Json(json!({
        "user_id": owner.user_id,
        "display_name": owner.display_name,
        "csrf_token": owner.csrf_token,
    }))
    .into_response())
}

async fn logout(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let owner = write_session(&state, &headers).await?;
    sqlx::query("DELETE FROM owner_sessions WHERE token_hash = $1")
        .bind(owner.token_hash.as_slice())
        .execute(&state.pool)
        .await?;
    let cookie = session_cookie("", 0, secure(&state));
    Ok((StatusCode::NO_CONTENT, [(SET_COOKIE, cookie)]).into_response())
}

#[cfg(test)]
mod tests {
    use super::session_cookie;

    #[test]
    fn the_https_session_cookie_is_secure_and_locked_to_the_issuing_host() {
        assert_eq!(
            session_cookie("token", 1800, true),
            "__Host-traction_owner=token; Path=/; HttpOnly; SameSite=Lax; Max-Age=1800; Secure",
        );
        assert_eq!(
            session_cookie("", 0, true),
            "__Host-traction_owner=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0; Secure",
        );
    }
}
