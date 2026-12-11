//! Seam: the reviewer session gate (spec 5b-1) over a real Postgres 17
//! (Linux CI, ADR 0006): sign-in through the `AuthProvider`, the hashed
//! server-side session, the role gate, device tokens refused, and CSRF plus
//! `Origin` on state-changing routes.

mod common;

use common::*;
use traction_server::config::Config;
use traction_server::token::hash_secret;

fn config(dev_sub: &str, reviewers: &[&str], admins: &[&str]) -> Config {
    let mut config = Config::default();
    config.auth.dev_sub = dev_sub.into();
    config.roles.reviewers = reviewers.iter().map(|s| (*s).to_owned()).collect();
    config.roles.admins = admins.iter().map(|s| (*s).to_owned()).collect();
    config
}

async fn get(server: &TestServer, path: &str, headers: Vec<(&'static str, String)>) -> Reply {
    http("GET", format!("{}{path}", server.base), None, headers, None).await
}

/// The `Set-Cookie` line for cookie `name` scoped to `path`.
fn cookie_for(reply: &Reply, name: &str, path: &str) -> Option<String> {
    reply
        .set_cookies
        .iter()
        .find(|c| c.starts_with(&format!("{name}=")) && c.contains(&format!("Path={path};")))
        .cloned()
}

fn value_of(cookie: &str) -> String {
    let first = cookie.split(';').next().unwrap();
    first.split_once('=').unwrap().1.to_owned()
}

struct Browser {
    session: String,
    csrf: String,
}

impl Browser {
    fn cookies(&self) -> Vec<(&'static str, String)> {
        vec![(
            "cookie",
            format!(
                "traction_review={}; traction_review_csrf={}",
                self.session, self.csrf
            ),
        )]
    }
}

async fn sign_in(server: &TestServer) -> (Reply, Browser) {
    let reply = get(server, "/auth/review", vec![]).await;
    assert_eq!(reply.status, 302, "{}", reply.body);
    let session = cookie_for(&reply, "traction_review", "/review").expect("session cookie");
    let csrf = cookie_for(&reply, "traction_review_csrf", "/review").expect("csrf cookie");
    let browser = Browser {
        session: value_of(&session),
        csrf: value_of(&csrf),
    };
    (reply, browser)
}

#[tokio::test]
async fn a_listed_reviewer_gets_a_scoped_hashed_session() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("rev", &["rev"], &[]), None).await;
    let (reply, browser) = sign_in(&server).await;
    assert_eq!(reply.location.as_deref(), Some("/review/"));

    // HttpOnly + SameSite=Strict, once for each of the two scoped paths and
    // never for /auth (that is the provider's `traction_session`).
    for path in ["/review", "/v1/review"] {
        let cookie = cookie_for(&reply, "traction_review", path).unwrap();
        assert!(cookie.contains("HttpOnly"), "{cookie}");
        assert!(cookie.contains("SameSite=Strict"), "{cookie}");
        assert!(cookie.contains("Max-Age=28800"), "8 h by default: {cookie}");
        let csrf = cookie_for(&reply, "traction_review_csrf", path).unwrap();
        assert!(csrf.contains("SameSite=Strict"), "{csrf}");
        assert!(!csrf.contains("HttpOnly"), "the page must read it: {csrf}");
    }
    assert!(!reply.set_cookies.iter().any(|c| c.contains("Path=/auth")));
    assert!(
        !reply
            .set_cookies
            .iter()
            .any(|c| c.contains("traction_session"))
    );

    // Only a hash of the cookie value is stored; the lifetime is 8 hours.
    let (stored, created, expires): (Vec<u8>, i64, i64) =
        sqlx::query_as("SELECT token_hash, created_at_ms, expires_at_ms FROM review_sessions")
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(stored, hash_secret(&browser.session).to_vec());
    assert_ne!(stored, browser.session.as_bytes());
    assert_eq!(expires - created, 8 * 3600 * 1000);

    let me = get(&server, "/v1/review/me", browser.cookies()).await;
    assert_eq!(me.status, 200, "{}", me.body);
    let me: serde_json::Value = serde_json::from_str(&me.body).unwrap();
    assert_eq!(me["role"], "reviewer");
}

#[tokio::test]
async fn an_admin_also_gets_a_session() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("boss", &[], &["boss"]), None).await;
    let (_, browser) = sign_in(&server).await;
    let me = get(&server, "/v1/review/me", browser.cookies()).await;
    assert_eq!(me.status, 200);
    assert!(me.body.contains("admin"));
}

