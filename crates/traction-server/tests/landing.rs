//! The browser uses only the Axum origin. Anonymous review requests must be
//! rejected before a database lookup.
mod common;

use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

use common::review_fixtures::{
    MIN, MINUTES, PROJECT_B, WINDOW, now_ms, seed_project_b, stack_with_config, submit_synced,
    sync_project,
};
use sqlx::postgres::PgPoolOptions;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use traction_server::{app::router, config::Config};

async fn serve(web_port: u16) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let pool = PgPoolOptions::new()
        .connect_lazy("postgres://nobody@127.0.0.1:1/none")
        .unwrap();
    let config = Config::parse(&format!(
        "[server]\npublic_url = '{origin}'\nweb_port = {web_port}"
    ))
    .unwrap();
    let app = router(Arc::new(common::build_state(pool, config, None)));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    origin
}

#[tokio::test]
async fn reserved_paths_cannot_reach_the_web_server_after_normalization() {
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = serve(upstream.local_addr().unwrap().port()).await;
    let app = axum::Router::new().fallback(|uri: axum::http::Uri| async move { uri.to_string() });
    tokio::spawn(async move { axum::serve(upstream, app).await.unwrap() });

    // Send the original request target without client-side path normalization.
    let addr = origin.strip_prefix("http://").unwrap();
    for path in [
        "//review/submissions/missing",
        r"/\auth/login",
        "/./api",
        "/web/../v1/me",
        "/web/%2e%2E/review/",
        "/%61uth/callback",
        "/v%31",
        "/api%2Fmissing",
        "/review%5cmissing",
        "/%252Freview/missing",
    ] {
        let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
        let request = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut status = String::new();
        tokio::io::BufReader::new(socket)
            .read_line(&mut status)
            .await
            .unwrap();
        assert!(status.starts_with("HTTP/1.1 404 "), "{path}: {status}");
    }
    for path in [
        "/reviewer/",
        "/apiary",
        "/_next/static/a%20b.js?next=/../auth//login",
    ] {
        let reply = common::http("GET", format!("{origin}{path}"), None, vec![], None).await;
        assert_eq!(reply.status, 200, "{path}");
        assert_eq!(reply.body, path);
    }
}

#[tokio::test]
async fn connection_options_override_the_request_header_allowlist() {
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = upstream.local_addr().unwrap();
    let origin = serve(addr.port()).await;
    let app = axum::Router::new().fallback(move |headers: axum::http::HeaderMap| async move {
        for name in [
            "connection",
            "keep-alive",
            "user-agent",
            "rsc",
            "next-url",
            "cookie",
            "authorization",
            "forwarded",
            "x-forwarded-host",
            "x-csrf-token",
            "x-traction-dashboard-render",
        ] {
            assert!(!headers.contains_key(name), "{name}");
        }
        assert_eq!(headers["host"], addr.to_string());
        assert_eq!(headers["accept-language"], "en");
        assert_eq!(headers["if-none-match"], "\"asset\"");
        "ok"
    });
    tokio::spawn(async move { axum::serve(upstream, app).await.unwrap() });
    let headers = vec![
        ("connection", "keep-alive, User-Agent".into()),
        ("connection", "RSC,\tNext-URL".into()),
        ("keep-alive", "timeout=5".into()),
        ("user-agent", "Windows".into()),
        ("host", "elsewhere.invalid".into()),
        ("forwarded", "host=elsewhere.invalid".into()),
        ("x-forwarded-host", "elsewhere.invalid".into()),
        ("cookie", "fixture=browser".into()),
        ("authorization", "Bearer fixture".into()),
        ("x-csrf-token", "fixture".into()),
        ("x-traction-dashboard-render", "fixture".into()),
        ("rsc", "1".into()),
        ("next-url", "/".into()),
        ("accept-language", "en".into()),
        ("if-none-match", "\"asset\"".into()),
    ];
    let reply = common::http("GET", format!("{origin}/"), None, headers, None).await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, "ok");
}

