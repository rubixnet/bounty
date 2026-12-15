//! Accounts: the shared OIDC callback, the `AuthProvider` seam, and
//! the pure pieces of the Pairing approval page (HTML, CSRF).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::header::{CACHE_CONTROL, COOKIE, LOCATION, REFERRER_POLICY, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;

use crate::app::AppState;
use crate::error::ApiError;
use crate::oidc::{PENDING_TTL_MS, SESSION_TTL_MS, url_encode};
use crate::token::{random_hex, secure_eq};

/// Who the provider says the browser user is. Users are keyed by `sub`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub sub: String,
    pub display_name: String,
}

/// The flow that requested authentication, saved with the pending state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginPurpose {
    Pairing(String),
    Reviewer,
    Owner,
}

/// What a provider does with a login request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthStep {
    /// Authenticated: continue the requested flow.
    Identified(Identity),
    /// Send the browser elsewhere first (OIDC, from S2).
    Redirect {
        url: String,
        state: String,
        binding: String,
        max_age_sec: u64,
    },
}

/// A boxed future, so the trait stays object-safe without a macro crate.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A completed login. Pairing and review use their existing provider handoffs,
/// while an owner login can issue its browser session directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginDone {
    Pairing { session: String, pair: String },
    Reviewer { session: String },
    Owner(Identity),
}

/// A failed login. Value-free on purpose: nothing the identity provider or
/// the browser sent is echoed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoginError;

/// The cookie that carries a provider session (`Path=/auth`).
pub const SESSION_COOKIE: &str = "traction_session";

pub trait AuthProvider: Send + Sync {
    fn id(&self) -> &'static str;
    /// Begins authentication for a specific flow.
    /// `session` is the value of the provider's session cookie, if the
    /// browser sent one.
    fn begin(&self, purpose: LoginPurpose, session: Option<&str>) -> AuthStep;

    /// Completes a redirect-based login (`GET /auth/callback`). Providers
    /// that never redirect refuse.
    fn callback<'a>(
        &'a self,
        _code: &'a str,
        _state: &'a str,
        _binding: Option<&'a str>,
    ) -> BoxFuture<'a, Result<LoginDone, LoginError>> {
        Box::pin(async { Err(LoginError) })
    }
}

/// Logs everyone in as one configured user. For development and tests only;
/// S2 adds Hack Club OIDC beside it.
pub struct DevAuth {
    pub sub: String,
    pub display_name: String,
}

impl AuthProvider for DevAuth {
    fn id(&self) -> &'static str {
        "dev"
    }

    fn begin(&self, _purpose: LoginPurpose, _session: Option<&str>) -> AuthStep {
        AuthStep::Identified(Identity {
            sub: self.sub.clone(),
            display_name: self.display_name.clone(),
        })
    }
}

/// Reuse the account created by any of the three sign-in flows.
pub(crate) async fn upsert_user<'db>(
    db: impl sqlx::PgExecutor<'db>,
    identity: &Identity,
) -> Result<String, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO users (id, sub, display_name) VALUES ($1, $2, $3)
         ON CONFLICT (sub) DO UPDATE SET display_name = EXCLUDED.display_name
         RETURNING id",
    )
    .bind(random_hex(16))
    .bind(&identity.sub)
    .bind(&identity.display_name)
    .fetch_one(db)
    .await
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    /// Sent by an identity provider that refused the login.
    error: Option<String>,
}

/// Every sign-in returns through the existing registered OAuth redirect URI.
pub async fn callback(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<CallbackQuery>,
) -> Response {
    let secure = state.config.server.public_url.starts_with("https://");
    let mut response = match finish_login(&state, &headers, &query, secure).await {
        Ok(Some(response)) => response,
        Ok(None) => (
            StatusCode::BAD_REQUEST,
            Html(message_page("Sign-in failed. Run the login again.")),
        )
            .into_response(),
        Err(error) => error.into_response(),
    };
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response
}

