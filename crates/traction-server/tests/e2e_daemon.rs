//! Seam: the whole anchor tracer. A real daemon (real SQLite writer,
//! finalizer sealing and Ed25519 chain) pairs with a real `traction-server`
//! over a real Postgres 17, syncs its sealed windows, and the SSE total goes
//! up. Linux CI; set `TRACTION_TEST_DATABASE_URL` to run locally.

mod common;

use std::path::Path;
use std::time::Duration;

use common::*;
use rusqlite::Connection;
use traction_core::{CategorySec, TRACTION_RULES_1, TRACTION_RULES_2};
use traction_daemon::{DaemonConfig, LoginOptions, SERVER_TOKEN_FILE, finalize_settled};
use traction_server::config::Config;

const WINDOW: u64 = 120_000;
const MIN: u64 = 60_000;

fn dir_project(letter: char) -> String {
    format!("dir:{}", letter.to_string().repeat(64))
}

/// Seeds `windows` sealed-able windows of Presence Minutes and manual file
/// mutations for one Project (the daemon's own pipeline turns them into
/// Work Buckets), and registers the Project's metadata.
fn seed(dir: &Path, t0: u64, windows: u64, project: &str) {
    let db = Connection::open(dir.join(traction_daemon::DB_FILE)).unwrap();
    db.execute(
        "INSERT INTO project (project_id, kind, root_path, home_relative_path, name, first_seen_ms)
         VALUES (?1, 'dir', '/home/u/demo', '~/demo', 'demo', 1)
         ON CONFLICT(project_id) DO NOTHING",
        [project],
    )
    .unwrap();
    seed_windows(&db, t0, 0..windows, project);
}