#[tokio::test]
async fn proxy_strips_all_connection_options_and_hop_by_hop_headers() {
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = serve(upstream.local_addr().unwrap().port()).await;
    let app = axum::Router::new().fallback(|| async {
        let headers = axum::response::AppendHeaders([
            ("connection", "keep-alive, X-First"),
            ("connection", "X-Second,\tX-Third"),
            ("x-first", "local"),
            ("x-second", "local"),
            ("x-third", "local"),
            ("keep-alive", "timeout=5"),
            ("proxy-connection", "keep-alive"),
            ("proxy-authenticate", "Basic"),
            ("proxy-authorization", "local"),
            ("te", "trailers"),
            ("trailer", "X-Final"),
            ("upgrade", "h2c"),
            ("set-cookie", "local=1"),
            ("cache-control", "public, max-age=3600"),
            ("etag", "\"next\""),
        ]);
        (headers, "ok")
    });
    tokio::spawn(async move { axum::serve(upstream, app).await.unwrap() });
    tokio::task::spawn_blocking(move || {
        let mut reply = ureq::get(format!("{origin}/connections")).call().unwrap();
        for name in [
            "connection",
            "x-first",
            "x-second",
            "x-third",
            "keep-alive",
            "proxy-connection",
            "proxy-authenticate",
            "proxy-authorization",
            "te",
            "trailer",
            "upgrade",
            "set-cookie",
            "etag",
        ] {
            assert!(!reply.headers().contains_key(name), "{name}");
        }
        assert_eq!(reply.headers()["cache-control"], "no-store");
        assert_eq!(reply.body_mut().read_to_string().unwrap(), "ok");
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn next_outage_leaves_axum_routes_and_reviewer_authorization_intact() {
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = upstream.local_addr().unwrap().port();
    // Keep the port reserved throughout the test, closing every connection
    // without a response to simulate an unavailable Next.js process.
    tokio::spawn(async move {
        loop {
            drop(upstream.accept().await.unwrap());
        }
    });
    let origin = serve(port).await;
    for (path, expected) in [
        ("/", 502),
        ("/auth/missing", 404),
        ("/api", 404),
        ("/api/missing", 404),
        ("/v1/missing", 404),
        ("/review/missing", 404),
        ("/review", 302),
        ("/review/", 200),
        ("/review/submissions/missing", 401),
        ("/v1/review/me", 401),
        ("/v1/me", 401),
    ] {
        let reply = common::http("GET", format!("{origin}{path}"), None, vec![], None).await;
        assert_eq!(reply.status, expected, "{path}");
    }
}

#[tokio::test]
#[ignore = "requires the packaged standalone app and Chromium (npm test -w apps/web)"]
async fn standalone_landing_through_axum() {
    let database = common::database_url();
    let (mut child, port) = tokio::task::spawn_blocking(|| {
        let mut child = Command::new("node")
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/web"))
            .arg("scripts/landing.test.mjs")
            .arg(concat!("v", env!("CARGO_PKG_VERSION")))
            .env_remove("TRACTION_TEST_DATABASE_URL")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut port = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut port)
            .unwrap();
        (child, port.trim().parse().expect("standalone server port"))
    })
    .await
    .unwrap();
    // Keep the public page tests runnable without Postgres (ADR 0006).
    let stack = if let Some(url) = database {
        let mut config = Config::default();
        config.server.web_port = std::num::NonZeroU16::new(port);
        config.auth.dev_display_name = "Landing reviewer".into();
        config.roles.reviewers.push(config.auth.dev_sub.clone());
        Some(stack_with_config(&url, config).await)
    } else {
        None
    };
    let (origin, bundle_id) = match &stack {
        Some(stack) => {
            // Submit the scripted Project through the daemon so the browser can
            // check its signed timeline and Zero-Change Stretch on the same origin.
            let server = &stack.server;
            let start = (now_ms() - (MINUTES + 10) * MIN) / WINDOW * WINDOW;
            let synced =
                sync_project(server, PROJECT_B, start, Duration::ZERO, seed_project_b).await;
            (
                server.base.clone(),
                Some(submit_synced(server, &synced).await),
            )
        }
        None => (serve(port).await, None),
    };
    let fixture = serde_json::json!({"origin": origin, "bundleId": bundle_id});
    writeln!(child.stdin.take().unwrap(), "{fixture}").unwrap();
    let status = tokio::task::spawn_blocking(move || child.wait().unwrap())
        .await
        .unwrap();
    assert!(status.success());
}

#[test]
fn production_server_rejects_the_loopback_test_issuer() {
    let scratch = tempfile::tempdir().unwrap();
    let config = scratch.path().join("traction-server.toml");
    std::fs::write(
        &config,
        r#"
[server]
public_url = "https://traction.example.org"

[auth]
provider = "hackclub"
issuer = "http://127.0.0.1:55555"
"#,
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_traction-server"))
        .arg("--config")
        .arg(config)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("[auth] issuer must use HTTPS on a non-local host"),
        "{stderr}"
    );
}