async fn finish_login(
    state: &AppState,
    headers: &HeaderMap,
    query: &CallbackQuery,
    secure: bool,
) -> Result<Option<Response>, ApiError> {
    let (Some(code), Some(returned_state), None) =
        (query.code.as_deref(), query.state.as_deref(), &query.error)
    else {
        return Ok(None);
    };
    let Some(name) = binding_cookie_name(returned_state, secure) else {
        return Ok(None);
    };
    let binding = cookie_value(headers.get(COOKIE).and_then(|v| v.to_str().ok()), &name);
    let Ok(done) = state.auth.callback(code, returned_state, binding).await else {
        return Ok(None);
    };
    let (location, cookie) = match done {
        LoginDone::Owner(identity) => (
            "/dashboard".to_owned(),
            crate::owner::issue_session(state, headers, &identity).await?,
        ),
        LoginDone::Reviewer { session } => (
            "/auth/review".to_owned(),
            provider_cookie(&session, PENDING_TTL_MS / 1000, secure),
        ),
        LoginDone::Pairing { session, pair } => (
            format!("/auth/login?pair={}", url_encode(&pair)),
            provider_cookie(&session, SESSION_TTL_MS / 1000, secure),
        ),
    };
    let mut response = StatusCode::FOUND.into_response();
    let headers = response.headers_mut();
    headers.insert(LOCATION, HeaderValue::from_str(&location).unwrap());
    headers.append(SET_COOKIE, HeaderValue::from_str(&cookie).unwrap());
    if let Some(cookie) = clear_binding_cookie(returned_state, secure) {
        headers.append(SET_COOKIE, HeaderValue::from_str(&cookie).unwrap());
    }
    Ok(Some(response))
}

/// A separate cookie for each login transaction allows sign-ins in multiple tabs.
pub fn binding_cookie_name(state: &str, secure: bool) -> Option<String> {
    if state.len() != 32 || !state.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let prefix = if secure { "__Host-" } else { "" };
    Some(format!("{prefix}traction_login_{state}"))
}

fn binding_cookie(name: &str, binding: &str, max_age_sec: u64, secure: bool) -> String {
    let (path, secure) = if secure {
        ("/", "; Secure")
    } else {
        ("/auth/callback", "")
    };
    format!("{name}={binding}; Path={path}; HttpOnly; SameSite=Lax; Max-Age={max_age_sec}{secure}")
}

pub fn clear_binding_cookie(state: &str, secure: bool) -> Option<String> {
    Some(binding_cookie(
        &binding_cookie_name(state, secure)?,
        "",
        0,
        secure,
    ))
}

pub fn provider_cookie(value: &str, max_age_sec: u64, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!(
        "{SESSION_COOKIE}={value}; Path=/auth; HttpOnly; SameSite=Lax; Max-Age={max_age_sec}{secure}"
    )
}

pub fn auth_redirect(step: AuthStep, secure: bool) -> Response {
    let AuthStep::Redirect {
        url,
        state,
        binding,
        max_age_sec,
    } = step
    else {
        unreachable!("only a redirect step has a destination");
    };
    let mut response = StatusCode::FOUND.into_response();
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(value) = HeaderValue::from_str(&url) {
        headers.insert(LOCATION, value);
    }
    if let Some(name) = binding_cookie_name(&state, secure)
        && let Ok(value) =
            HeaderValue::from_str(&binding_cookie(&name, &binding, max_age_sec, secure))
    {
        headers.insert(SET_COOKIE, value);
    }
    response
}

pub const CSRF_COOKIE: &str = "traction_csrf";

/// Double-submit CSRF: the cookie and the form field must both exist and
/// match. A cross-site page can neither read nor set the SameSite cookie.
pub fn csrf_ok(cookie: Option<&str>, field: Option<&str>) -> bool {
    match (cookie, field) {
        (Some(cookie), Some(field)) if cookie.len() >= 32 => {
            secure_eq(cookie.as_bytes(), field.as_bytes())
        }
        _ => false,
    }
}

/// A foreign `Origin` is refused; a missing one is allowed (non-browser).
pub fn origin_ok(origin: Option<&str>, host: Option<&str>) -> bool {
    let Some(origin) = origin else {
        return true;
    };
    let authority = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"));
    matches!((authority, host), (Some(a), Some(h)) if a == h)
}

