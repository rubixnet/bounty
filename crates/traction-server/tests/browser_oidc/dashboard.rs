//! Browser renders and reconnects through the packaged web app and real ingest.
use std::io::{BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;

use serde_json::json;
use traction_core::sync::{SyncMode, TimelineMark};
use traction_core::{
    AttributionSource, EndReason, EventType, HarnessId, MetricsOnly, MutationKind, NetworkClass,
    PresenceMinute, RollupInput, SCHEMA_VERSION, TRACTION_RULES_1, TelemetryTier, TractionEvent,
    rollup, uuid_v7,
};
use traction_server::config::{Config, ServerConfig};

use super::connections::{NOW, Owner, WINDOW, body, track};
use super::{read_line, visibility::seed_link};
use crate::common::{self, PROJECT, idp};

const HIDDEN: &str = "dir:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CRAFT_WINDOW: u64 = WINDOW + 120_000;

fn debugging_fixture() -> traction_core::RollupOutput {
    let event = |offset, kind, metrics, manual: bool| TractionEvent {
        schema_version: SCHEMA_VERSION,
        event_id: uuid_v7(CRAFT_WINDOW + offset, [0; 10]),
        event_type: kind,
        timestamp_ms: CRAFT_WINDOW + offset,
        project_id: Some(HIDDEN.into()),
        harness_id: (!manual).then_some(HarnessId::ClaudeCode),
        session_id: (!manual).then(|| "debugging-fixture".into()),
        parent_orchestrator_id: None,
        end_reason: (kind == EventType::TurnEnd).then_some(EndReason::Completed),
        cwd: None,
        model_id: None,
        attribution_source: if kind == EventType::FileMutation {
            AttributionSource::FileWatcher
        } else {
            AttributionSource::HarnessHook
        },
        network_class: if manual {
            NetworkClass::Manual
        } else {
            NetworkClass::CloudApi
        },
        metrics_only: metrics,
    };
    let tool = |exit_code| MetricsOnly {
        tool_name: Some("Bash".into()),
        exit_code: Some(exit_code),
        ..Default::default()
    };
    let mutation = || MetricsOnly {
        mutation_kind: Some(MutationKind::Modified),
        ..Default::default()
    };
    let events = [
        event(
            5_000,
            EventType::PromptSubmit,
            MetricsOnly::default(),
            false,
        ),
        event(15_000, EventType::ToolFail, tool(1), false),
        event(35_000, EventType::FileMutation, mutation(), false),
        event(45_000, EventType::ToolPost, tool(0), false),
        event(50_000, EventType::TurnEnd, MetricsOnly::default(), false),
        event(75_000, EventType::FileMutation, mutation(), true),
    ];
    for event in &events {
        event.validate().unwrap();
    }
    let presence = [CRAFT_WINDOW, CRAFT_WINDOW + 60_000].map(|minute_start_ms| PresenceMinute {
        minute_start_ms,
        key_events: None,
        pointer_events: None,
        injected_events: None,
        active_subslots: None,
        cadence_entropy_milli: None,
        category_sec: None,
        category_switches: None,
        idle_sec: Some(0),
        telemetry_tier: TelemetryTier::Reduced,
    });
    rollup(
        &TRACTION_RULES_1,
        &RollupInput {
            events: &events,
            presence: &presence,
            commits: &[],
            baseline: &[],
            from_ms: CRAFT_WINDOW,
            to_ms: CRAFT_WINDOW + 120_000,
        },
    )
}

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
    // Failure and mutation counts alone cannot establish a loop on the shared Project.
    request.timeline_marks.push(TimelineMark {
        project_id: PROJECT.into(),
        minute_start_ms: CRAFT_WINDOW,
        mutations_manual: 2,
        mutations_harness: 1,
        turns_started: 1,
        tool_failures: 3,
        harnesses: vec![HarnessId::ClaudeCode],
    });
    let reply = common::send_heartbeat(&server, &first, &request).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(body(&reply)["rejected"], json!([]));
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

    assert_eq!(read_line(&mut output), "craft");
    let key = common::device_key(2);
    let mut request = common::heartbeat(&key, 1, 'b', CRAFT_WINDOW, NOW);
    let fixture = debugging_fixture();
    request.work_buckets = fixture.work_buckets;
    request.activity_rollups = fixture.activity_rollups;
    request.projects.clear();
    assert_eq!(
        request
            .work_buckets
            .iter()
            .map(|b| b.struggle_axes.friction)
            .collect::<Vec<_>>(),
        [1_000, TRACTION_RULES_1.friction_revert_milli]
    );
    assert!(
        request
            .work_buckets
            .iter()
            .all(|b| b.file_mutations.is_none())
    );
    let reply = common::send_heartbeat(&server, &hidden, &request).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(body(&reply)["rejected"], json!([]));
    writeln!(input, "{}", json!({"minute": CRAFT_WINDOW})).unwrap();

    assert_eq!(read_line(&mut output), "publish-craft-project");
    seed_link(
        &server,
        &owner,
        HIDDEN,
        (91, "fixture/Debugging-public", false, NOW as i64),
    )
    .await;
    writeln!(input, "null").unwrap();
    drop(input);
    assert!(
        browser.wait().unwrap().success(),
        "Chromium browser suite failed"
    );
}
