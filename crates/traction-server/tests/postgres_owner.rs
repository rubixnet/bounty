//! The account browser flow against Axum, Postgres and the real signed OIDC
//! fixture. Only the external identity provider is substituted.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use common::idp::{self, Behaviour, Idp};
use common::{Reply, TestServer, database_url, device_key, http, post_json, start};
use serde_json::{Value, json};
use traction_core::sync::{PairingPollResponse, PairingStartResponse, PairingStatus};
use traction_server::config::Config;
use traction_server::oidc::SESSION_TTL_MS;

const NOW: u64 = 1_795_695_000_000;

async fn serve(url: &str) -> (TestServer, Idp, Arc<AtomicU64>) {
    let idp = idp::start(NOW).await;
    let secret = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(secret.path(), idp::CLIENT_SECRET).unwrap();
    let config = Config {
        auth: idp::auth_config(&idp, secret.path()),
        ..Config::default()
    };
    let now = Arc::new(AtomicU64::new(NOW));
    let clock = Arc::clone(&now);
    let server = start(
        url,
        config,
        Some(Arc::new(move || clock.load(Ordering::SeqCst) * 1000)),
    )
    .await;
    (server, idp, now)
}

async fn get(server: &TestServer, path: &str, cookie: Option<&str>) -> Reply {
    http(
        "GET",
        format!("{}{path}", server.base),
        None,
        cookie
            .into_iter()
            .map(|value| ("cookie", value.to_owned()))
            .collect(),
        None,
    )
    .await
}

fn cookie_pair(header: &str) -> &str {
    header.split(';').next().unwrap()
}

async fn login_redirect(server: &TestServer, path: &str, cookie: Option<&str>) -> (String, String) {
    let entry = get(server, path, cookie).await;
    assert_eq!(entry.status, 302, "{}", entry.body);
    assert_eq!(entry.cache_control.as_deref(), Some("no-store"));
    let binding = entry.set_cookie.unwrap();
    assert!(binding.contains("HttpOnly; SameSite=Lax; Max-Age=600"));
    assert!(binding.contains("Path=/auth/callback"));
    let authorize = http("GET", entry.location.unwrap(), None, vec![], None).await;
    assert_eq!(authorize.status, 302, "{}", authorize.body);
    let callback = authorize.location.unwrap();
    assert!(callback.starts_with(&format!("{}/auth/callback?", server.base)));
    (callback, cookie_pair(&binding).to_owned())
}

async fn callback(location: String, cookie: String) -> Reply {
    http("GET", location, None, vec![("cookie", cookie)], None).await
}

async fn owner_login(server: &TestServer, previous: Option<&str>) -> String {
    let (location, binding) = login_redirect(server, "/auth/sign-in", previous).await;
    let cookies = previous.map_or_else(|| binding.clone(), |old| format!("{binding}; {old}"));
    let reply = callback(location, cookies).await;
    assert_eq!(reply.status, 302, "{}", reply.body);
    assert_eq!(reply.location.as_deref(), Some("/dashboard"));
    assert_eq!(reply.cache_control.as_deref(), Some("no-store"));
    assert!(reply.body.is_empty());
    let session = reply.set_cookie.unwrap();
    assert!(session.starts_with("traction_owner="), "{session}");
    assert!(session.ends_with("; Path=/; HttpOnly; SameSite=Lax; Max-Age=1800"));
    assert!(!session.contains("Domain="));
    assert!(
        reply
            .set_cookies
            .iter()
            .all(|cookie| !cookie.starts_with("traction_session="))
    );
    cookie_pair(&session).to_owned()
}

async fn owner_session(server: &TestServer, cookie: &str) -> Value {
    let reply = get(server, "/auth/session", Some(cookie)).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(reply.cache_control.as_deref(), Some("no-store"));
    assert!(!reply.body.contains(cookie.split_once('=').unwrap().1));
    let body: Value = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(body["display_name"], "Ada Lovelace");
    assert!(body.get("device_token").is_none());
    assert!(body.get("roles").is_none());
    body
}