/// The value of cookie `name` in a `Cookie` header.
pub fn cookie_value<'a>(header: Option<&'a str>, name: &str) -> Option<&'a str> {
    header?.split(';').find_map(|pair| {
        let (key, value) = pair.trim().split_once('=')?;
        (key == name).then_some(value)
    })
}

fn escape(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '&' => "&amp;".to_owned(),
            '<' => "&lt;".to_owned(),
            '>' => "&gt;".to_owned(),
            '"' => "&quot;".to_owned(),
            '\'' => "&#39;".to_owned(),
            c => c.to_string(),
        })
        .collect()
}

fn page(body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>Traction</title></head><body>{body}</body></html>"
    )
}

/// The one plain HTML page of Pairing: the code, the device and a
/// CSRF-protected **Approve device** button. Viewing it approves nothing.
pub fn approval_page(pair_code: &str, device_label: &str, user: &str, csrf: &str) -> String {
    page(&format!(
        "<h1>Approve device</h1>\
         <p>Signed in as <strong>{user}</strong>.</p>\
         <p>Pairing code: <strong>{code}</strong></p>\
         <p>Device: {label}</p>\
         <p>Only approve if this code matches the one shown by <code>traction login</code>.</p>\
         <form method=\"post\" action=\"/auth/approve\">\
         <input type=\"hidden\" name=\"pair\" value=\"{code}\">\
         <input type=\"hidden\" name=\"csrf\" value=\"{csrf}\">\
         <button type=\"submit\">Approve device</button></form>",
        user = escape(user),
        code = escape(pair_code),
        label = escape(device_label),
        csrf = escape(csrf),
    ))
}

pub fn message_page(message: &str) -> String {
    page(&format!("<h1>Traction</h1><p>{}</p>", escape(message)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dev_provider_identifies_the_configured_user() {
        let provider = DevAuth {
            sub: "u1".into(),
            display_name: "U".into(),
        };
        assert_eq!(
            provider.begin(LoginPurpose::Pairing("CODE".into()), None),
            AuthStep::Identified(Identity {
                sub: "u1".into(),
                display_name: "U".into()
            })
        );
    }

    #[test]
    fn csrf_needs_a_matching_cookie_and_field() {
        let token = "a".repeat(64);
        assert!(csrf_ok(Some(&token), Some(&token)));
        assert!(!csrf_ok(None, Some(&token)));
        assert!(!csrf_ok(Some(&token), None));
        assert!(!csrf_ok(Some(&token), Some(&"b".repeat(64))));
        // A short or empty value never passes, even when both match.
        assert!(!csrf_ok(Some(""), Some("")));
        assert!(!csrf_ok(Some("abc"), Some("abc")));
    }

    #[test]
    fn a_foreign_origin_is_refused() {
        assert!(origin_ok(None, Some("srv:8080")));
        assert!(origin_ok(Some("http://srv:8080"), Some("srv:8080")));
        assert!(origin_ok(Some("https://srv"), Some("srv")));
        assert!(!origin_ok(Some("http://evil.example"), Some("srv:8080")));
        assert!(!origin_ok(Some("null"), Some("srv:8080")));
    }

    #[test]
    fn cookies_are_picked_by_name() {
        assert_eq!(
            cookie_value(Some("a=1; traction_csrf=xyz; b=2"), CSRF_COOKIE),
            Some("xyz")
        );
        assert_eq!(cookie_value(Some("a=1"), CSRF_COOKIE), None);
        assert_eq!(cookie_value(None, CSRF_COOKIE), None);
    }

    #[test]
    fn the_page_escapes_what_it_shows_and_posts_to_approve() {
        let html = approval_page("AB-CD", "<script>x</script>", "me&you", "tok");
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("me&amp;you"));
        assert!(html.contains("Approve device"));
        assert!(html.contains("method=\"post\""));
        assert!(html.contains("name=\"csrf\" value=\"tok\""));
    }
}
