//! Browser renders and reconnects through the packaged web app and real ingest.
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;

use serde_json::json;
use traction_core::sync::{SyncMode, TimelineMark};
use traction_core::{
    AttributionSource, EndReason, EventType, HarnessId, MINUTE_MS, MetricsOnly, MutationKind,
    NetworkClass, PresenceMinute, RollupInput, SCHEMA_VERSION, StruggleAxes, TRACTION_RULES_1,
    TelemetryTier, TractionEvent, WorkBucket, rollup, uuid_v7,
};
use traction_server::config::{Config, ServerConfig};

use super::connections::{NOW, Owner, WINDOW, body, track};
use super::{read_line, visibility::seed_link};
use crate::common::{self, PROJECT, idp};

const HIDDEN: &str = "dir:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CRAFT_WINDOW: u64 = WINDOW + 120_000;
const DAY_MS: u64 = 24 * 60 * MINUTE_MS;
const DAY: u64 = WINDOW / DAY_MS * DAY_MS;

fn active_minutes(start: u64, count: u64, seconds: u32, axes: StruggleAxes) -> Vec<WorkBucket> {
    (0..count)
        .map(|minute| {
            let mut bucket = common::bucket(start + minute * MINUTE_MS, seconds);
            bucket.struggle_axes = axes;
            bucket
        })
        .collect()
}

async fn sync_history(
    server: &common::TestServer,
    seed: u8,
    token: &str,
    seq: u64,
    project: (&str, &str),
    mut buckets: Vec<WorkBucket>,
) {
    let key = common::device_key(seed);
    let mut request = common::heartbeat(&key, seq, 'a', WINDOW, NOW);
    request.sync_mode = SyncMode::OfflineBuffered;
    request.projects[0].project_id = project.0.into();
    request.projects[0].project_name = project.1.into();
    for bucket in &mut buckets {
        bucket.project_id = project.0.into();
    }
    request.work_buckets = buckets;
    request.activity_rollups.clear();
    let reply = common::send_heartbeat(server, token, &request).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(body(&reply)["rejected"], json!([]));
}

async fn progress_fixture(
    server: &common::TestServer,
    input: &mut impl Write,
    output: &mut impl BufRead,
) {
    let owner = Owner::login(server).await;
    let (first, _) = common::pair(server, &common::device_key(3), None).await;
    let (second, _) = common::pair(server, &common::device_key(4), None).await;
    let open = (PROJECT, "Progress local folder");
    let hidden = (HIDDEN, "Private progress folder");
    let calm = StruggleAxes {
        comfort_delta: 1_000,
        ..Default::default()
    };
    let friction = StruggleAxes {
        friction: TRACTION_RULES_1.friction_revert_milli,
        ..calm
    };
    let specific = StruggleAxes {
        specificity: 300,
        ..calm
    };
    let earlier = |days: u64| DAY - days * DAY_MS;

    // Thirty consecutive minutes cross midnight, split 15/15 between days.
    // The oldest day is outside the final baseline, and the first snapshot
    // has too few baseline minutes even though it sees three different days.
    let mut history = Vec::new();
    for (ago, minutes, axes) in [
        (37, 1, friction),
        (36, 10, friction),
        (12, 10, calm),
        (7, 10, calm),
    ] {
        history.extend(active_minutes(earlier(ago), minutes, 60, axes));
    }
    history.extend(active_minutes(earlier(3) - 15 * MINUTE_MS, 30, 60, calm));
    sync_history(server, 3, &first, 0, open, history).await;
    seed_link(
        server,
        &owner,
        PROJECT,
        (92, "fixture/Progress", false, NOW as i64),
    )
    .await;
    writeln!(input, "{}", json!({"hidden": HIDDEN})).unwrap();

    assert_eq!(read_line(output), "progress-gap");
    let gap = earlier(3) + 15 * MINUTE_MS;
    let mut history = active_minutes(gap, 1, 0, friction);
    history.extend(active_minutes(gap + MINUTE_MS, 15, 60, calm));
    // Later agent-only work cannot move the reference day.
    history.extend(active_minutes(earlier(2), 1, 0, friction));
    sync_history(server, 3, &first, 1, open, history).await;
    writeln!(input, "null").unwrap();

    assert_eq!(read_line(output), "progress-overlap");
    // Simultaneous full rows count once. Two more simultaneous partial
    // buckets at the gap cannot establish 60 distinct seconds.
    let mut overlaps = active_minutes(earlier(3), 15, 60, calm);
    overlaps.extend(active_minutes(gap, 1, 30, calm));
    sync_history(server, 4, &second, 0, open, overlaps).await;
    let mut partial = active_minutes(gap, 1, 30, calm);
    partial[0].ruleset_id = "traction-rules/2".into();
    partial[0].file_mutations = Some(0);
    partial[0].agent_cloud_sec = Some(0);
    sync_history(server, 3, &first, 2, open, partial).await;
    sync_history(
        server,
        4,
        &second,
        1,
        hidden,
        active_minutes(earlier(1), 30, 60, friction),
    )
    .await;
    writeln!(input, "null").unwrap();

    assert_eq!(read_line(output), "progress-return");
    sync_history(
        server,
        3,
        &first,
        3,
        open,
        active_minutes(DAY, 30, 60, specific),
    )
    .await;
    writeln!(input, "null").unwrap();

    assert_eq!(read_line(output), "progress-publish");
    seed_link(
        server,
        &owner,
        HIDDEN,
        (93, "fixture/Extra-progress", false, NOW as i64),
    )
    .await;
    writeln!(input, "null").unwrap();
}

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