async fn logout(
    server: &TestServer,
    session: &str,
    csrf: Option<&str>,
    origin: Option<&str>,
) -> Reply {
    let mut headers = vec![("cookie", session.to_owned())];
    headers.extend(csrf.map(|value| ("x-csrf-token", value.to_owned())));
    headers.extend(origin.map(|value| ("origin", value.to_owned())));
    http(
        "POST",
        format!("{}/auth/logout", server.base),
        None,
        headers,
        None,
    )
    .await
}

#[tokio::test]
async fn new_and_returning_owners_get_expiring_sessions_and_can_sign_out() {
    let Some(url) = database_url() else { return };
    let (server, _idp, clock) = serve(&url).await;
    let signed_out = get(&server, "/auth/session", None).await;
    assert_eq!(signed_out.status, 401);
    assert_eq!(signed_out.cache_control.as_deref(), Some("no-store"));

    let first = owner_login(&server, None).await;
    let owner = owner_session(&server, &first).await;
    let second = owner_login(&server, Some(&first)).await;
    assert_ne!(first, second);
    let returning = owner_session(&server, &second).await;
    assert_eq!(returning["user_id"], owner["user_id"]);
    assert_ne!(returning["csrf_token"], owner["csrf_token"]);
    assert_eq!(
        get(&server, "/auth/session", Some(&first)).await.status,
        401
    );
    let users: Vec<String> = sqlx::query_scalar("SELECT sub FROM users")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert_eq!(users, ["hc-user-1"]);

    let csrf = returning["csrf_token"].as_str().unwrap();
    let wrong_scheme = server.base.replacen("http://", "https://", 1);
    for (supplied_csrf, origin) in [
        (None, Some(server.base.as_str())),
        (owner["csrf_token"].as_str(), Some(server.base.as_str())),
        (Some(csrf), None),
        (Some(csrf), Some("https://elsewhere.example")),
        (Some(csrf), Some(wrong_scheme.as_str())),
    ] {
        let refused = logout(&server, &second, supplied_csrf, origin).await;
        assert_eq!(refused.status, 403);
        assert_eq!(refused.cache_control.as_deref(), Some("no-store"));
    }
    assert_eq!(
        get(&server, "/auth/logout", Some(&second)).await.status,
        405
    );
    let signed_out = logout(&server, &second, Some(csrf), Some(&server.base)).await;
    assert_eq!(signed_out.status, 204);
    assert_eq!(signed_out.cache_control.as_deref(), Some("no-store"));
    assert_eq!(
        signed_out.set_cookie.as_deref(),
        Some("traction_owner=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"),
    );
    assert_eq!(
        get(&server, "/auth/session", Some(&second)).await.status,
        401
    );

    let expiring = owner_login(&server, None).await;
    let expiring_csrf = owner_session(&server, &expiring).await["csrf_token"]
        .as_str()
        .unwrap()
        .to_owned();
    clock.fetch_add(SESSION_TTL_MS, Ordering::SeqCst);
    assert_eq!(
        get(&server, "/auth/session", Some(&expiring)).await.status,
        401
    );
    assert_eq!(
        logout(&server, &expiring, Some(&expiring_csrf), Some(&server.base))
            .await
            .status,
        401,
    );
}

#[tokio::test]
async fn invalid_state_or_id_token_never_creates_an_owner_session() {
    let Some(url) = database_url() else { return };
    let (server, idp, _) = serve(&url).await;
    let (location, binding) = login_redirect(&server, "/auth/sign-in", None).await;
    let (prefix, _) = location.rsplit_once("state=").unwrap();
    let unknown_state =
        callback(format!("{prefix}state={}", "0".repeat(32)), binding.clone()).await;
    assert_eq!(unknown_state.status, 400);
    assert_eq!(unknown_state.cache_control.as_deref(), Some("no-store"));
    assert!(unknown_state.set_cookies.is_empty());
    assert_eq!(*idp.state.token_requests.lock().unwrap(), 0);

    idp.set_behaviour(Behaviour::SignedByAnotherKey);
    let invalid_id_token = callback(location.clone(), binding.clone()).await;
    assert_eq!(invalid_id_token.status, 400);
    assert_eq!(invalid_id_token.cache_control.as_deref(), Some("no-store"));
    assert!(invalid_id_token.set_cookies.is_empty());
    assert!(!invalid_id_token.body.contains("Ada Lovelace"));
    assert_eq!(*idp.state.token_requests.lock().unwrap(), 1);
    assert_eq!(callback(location, binding).await.status, 400);
    assert_eq!(*idp.state.token_requests.lock().unwrap(), 1);

    for table in ["users", "owner_sessions"] {
        let rows: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                .fetch_one(&server.pool)
                .await
                .unwrap();
        assert_eq!(rows, 0, "{table}");
    }
}

