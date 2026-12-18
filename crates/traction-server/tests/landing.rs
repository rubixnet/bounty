//! The browser uses only the Axum origin. Anonymous review requests must be
//! rejected before a database lookup.
mod common;

use std::{
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

use sqlx::postgres::PgPoolOptions;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::time::{Instant, timeout, timeout_at};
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
        let status = timeout(Duration::from_secs(15), async {
            let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
            let request =
                format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
            socket.write_all(request.as_bytes()).await.unwrap();
            let mut status = String::new();
            BufReader::new(socket).read_line(&mut status).await.unwrap();
            status
        })
        .await
        .unwrap_or_else(|_| panic!("GET {path} timed out waiting for the HTTP status line"));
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
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .into();
        let mut reply = agent.get(format!("{origin}/connections")).call().unwrap();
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
async fn reviewer_source_offer_is_served_by_axum() {
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = serve(upstream.local_addr().unwrap().port()).await;
    let source = env!("TRACTION_SOURCE_URL");
    tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        let redirect = agent.get(format!("{origin}/review")).call().unwrap();
        assert_eq!(redirect.status(), 302);
        assert_eq!(redirect.headers()["location"], "/review/");
        let link = format!("<{source}>; rel=\"source\"");
        assert_eq!(redirect.headers()["link"], link.as_str());
        let mut page = agent.get(format!("{origin}/review/")).call().unwrap();
        assert_eq!(page.status(), 200);
        assert_eq!(page.headers()["link"], link.as_str());
        assert!(page.body_mut().read_to_string().unwrap().contains(&format!(
            "<a id=\"corresponding-source\" href=\"{}\">Corresponding source</a>",
            traction_server::flamegraph::escape(source)
        )));
    })
    .await
    .unwrap();
}

// The fixture daemon synchronously joins its sync thread at shutdown. Keep
// Axum serving on a runtime worker while the test thread joins the daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the packaged standalone app and Chromium (npm test -w apps/web)"]
async fn standalone_landing_through_axum() {
    let database = common::database_url();
    let deadline = Instant::now() + Duration::from_secs(285);
    let mut child = tokio::process::Command::new("node")
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/web"))
        .arg("scripts/landing.test.mjs")
        .arg(concat!("v", env!("CARGO_PKG_VERSION")))
        .env_remove("TRACTION_TEST_DATABASE_URL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("start the landing Node harness");
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut port_line = String::new();
    timeout(Duration::from_secs(45), output.read_line(&mut port_line))
        .await
        .expect("timed out waiting for the standalone Next.js port")
        .expect("read the standalone Next.js port");
    let port = port_line.trim().parse().unwrap_or_else(|_| {
        panic!("landing Node harness did not announce a Next.js port: {port_line:?}")
    });

    // Keep the public page tests runnable without Postgres (ADR 0006).
    eprintln!("[landing] preparing the Axum fixture");
    let fixtures = tokio::select! {
        biased;
        status = child.wait() => panic!("landing Node harness exited during fixture setup: {status:?}"),
        fixtures = timeout(Duration::from_secs(130), async {
            match database {
                Some(url) => Some(common::review_fixtures::build(&url, std::num::NonZeroU16::new(port)).await),
                None => None,
            }
        }) => fixtures,
    };
    let Ok(fixtures) = fixtures else {
        // Let Node close Next on EOF before falling back to kill-on-drop.
        drop(input);
        let status = timeout(Duration::from_secs(15), child.wait()).await;
        panic!("timed out preparing the Axum fixture; landing Node shutdown: {status:?}");
    };
    let fixture = match &fixtures {
        Some(f) => serde_json::json!({
            "origin": f.stack.server.base,
            "bundleA": f.bundle_a,
            "bundleB": f.bundle_b,
        }),
        None => serde_json::json!({"origin": serve(port).await}),
    };
    eprintln!("[landing] sending the Axum fixture to Node");
    timeout(
        Duration::from_secs(5),
        input.write_all(format!("{fixture}\n").as_bytes()),
    )
    .await
    .expect("timed out sending the Axum fixture to Node")
    .expect("send the Axum fixture to Node");
    drop(input);
    let status = timeout_at(deadline, child.wait())
        .await
        .expect("landing Node harness did not exit before the 285-second deadline")
        .unwrap();
    assert!(
        status.success(),
        "landing Node harness exited with {status}"
    );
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
