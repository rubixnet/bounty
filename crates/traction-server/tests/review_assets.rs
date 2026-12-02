//! Seam: the static reviewer UI under `/review/` (spec 5b-1). Needs no
//! database (the pool is lazy and never touched), so it runs on all 3 OSes.

mod common;

use std::sync::Arc;

use common::http;
use sqlx::postgres::PgPoolOptions;
use traction_server::app::router;
use traction_server::config::Config;

async fn serve() -> String {
    let pool = PgPoolOptions::new()
        .connect_lazy("postgres://nobody@127.0.0.1:1/none")
        .unwrap();
    let state = Arc::new(traction_server::build_state(pool, Config::default(), None).unwrap());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = router(state);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    base
}

#[tokio::test]
async fn the_assets_are_served_under_review() {
    let base = serve().await;
    for path in ["/review/", "/review/app.js", "/review/style.css"] {
        let reply = http("GET", format!("{base}{path}"), None, vec![], None).await;
        assert_eq!(reply.status, 200, "{path}");
        assert!(!reply.body.is_empty(), "{path}");
    }
    let page = http("GET", format!("{base}/review/"), None, vec![], None).await;
    assert!(page.body.contains("/review/app.js"));
    let redirect = http("GET", format!("{base}/review"), None, vec![], None).await;
    assert_eq!(redirect.status, 302);
    assert_eq!(redirect.location.as_deref(), Some("/review/"));
}

/// No build step, no npm, no external load, no `eval`-style execution.
#[test]
fn the_assets_load_nothing_external_and_run_no_eval() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/review");
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        seen += 1;
        let lower = text.to_ascii_lowercase();
        for banned in [
            "http://",
            "https://",
            "//cdn",
            "@import",
            "url(",
            "eval(",
            "new function",
            "settimeout(\"",
            "settimeout('",
            "setinterval(\"",
            "document.write",
            "innerhtml",
            "import(",
            "javascript:",
            "onclick=",
            "<script>",
        ] {
            assert!(
                !lower.contains(banned),
                "{} contains `{banned}`",
                path.display()
            );
        }
        // Script and link tags only ever point at this server's /review/.
        for tag in ["src=\"", "href=\""] {
            for piece in text.split(tag).skip(1) {
                let target = piece.split('"').next().unwrap();
                assert!(
                    target.starts_with("/review/") || target.starts_with("/auth/review"),
                    "{}: {target}",
                    path.display()
                );
            }
        }
    }
    assert_eq!(seen, 3, "index.html, app.js and style.css only");
    assert!(!dir.join("package.json").exists());
    assert!(!dir.join("node_modules").exists());
}