#[tokio::test]
#[ignore = "requires disposable PostgreSQL 17 and the local OIDC issuer"]
async fn finalized_device_buckets_match_the_viewer_and_dashboard() {
    use common::review_fixtures::{MIN, MINUTES, PROJECT_A, WINDOW, seed_project_a, sync_project};

    let database = common::database_url().expect("set TRACTION_TEST_DATABASE_URL");
    let now = common::review_fixtures::now_ms();
    let clock: traction_server::app::Clock = Arc::new(|| common::review_fixtures::now_ms() * 1000);
    let issuer = idp::serve(Arc::clone(&clock), None).await.unwrap();
    let secret = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(secret.path(), idp::CLIENT_SECRET).unwrap();
    let mut config = Config {
        auth: idp::auth_config(&issuer, secret.path()),
        ..Config::default()
    };
    config.anchor_policy.max_anchor_lag_ms = 48 * 60 * MIN;
    let server = common::start(&database, config, Some(clock)).await;
    let owner = Owner::login(&server).await;
    let from = (now - (MINUTES + 20) * MIN) / WINDOW * WINDOW;
    let to = from + MINUTES * MIN;
    let synced = sync_project(
        &server,
        PROJECT_A,
        from,
        std::time::Duration::from_secs(24 * 3600),
        seed_project_a,
    )
    .await;
    let seconds: [i64; 4] = {
        let db = rusqlite::Connection::open_with_flags(
            synced.data.path().join(traction_daemon::DB_FILE),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let cursor: i64 = db
            .query_row(
                "SELECT max(finalized_through_ms) FROM rollup_cursor",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let from = i64::try_from(from).unwrap();
        let to = i64::try_from(to).unwrap();
        assert!(cursor >= to, "the comparison interval must have settled");
        db.query_row(
            "SELECT sum(human_active_sec), sum(agent_compute_sec), sum(idle_autonomous_sec),
                    sum(struggle_credit_sec)
             FROM work_bucket JOIN rollup_cursor USING (ruleset_id)
             WHERE project_id = ?1 AND minute_start_ms >= ?2 AND minute_start_ms < ?3
               AND minute_start_ms < finalized_through_ms",
            (PROJECT_A, from, to),
            |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?]),
        )
        .unwrap()
    };
    assert!(seconds[0] > 0 && seconds[1] > 0 && seconds[3] > 0);
    assert!(seconds[2] <= seconds[1]);

    let token =
        std::fs::read_to_string(synced.data.path().join(traction_daemon::SERVER_TOKEN_FILE))
            .unwrap();
    let viewer = common::http(
        "GET",
        format!(
            "{}/v1/users/{}/projects/{PROJECT_A}/timeline?from_ms={from}&to_ms={to}",
            server.base, owner.id
        ),
        Some(token.trim().to_owned()),
        vec![],
        None,
    )
    .await;
    assert_eq!(viewer.status, 200);
    let timeline = body(&viewer);
    let buckets: Vec<_> = timeline["minutes"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|minute| minute["work_buckets"].as_array().unwrap())
        .collect();
    let fields = [
        "human_active_sec",
        "agent_compute_sec",
        "idle_autonomous_sec",
        "struggle_credit_sec",
    ];
    assert_eq!(
        fields.map(|field| buckets
            .iter()
            .map(|bucket| bucket[field].as_i64().unwrap())
            .sum::<i64>()),
        seconds
    );

    let dashboard = common::http(
        "GET",
        format!("{}/api/owner/dashboard", server.base),
        None,
        vec![("cookie", owner.cookie.clone())],
        None,
    )
    .await;
    assert_eq!(dashboard.status, 200);
    let dashboard = body(&dashboard);
    assert_eq!(dashboard["projects"].as_array().unwrap().len(), 1);
    for index in [0, 1, 3] {
        assert_eq!(dashboard["totals"][fields[index]], seconds[index]);
        assert_eq!(dashboard["projects"][0][fields[index]], seconds[index]);
    }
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
        json!({"origin": server.base, "owner": owner.id, "day": DAY})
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
    assert_eq!(read_line(&mut output), "progress-history");
    issuer.set_subject("hc-user-2");
    progress_fixture(&server, &mut input, &mut output).await;
    drop(input);
    assert!(
        browser.wait().unwrap().success(),
        "Chromium browser suite failed"
    );
}