#[tokio::test]
async fn a_non_reviewer_gets_403_and_no_session() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("nobody", &["someone-else"], &[]), None).await;
    let reply = get(&server, "/auth/review", vec![]).await;
    assert_eq!(reply.status, 403);
    assert!(reply.set_cookies.is_empty());
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM review_sessions")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn anonymous_is_401_and_a_session_whose_role_was_removed_is_403() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("rev", &["rev"], &[]), None).await;
    let anon = get(&server, "/v1/review/me", vec![]).await;
    assert_eq!(anon.status, 401);
    let forged = get(
        &server,
        "/v1/review/me",
        vec![("cookie", "traction_review=not-a-session".into())],
    )
    .await;
    assert_eq!(forged.status, 401);

    // A live session for a `sub` the config does not list (the role was
    // removed after sign-in) is a 403: the role is checked on every request.
    let removed = start(&url, config("rev", &["someone-else"], &[]), None).await;
    sqlx::query("INSERT INTO users (id, sub, display_name) VALUES ('u1', 'rev', 'Rev')")
        .execute(&removed.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO review_sessions (token_hash, user_id, created_at_ms, expires_at_ms)
         VALUES ($1, 'u1', 0, 9999999999999)",
    )
    .bind(hash_secret("seeded").to_vec())
    .execute(&removed.pool)
    .await
    .unwrap();
    let browser = Browser {
        session: "seeded".into(),
        csrf: "x".repeat(64),
    };
    for path in [
        "/v1/review/me",
        "/v1/review/submissions",
        "/v1/review/submissions/x",
        "/v1/review/submissions/x/timeline",
        "/v1/review/submissions/x/frames",
        "/v1/review/submissions/x/frames/1-00",
    ] {
        let denied = get(&removed, path, browser.cookies()).await;
        assert_eq!(denied.status, 403, "{path}");
    }
    // The Review Page and its combined view data are gated the same way.
    for path in ["/v1/review/submissions/x/view", "/review/submissions/x"] {
        let denied = get(&removed, path, browser.cookies()).await;
        assert_eq!(denied.status, 403, "{path}");
    }
}

#[tokio::test]
async fn an_expired_session_is_refused() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("rev", &["rev"], &[]), None).await;
    let (_, browser) = sign_in(&server).await;
    sqlx::query("UPDATE review_sessions SET expires_at_ms = 1")
        .execute(&server.pool)
        .await
        .unwrap();
    let me = get(&server, "/v1/review/me", browser.cookies()).await;
    assert_eq!(me.status, 401);
}

#[tokio::test]
async fn the_lifetime_is_the_review_config() {
    let Some(url) = database_url() else { return };
    let mut cfg = config("rev", &["rev"], &[]);
    cfg.review.session_lifetime_hours = 1;
    let server = start(&url, cfg, None).await;
    let (reply, _) = sign_in(&server).await;
    let cookie = cookie_for(&reply, "traction_review", "/review").unwrap();
    assert!(cookie.contains("Max-Age=3600"), "{cookie}");
}

#[tokio::test]
async fn a_device_bearer_token_cannot_use_the_review_ui() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("dev-user", &["dev-user"], &[]), None).await;
    let (token, _) = pair(&server, &device_key(7), None).await;
    // The dev user is a listed reviewer and holds a valid device token, yet
    // the token alone opens nothing under /v1/review.
    let reply = http(
        "GET",
        format!("{}/v1/review/me", server.base),
        Some(token.clone()),
        vec![],
        None,
    )
    .await;
    assert_eq!(reply.status, 401);
    let logout = http(
        "POST",
        format!("{}/v1/review/logout", server.base),
        Some(token),
        vec![],
        None,
    )
    .await;
    assert_eq!(logout.status, 401);
}

async fn logout(
    server: &TestServer,
    browser: &Browser,
    extra: Vec<(&'static str, String)>,
) -> Reply {
    let mut headers = browser.cookies();
    headers.extend(extra);
    http(
        "POST",
        format!("{}/v1/review/logout", server.base),
        None,
        headers,
        None,
    )
    .await
}

#[tokio::test]
async fn state_changing_routes_need_csrf_and_a_same_origin_request() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("rev", &["rev"], &[]), None).await;
    let (_, browser) = sign_in(&server).await;
    let host = server.base.trim_start_matches("http://").to_owned();

    // No CSRF header and a wrong one: refused, session intact.
    assert_eq!(logout(&server, &browser, vec![]).await.status, 403);
    let wrong = vec![("x-csrf-token", "b".repeat(64))];
    assert_eq!(logout(&server, &browser, wrong).await.status, 403);
    // A foreign Origin is refused even with the right token.
    let foreign = vec![
        ("x-csrf-token", browser.csrf.clone()),
        ("origin", "http://evil.example".into()),
    ];
    assert_eq!(logout(&server, &browser, foreign).await.status, 403);
    let null_origin = vec![
        ("x-csrf-token", browser.csrf.clone()),
        ("origin", "null".into()),
    ];
    assert_eq!(logout(&server, &browser, null_origin).await.status, 403);
    let still = get(&server, "/v1/review/me", browser.cookies()).await;
    assert_eq!(still.status, 200);

    // Anonymous is 401 before any CSRF talk.
    let anon = http(
        "POST",
        format!("{}/v1/review/logout", server.base),
        None,
        vec![("x-csrf-token", browser.csrf.clone())],
        None,
    )
    .await;
    assert_eq!(anon.status, 401);

    // Same-origin with the matching double-submit token ends the session.
    let ok = vec![
        ("x-csrf-token", browser.csrf.clone()),
        ("origin", format!("http://{host}")),
    ];
    let done = logout(&server, &browser, ok).await;
    assert_eq!(done.status, 204);
    assert!(done.set_cookies.iter().all(|c| c.contains("Max-Age=0")));
    let gone = get(&server, "/v1/review/me", browser.cookies()).await;
    assert_eq!(gone.status, 401);
}