#[tokio::test]
async fn pairing_still_needs_approval_and_an_owner_is_not_a_reviewer() {
    let Some(url) = database_url() else { return };
    let (server, _idp, _) = serve(&url).await;
    let request = json!({
        "public_key": device_key(51).verifying_key().to_hex(),
        "device_label": "Test laptop",
    });
    let pairing = post_json(
        format!("{}/v1/pairings", server.base),
        None,
        request.to_string(),
    )
    .await;
    assert_eq!(pairing.status, 200, "{}", pairing.body);
    let pairing: PairingStartResponse = serde_json::from_str(&pairing.body).unwrap();
    let path = pairing.login_url.strip_prefix(&server.base).unwrap();
    let (location, binding) = login_redirect(&server, path, None).await;
    let signed_in = callback(location, binding).await;
    assert_eq!(signed_in.location.as_deref(), Some(path));
    let pairing_session = signed_in.set_cookie.unwrap();
    let pairing_session = cookie_pair(&pairing_session);
    let approval = get(&server, path, Some(pairing_session)).await;
    assert_eq!(approval.status, 200);
    assert!(approval.body.contains("Approve device"));
    let approval_cookie = approval.set_cookie.unwrap();
    let approval_cookie = cookie_pair(&approval_cookie);
    let csrf = approval_cookie.split_once('=').unwrap().1;

    let poll = || async {
        let request = json!({"pair_code": pairing.pair_code, "poll_secret": pairing.poll_secret});
        let reply = post_json(
            format!("{}/v1/pairings/poll", server.base),
            None,
            request.to_string(),
        )
        .await;
        serde_json::from_str::<PairingPollResponse>(&reply.body).unwrap()
    };
    let pending = poll().await;
    assert_eq!(pending.status, PairingStatus::Pending);
    assert!(pending.device_token.is_none());
    let approve = http(
        "POST",
        format!("{}/auth/approve", server.base),
        None,
        vec![
            ("cookie", format!("{pairing_session}; {approval_cookie}")),
            ("origin", server.base.clone()),
        ],
        Some((
            format!("pair={}&csrf={csrf}", pairing.pair_code),
            "application/x-www-form-urlencoded",
        )),
    )
    .await;
    assert_eq!(approve.status, 200, "{}", approve.body);
    let paired = poll().await;
    assert_eq!(paired.status, PairingStatus::Approved);
    let existing: String = sqlx::query_scalar("SELECT id FROM users WHERE sub = 'hc-user-1'")
        .fetch_one(&server.pool)
        .await
        .unwrap();

    assert_eq!(
        get(&server, "/auth/session", Some(pairing_session))
            .await
            .status,
        401
    );
    let owner = owner_login(&server, None).await;
    assert_eq!(owner_session(&server, &owner).await["user_id"], existing);
    assert_eq!(get(&server, "/v1/me", Some(&owner)).await.status, 401);
    assert_eq!(
        get(&server, "/v1/review/me", Some(&owner)).await.status,
        401
    );
    let (location, binding) = login_redirect(&server, "/auth/review", Some(&owner)).await;
    let signed_in = callback(location, binding).await;
    assert_eq!(signed_in.location.as_deref(), Some("/auth/review"));
    let provider_cookie = signed_in.set_cookie.unwrap();
    let forbidden = get(&server, "/auth/review", Some(cookie_pair(&provider_cookie))).await;
    assert_eq!(forbidden.status, 403);
    assert!(forbidden.set_cookies.is_empty());
}
