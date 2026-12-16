//! Browser renders and reconnects through the packaged web app and real ingest.
use std::io::{BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;

use serde_json::json;
use traction_core::sync::SyncMode;
use traction_server::config::{Config, ServerConfig};

use super::connections::{NOW, Owner, WINDOW, body, track};
use super::{read_line, visibility::seed_link};
use crate::common::{self, PROJECT, idp};

const HIDDEN: &str = "dir:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires packaged Next.js, PostgreSQL 17, and Chromium"]
async fn packaged_next_dashboard_renders_and_resyncs_through_axum() {
    let database = common::database_url().expect("set TRACTION_TEST_DATABASE_URL");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut browser = Command::new("node")
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/web"))
        .arg("scripts/dashboard.test.mjs")
        .arg(listener.local_addr().unwrap().port().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the Next.js browser harness");
    let mut input = browser.stdin.take().unwrap();
    let mut output = BufReader::new(browser.stdout.take().unwrap());
    let web_port = read_line(&mut output)
        .parse()
        .expect("standalone Next.js port");
    let clock: traction_server::app::Clock = Arc::new(|| NOW * 1000);
    let issuer = idp::serve(Arc::clone(&clock), None).await.unwrap();
    let oidc_secret = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(oidc_secret.path(), idp::CLIENT_SECRET).unwrap();
    let blobs = tempfile::tempdir().unwrap();
    let config = Config {
        server: ServerConfig {
            web_port: Some(web_port),
            ..ServerConfig::default()
        },
        auth: idp::auth_config(&issuer, oidc_secret.path()),
        blob: traction_server::config::Blob {
            local_dir: blobs.path().to_string_lossy().into_owned(),
            ..Default::default()
        },
        ..Config::default()
    };
    let server = common::start_on(listener, &database, config, Some(clock), None).await;
    let owner = Owner::login(&server).await;
    writeln!(
        input,
        "{}",
        json!({"origin": server.base, "owner": owner.id})
    )
    .unwrap();

    assert_eq!(read_line(&mut output), "first-device");
    let (first, _) = track(&server, 1, PROJECT, "Open playground").await;
    seed_link(
        &server,
        &owner,
        PROJECT,
        (90, "fixture/Dashboard-public", false, NOW as i64),
    )
    .await;
    writeln!(input, "{}", json!({"token": first})).unwrap();

    assert_eq!(read_line(&mut output), "second-owner");
    issuer.set_subject("hc-user-2");
    writeln!(input, "null").unwrap();

    assert_eq!(read_line(&mut output), "overlap");
    issuer.set_subject("hc-user-1");
    let (hidden, _) = track(&server, 2, HIDDEN, "Hidden local draft").await;
    writeln!(input, "null").unwrap();

    assert_eq!(read_line(&mut output), "missed");
    let mut request = common::heartbeat(&common::device_key(1), 1, 'b', WINDOW + 120_000, NOW);
    request.sync_mode = SyncMode::OfflineBuffered;
    request.projects.clear();
    assert_eq!(
        common::send_heartbeat(&server, &first, &request)
            .await
            .status,
        200
    );
    let merged = common::http(
        "GET",
        format!("{}/v1/users/{}/projects", server.base, owner.id),
        Some(first.clone()),
        vec![],
        None,
    )
    .await;
    assert_eq!(merged.status, 200);
    let by_project = body(&merged)["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|project| {
            json!({
                "project_id": project["project_id"],
                "project_name": project["project_name"],
                "human_active_sec": project["human_active_sec"],
                "struggle_credit_sec": project["struggle_credit_sec"],
                "agent_compute_sec": project["agent_compute_sec"],
            })
        })
        .collect::<Vec<_>>();
    writeln!(
        input,
        "{}",
        json!({"projects": by_project, "hiddenToken": hidden})
    )
    .unwrap();
    drop(input);
    assert!(
        browser.wait().unwrap().success(),
        "Chromium browser suite failed"
    );
}