#[tokio::test]
async fn deleting_the_user_deletes_their_sessions() {
    let Some(url) = database_url() else { return };
    let server = start(&url, config("rev", &["rev"], &[]), None).await;
    sign_in(&server).await;
    sqlx::query("DELETE FROM users WHERE sub = 'rev'")
        .execute(&server.pool)
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM review_sessions")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn a_reviewer_sign_in_through_oidc_hops_back_to_auth_review_and_gets_a_session() {
    let Some(url) = database_url() else { return };
    const NOW: u64 = 1_795_694_400_000 + 600_000;
    let idp = common::idp::start(NOW).await;
    let secret_dir = tempfile::tempdir().unwrap();
    let secret_file = secret_dir.path().join("oidc.secret");
    std::fs::write(&secret_file, format!("{}\n", common::idp::CLIENT_SECRET)).unwrap();
    let mut cfg = Config {
        auth: common::idp::auth_config(&idp, &secret_file),
        ..Config::default()
    };
    // The recorded identity provider signs in the `sub` `hc-user-1`.
    cfg.roles.reviewers = vec!["hc-user-1".into()];
    let server = start(&url, cfg, Some(fixed_clock(NOW))).await;

    // No provider session yet: the entry point sends the browser to the IdP,
    // which sends it back to the callback.
    let entry = get(&server, "/auth/review", vec![]).await;
    assert_eq!(entry.status, 302);
    let authorize = entry.location.unwrap();
    assert!(authorize.starts_with(&idp.base), "{authorize}");
    let binding = entry.set_cookie.unwrap();
    assert!(binding.contains("HttpOnly; SameSite=Lax; Max-Age=600"));
    assert!(binding.contains("Path=/auth/callback"));
    let binding = binding.split(';').next().unwrap().to_owned();
    let back = http("GET", authorize, None, vec![], None).await;
    assert_eq!(back.status, 302);
    let location = back.location.unwrap();
    let refused = http("GET", location.clone(), None, vec![], None).await;
    assert_eq!(refused.status, 400);
    let mismatched = http(
        "GET",
        location.clone(),
        None,
        vec![(
            "cookie",
            format!("{}={}", binding.split_once('=').unwrap().0, "0".repeat(64),),
        )],
        None,
    )
    .await;
    assert_eq!(mismatched.status, 400);
    assert_eq!(*idp.state.token_requests.lock().unwrap(), 0);
    let callback = http("GET", location, None, vec![("cookie", binding)], None).await;
    assert_eq!(callback.status, 302, "{}", callback.body);
    // The callback returns to the reviewer entry point, not to Pairing.
    assert_eq!(callback.location.as_deref(), Some("/auth/review"));
    let provider_session = callback
        .set_cookie
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    assert!(provider_session.starts_with("traction_session="));

    // With the provider session the entry point issues the review session.
    let signed_in = get(
        &server,
        "/auth/review",
        vec![("cookie", provider_session.clone())],
    )
    .await;
    assert_eq!(signed_in.status, 302, "{}", signed_in.body);
    let session = cookie_for(&signed_in, "traction_review", "/v1/review").expect("session cookie");
    let me = get(
        &server,
        "/v1/review/me",
        vec![("cookie", session.split(';').next().unwrap().to_owned())],
    )
    .await;
    assert_eq!(me.status, 200, "{}", me.body);
    assert!(me.body.contains("reviewer"));
    let browser = Browser {
        session: value_of(&session),
        csrf: value_of(&cookie_for(&signed_in, "traction_review_csrf", "/v1/review").unwrap()),
    };
    let done = logout(
        &server,
        &browser,
        vec![("x-csrf-token", browser.csrf.clone())],
    )
    .await;
    assert_eq!(done.status, 204);
    let provider = cookie_for(&done, "traction_session", "/auth").unwrap();
    assert!(provider.contains("Max-Age=0"));
    let retried = get(&server, "/auth/review", vec![("cookie", provider_session)]).await;
    assert!(retried.location.as_ref().unwrap().starts_with(&idp.base));
    assert!(cookie_for(&retried, "traction_review", "/v1/review").is_none());
}