fn seed_windows(db: &Connection, t0: u64, windows: std::ops::Range<u64>, project: &str) {
    let category = serde_json::to_string(&CategorySec {
        ide: 30,
        terminal: 30,
        ..CategorySec::default()
    })
    .unwrap();
    for window in windows {
        let start = t0 + window * WINDOW;
        for minute in 0..2 {
            db.execute(
                "INSERT INTO presence_minute
                     (minute_start_ms, key_events, pointer_events, injected_events,
                      active_subslots, cadence_entropy_milli, category_sec,
                      category_switches, idle_sec, telemetry_tier)
                 VALUES (?1, 30, 30, 0, 4, 2500, ?2, 2, 0, 'full')",
                rusqlite::params![(start + minute * MIN) as i64, category],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO traction_event
                 (event_id, schema_version, timestamp_ms, harness_id, session_id,
                  parent_orchestrator_id, event_type, end_reason, cwd, project_id, model_id,
                  network_class, attribution_source, prompt_char_len, repo_symbol_hits,
                  has_stacktrace, tool_name, exit_code, diff_lines_delta, mutation_kind)
             VALUES (?1, 1, ?2, NULL, NULL, NULL, 'FILE_MUTATION', NULL, '/home/u/demo', ?3, NULL,
                     'manual', 'file_watcher', NULL, NULL, NULL, NULL, NULL, 2, 'modified')",
            rusqlite::params![
                format!("019a7c2e-8b4d-7000-8000-{window:012x}"),
                (start + 10_000) as i64,
                project
            ],
        )
        .unwrap();
    }
}

fn local_count(dir: &Path, table: &str) -> i64 {
    let db = Connection::open(dir.join(traction_daemon::DB_FILE)).unwrap();
    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn only_sync(config: &mut DaemonConfig) {
    config.finalizer.enabled = false;
    config.presence.enabled = false;
    config.commits.enabled = false;
    config.claude_config_dir = None;
    config.http_port = 0;
    config.writer.commit_interval = Duration::from_millis(50);
    config.sync.interval = Duration::from_millis(100);
    config.sync.max_links_per_request = 2;
}

#[tokio::test]
async fn a_real_daemon_pairs_syncs_and_the_live_total_goes_up() {
    let Some(url) = database_url() else { return };
    let server = start(&url, Config::default(), None).await;
    let data = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let t0 = (now - 3 * 60 * 60 * 1000) / WINDOW * WINDOW;
    let project = dir_project('c');

    // A real daemon creates the database, then is stopped while its sealed
    // chain is prepared through the real finalizer.
    let mut config = DaemonConfig::new(data.path().to_path_buf());
    config.home_dir = Some(home.path().to_path_buf());
    only_sync(&mut config);
    #[cfg(unix)]
    {
        config.socket_path = data.path().join("daemon.sock");
    }
    config.sync.enabled = false;
    traction_daemon::start(config.clone())
        .unwrap()
        .shutdown()
        .unwrap();
    seed(data.path(), t0, 4, &project);
    let sealed = finalize_settled(
        data.path(),
        t0 + 4 * WINDOW + TRACTION_RULES_1.bucket_settle_ms + TRACTION_RULES_1.context_fwd_ms(),
    )
    .unwrap();
    assert!(sealed > 0);
    let links = local_count(data.path(), "chain_link");
    assert_eq!(links, 4);

    // `traction login`: the CLI pairs; the "user" approves on the web page.
    let (tx, rx) = std::sync::mpsc::channel();
    let options = LoginOptions {
        data_dir: data.path().to_path_buf(),
        server_url: server.base.clone(),
        open_browser: true,
        poll_interval: Duration::from_millis(50),
        timeout: Duration::from_secs(30),
    };
    let login = tokio::task::spawn_blocking(move || {
        traction_daemon::login(&options, &mut Vec::new(), &move |url| {
            tx.send(url.to_owned()).unwrap();
        })
    });
    let login_url = tokio::task::spawn_blocking(move || rx.recv().unwrap())
        .await
        .unwrap();
    approve(&server, &login_url).await;
    login.await.unwrap().expect("login completes");
    let token = std::fs::read_to_string(data.path().join(SERVER_TOKEN_FILE)).unwrap();

    // The live stream starts at zero.
    let addr = server.addr;
    let sse_token = token.clone();
    let (sse, first) = tokio::task::spawn_blocking(move || {
        let mut sse = Sse::connect(addr, &sse_token);
        let first = sse.next();
        (sse, first)
    })
    .await
    .unwrap();
    assert_eq!(first.0, "totals");
    assert!(first.1.contains(r#""human_active_sec":0"#), "{}", first.1);

    // The daemon starts; its sync client (server.url + server.token from
    // `login`) sends the sealed chain in ordered chunks.
    config.sync.enabled = true;
    let daemon = traction_daemon::start(config).unwrap();

    let local_buckets = local_count(data.path(), "work_bucket");
    let local_human: i64 = {
        let db = Connection::open(data.path().join(traction_daemon::DB_FILE)).unwrap();
        db.query_row("SELECT sum(human_active_sec) FROM work_bucket", [], |r| {
            r.get(0)
        })
        .unwrap()
    };
    assert!(local_human > 0, "the fixture produced Human Active Time");

    // The SSE total reaches the stored total.
    let total = tokio::task::spawn_blocking(move || {
        let mut sse = sse;
        loop {
            let (event, data) = sse.next();
            assert_eq!(event, "totals");
            let value: serde_json::Value = serde_json::from_str(&data).unwrap();
            if value["human_active_sec"].as_i64() == Some(local_human) {
                return value;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(total["human_active_sec"].as_i64(), Some(local_human));

    // The rows, the Project metadata and one Anchor per chunk are stored.
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM work_buckets")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(stored, local_buckets);
    let rollups: i64 = sqlx::query_scalar("SELECT count(*) FROM activity_rollups")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(rollups, local_count(data.path(), "activity_rollup"));
    let anchors: Vec<i64> = sqlx::query_scalar("SELECT seq FROM anchors ORDER BY seq")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert_eq!(anchors, [1, 3], "chunks of 2 links anchor their last tip");
    let (name, path): (String, String) =
        sqlx::query_as("SELECT project_name, root_path FROM projects")
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!((name.as_str(), path.as_str()), ("demo", "/home/u/demo"));
    // 3 hours old windows: sent as an offline backlog.
    let modes: Vec<String> = sqlx::query_scalar("SELECT DISTINCT sync_mode FROM anchors")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert_eq!(modes, ["offline_buffered"]);
    daemon.shutdown().unwrap();
}

/// One real Frame per window (Visual Proof Mode, Step 3c): a recorded real
/// screen encoded, salted and encrypted by the daemon's post-grab path and
/// recorded by the writer's own insert, before the windows are sealed.
fn seed_frames(dir: &Path, t0: u64, windows: u64) {
    traction_daemon::enable_visual_proof(dir).unwrap();
    let key = traction_daemon::VaultKey::load(dir).unwrap().unwrap();
    let fixture: &[u8] = include_bytes!("data/frames/normal_1280x800.webp");
    let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(fixture)).unwrap();
    let (width, height) = decoder.dimensions();
    let channels = if decoder.has_alpha() { 4 } else { 3 };
    let mut rgb = vec![0u8; decoder.output_buffer_size().unwrap()];
    decoder.read_image(&mut rgb).unwrap();
    for w in 0..windows {
        let at = t0 + w * WINDOW + 30_000;
        let image = traction_daemon::Bgra {
            width,
            height,
            pixels: rgb
                .chunks_exact(channels)
                .flat_map(|p| [p[2], p[1].wrapping_add(w as u8 * 40), p[0], 0xFF])
                .collect(),
        };
        let report = traction_daemon::store_frame(
            dir,
            &key,
            &image,
            None,
            at,
            traction_daemon::DEFAULT_WEBP_QUALITY,
        );
        let traction_daemon::ChildReport::Written {
            frame_id,
            frame_hash,
            width,
            height,
            ..
        } = report
        else {
            panic!("{report:?}");
        };
        assert!(
            traction_daemon::record_frame(
                dir,
                traction_daemon::FrameRecordWrite {
                    record: traction_core::FrameRecord {
                        frame_id: frame_id.clone(),
                        frame_hash,
                        captured_at_ms: at,
                        trigger: traction_core::FrameTrigger::ToolFail,
                        scheduled_at_ms: None,
                        nonce_id: None,
                    },
                    width,
                    height,
                    vault_file: traction_daemon::frame_path(dir, &frame_id),
                },
            )
            .unwrap()
        );
    }
}

/// Submit through both owner entry points, then sync the sealed backlog and
/// submit a fresh archive. The daemon's persisted Redaction follows the export.
#[tokio::test]
async fn submission_recovers_after_the_daemon_syncs_and_keeps_prior_redactions() {
    let Some(url) = database_url() else { return };
    let blobs = tempfile::tempdir().unwrap();
    let mut server_config = Config::default();
    server_config.anchor_policy.max_unanchored_tail_windows = 0;
    server_config.blob.local_dir = blobs.path().to_string_lossy().into_owned();
    // `complete` re-checks the Linked Repo's visibility live (ADR 0002).
    let github = common::github::start().await;
    let app_key = tempfile::tempdir().unwrap();
    let key_path = app_key.path().join("app.pem");
    std::fs::write(&key_path, common::github::APP_KEY_PEM).unwrap();
    server_config.github.api_base_url = github.base.clone();
    server_config.github.app_id = common::github::APP_ID.into();
    server_config.github.private_key_file = Some(key_path.to_string_lossy().into_owned());
    let server = start(&url, server_config, None).await;
    let data = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let t0 = (now - 3 * 60 * 60 * 1000) / WINDOW * WINDOW;
    let mut config = DaemonConfig::new(data.path().to_path_buf());
    config.home_dir = Some(home.path().canonicalize().unwrap());
    only_sync(&mut config);
    #[cfg(unix)]
    {
        config.socket_path = data.path().join("daemon.sock");
    }
    config.sync.enabled = false;
    let daemon = traction_daemon::start(config.clone()).unwrap();
    // An optional live run uses OpenCode with a real loopback model backend.
    // The runner receives an isolated home, the daemon port and data dir.
    let local_model = std::env::var_os("TRACTION_TEST_LOCAL_MODEL_RUNNER");
    if let Some(runner) = &local_model {
        let status = std::process::Command::new(runner)
            .arg(config.home_dir.as_ref().unwrap())
            .arg(daemon.local_addr().port().to_string())
            .arg(data.path())
            .status()
            .unwrap();
        assert!(status.success(), "the offline OpenCode session finished");
    }
    daemon.shutdown().unwrap();
    let project = if local_model.is_some() {
        Connection::open(data.path().join(traction_daemon::DB_FILE))
            .unwrap()
            .query_row(
                "SELECT project_id FROM traction_event WHERE harness_id = 'opencode'
                 AND network_class = 'local_model' AND event_type = 'PROMPT_SUBMIT' LIMIT 1",
                [],
                |row| row.get::<_, String>(0),
            )
            .expect("the daemon captured a real offline local-model turn")
    } else {
        dir_project('d')
    };
    seed(data.path(), t0, 4, &project);
    seed_frames(data.path(), t0, 4);
    finalize_settled(
        data.path(),
        t0 + 4 * WINDOW + TRACTION_RULES_1.bucket_settle_ms + TRACTION_RULES_1.context_fwd_ms(),
    )
    .unwrap();

    let (tx, rx) = std::sync::mpsc::channel();
    let options = LoginOptions {
        data_dir: data.path().to_path_buf(),
        server_url: server.base.clone(),
        open_browser: true,
        poll_interval: Duration::from_millis(50),
        timeout: Duration::from_secs(30),
    };
    let login = tokio::task::spawn_blocking(move || {
        traction_daemon::login(&options, &mut Vec::new(), &move |url| {
            tx.send(url.to_owned()).unwrap();
        })
    });
    let login_url = tokio::task::spawn_blocking(move || rx.recv().unwrap())
        .await
        .unwrap();
    approve(&server, &login_url).await;
    login.await.unwrap().expect("login completes");

    config.sync.enabled = true;
    let daemon = traction_daemon::start(config.clone()).unwrap();
    wait_for_anchor(&server, 3).await;
    daemon.shutdown().unwrap();

    // Submission Eligibility (ADR 0002): the Project is linked to a public
    // repo (the link call itself is tested in `postgres_ecosystem.rs`).
    sqlx::query(
        "INSERT INTO linked_repos (user_id, project_id, github_repo_id, full_name,
                                   installation_id, linked_at_ms, repo_private, checked_at_ms)
         SELECT user_id, $1, 1296269, 'octocat/Hello-World', 4242, $2, FALSE, $2 FROM devices",
    )
    .bind(&project)
    .bind(i64::try_from(now).unwrap())
    .execute(&server.pool)
    .await
    .unwrap();

    let db = Connection::open(data.path().join(traction_daemon::DB_FILE)).unwrap();
    let redacted: String = db
        .query_row(
            "SELECT frame_id FROM frame ORDER BY captured_at_ms LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let finalize_at = if local_model.is_some() {
        let last: i64 = db
            .query_row(
                "SELECT max(timestamp_ms) FROM traction_event WHERE project_id = ?1",
                [&project],
                |row| row.get(0),
            )
            .unwrap();
        (u64::try_from(last).unwrap() / WINDOW + 1) * WINDOW
    } else {
        seed_windows(&db, t0, 4..5, &project);
        t0 + 5 * WINDOW
    };
    drop(db);
    finalize_settled(
        data.path(),
        finalize_at
            + TRACTION_RULES_2.bucket_settle_ms
            + TRACTION_RULES_2.context_fwd_ms()
            + WINDOW,
    )
    .unwrap();
    if local_model.is_some() {
        let db = Connection::open(data.path().join(traction_daemon::DB_FILE)).unwrap();
        let compute: i64 = db
            .query_row(
                "SELECT coalesce(sum(agent_compute_sec), 0) FROM work_bucket
             WHERE project_id = ?1 AND minute_start_ms >= ?2",
                rusqlite::params![&project, i64::try_from(t0 + 4 * WINDOW).unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        assert!(compute > 0, "the actual local-model turn contributed work");
    }
    let last_link = local_count(data.path(), "chain_link") - 1;
    assert!(last_link > 3, "the daemon sealed a post-Anchor window");

    config.sync.enabled = false;
    let daemon = traction_daemon::start(config.clone()).unwrap();
    let review = OwnerReview::open(&daemon, data.path(), &project).await;
    let redact = review
        .call(
            "POST",
            "redact",
            Some(serde_json::json!({
                "frame_ids": [&redacted], "confirm": true
            })),
        )
        .await;
    assert_eq!(redact.status, 200, "{}", redact.body);
    let first = review.export().await;
    let refused = review.submit(&first).await;
    assert_eq!(refused.status, 409, "{}", refused.body);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&refused.body).unwrap()["error"],
        "unanchored_tail_too_large"
    );

    let dir = data.path().to_path_buf();
    let cli_project = project.clone();
    let refusal = tokio::task::spawn_blocking(move || {
        traction_daemon::run_submit(
            [
                "--project".into(),
                cli_project.into(),
                "--data-dir".into(),
                dir.into_os_string(),
            ]
            .into_iter(),
        )
    })
    .await
    .unwrap()
    .unwrap_err();
    for advice in [
        "until it syncs",
        "submit --review",
        "export a fresh bundle",
        "Redactions are saved",
    ] {
        assert!(refusal.contains(advice), "{refusal}");
    }
    daemon.shutdown().unwrap();

    config.sync.enabled = true;
    let daemon = traction_daemon::start(config).unwrap();
    wait_for_anchor(&server, last_link).await;
    let review = OwnerReview::open(&daemon, data.path(), &project).await;
    let strip = review.call("GET", "frames", None).await;
    assert_eq!(strip.status, 200, "{}", strip.body);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&strip.body).unwrap()["redacted_user"],
        1
    );
    let fresh = review.export().await;
    assert_ne!(first, fresh);
    let submitted = review.submit(&fresh).await;
    assert_eq!(submitted.status, 200, "{}", submitted.body);
    let done: serde_json::Value = serde_json::from_str(&submitted.body).unwrap();
    let id = done["bundle_id"].as_str().unwrap();
    daemon.shutdown().unwrap();
    let (colour, reasons, engine, failure): (String, Vec<String>, String, Option<String>) =
        sqlx::query_as(
            "SELECT colour, reasons, engine_id, failure FROM triage_decisions WHERE bundle_id = $1",
        )
        .bind(id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(failure, None, "{reasons:?}");
    assert_eq!(engine, "heuristic");
    assert_eq!(colour, "yellow", "{reasons:?}");
    assert!(
        reasons.contains(&"offline_buffered".to_owned()),
        "{reasons:?}"
    );
    assert!(!reasons.contains(&"impossible_offline_cloud_session".to_owned()));
    let stored = blobs
        .path()
        .join("bundles")
        .join(format!("{id}.traction-bundle"));
    let archive = std::fs::read(&stored).expect("the archive is in the blob store");
    let contents =
        traction_core::archive::read_archive(&archive, &traction_core::ArchiveLimits::default())
            .expect("a well-formed archive");
    assert_eq!(
        contents.frames.len(),
        3,
        "the Redacted Frame shipped no files"
    );
    assert!(!contents.frames.contains_key(&redacted));
    let input: serde_json::Value =
        sqlx::query_scalar("SELECT input FROM triage_decisions WHERE bundle_id = $1")
            .bind(id)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(input["verification"]["frame_count"], 4);
    assert_eq!(input["verification"]["redacted_owner_pct"], 25.0);
    assert_eq!(input["flags"]["unanchored_tail_links"], 0);
    assert_eq!(
        input["frame_timing"]["local_jitter_frames"], 0,
        "tool_fail Frames"
    );
}

async fn wait_for_anchor(server: &TestServer, expected: i64) {
    for _ in 0..200 {
        let newest: Option<i64> = sqlx::query_scalar("SELECT max(seq) FROM anchors")
            .fetch_one(&server.pool)
            .await
            .unwrap();
        if newest.is_some_and(|seq| seq >= expected) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the daemon did not sync through sequence {expected}");
}

struct OwnerReview {
    origin: String,
    cookie: String,
}

impl OwnerReview {
    async fn open(daemon: &traction_daemon::DaemonHandle, dir: &Path, project: &str) -> Self {
        let origin = format!("http://{}", daemon.local_addr());
        let token = std::fs::read_to_string(dir.join(traction_daemon::TOKEN_FILE)).unwrap();
        let reply = post_json(
            format!("{origin}/v1/review"),
            Some(token.trim().into()),
            serde_json::json!({ "project_id": project }).to_string(),
        )
        .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        let body: serde_json::Value = serde_json::from_str(&reply.body).unwrap();
        let code = body["code"].as_str().unwrap();
        let session = http(
            "GET",
            format!("{origin}/submit?k={code}"),
            None,
            vec![],
            None,
        )
        .await;
        assert_eq!(session.status, 303);
        let cookie = session
            .set_cookie
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .into();
        Self { origin, cookie }
    }

    async fn call(
        &self,
        method: &'static str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Reply {
        http(
            method,
            format!("{}/submit/api/{path}", self.origin),
            None,
            vec![
                ("Origin", self.origin.clone()),
                ("Cookie", self.cookie.clone()),
            ],
            body.map(|value| (value.to_string(), "application/json")),
        )
        .await
    }

    async fn export(&self) -> String {
        let reply = self.call("POST", "export", None).await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        let body: serde_json::Value = serde_json::from_str(&reply.body).unwrap();
        body["export_id"].as_str().unwrap().into()
    }

    async fn submit(&self, export_id: &str) -> Reply {
        self.call(
            "POST",
            "submit",
            Some(serde_json::json!({ "export_id": export_id })),
        )
        .await
    }
}
