//! The two seeded multi-hour Projects behind the first-load proxy test and
//! the timed walkthrough (Step 5b-5).
//!
//! Everything goes through the real pipeline: raw events, Presence Minutes
//! and Commit Observations are written into a real daemon's own SQLite
//! tables, the daemon's finalizer seals them into Work Buckets under
//! `traction-rules/2` and its Ed25519 chain, the daemon's sync client sends
//! the chain to a real `traction-server` over real Postgres (real Anchors),
//! and `traction submit` exports, uploads and completes. No row skips
//! verification. Hours of time cost no waiting: the finalizer takes its clock
//! as an argument, and the sync client's `offline_after` decides which
//! sealed windows are sent as an offline backlog.
//!
//! Project A is "real struggle": varied steering prompts, failing-then-
//! passing test loops, Manual Work edits, commits, varied input cadence.
//! Project B is a "scripted loop": a machine-regular prompt every 90 s, no
//! human input, a few early and late edits around very long Zero-Change
//! Stretches, no human commits, and a cloud-Harness segment synced as an
//! offline backlog. B is a seeded *shape*; the live OpenCode loop is
//! red-team attack 1.
#![allow(dead_code)]

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, params};
use traction_core::{CategorySec, TRACTION_RULES_2};
use traction_daemon::{DaemonConfig, LoginOptions, finalize_settled};
use traction_server::config::Config;

use super::*;

pub const MIN: u64 = 60_000;
pub const WINDOW: u64 = 2 * MIN;
/// Four hours of work per Project.
pub const HOURS: u64 = 4;
pub const MINUTES: u64 = HOURS * 60;
pub const PROJECT_A: &str = "dir:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub const PROJECT_C: &str = "dir:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
pub const PROJECT_B: &str = "dir:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
/// Chain Links (2 minute windows) per sync request.
const LINKS_PER_REQUEST: usize = 30;

/// A reviewer session cookie and the two submissions.
pub struct ReviewFixtures {
    pub server: TestServer,
    pub cookie: String,
    pub bundle_a: String,
    pub bundle_b: String,
    /// The 2-minute-aligned start of both Projects' work.
    pub t0: u64,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// One raw event as a Harness hook or the file watcher would record it
/// (metrics only, never content).
struct Ev<'a> {
    at: u64,
    kind: &'a str,
    harness: Option<&'a str>,
    session: Option<&'a str>,
    prompt_len: Option<i64>,
    symbol_hits: Option<i64>,
    stacktrace: Option<bool>,
    tool: Option<&'a str>,
    diff: Option<i64>,
}

impl<'a> Ev<'a> {
    fn new(at: u64, kind: &'a str) -> Self {
        Self {
            at,
            kind,
            harness: None,
            session: None,
            prompt_len: None,
            symbol_hits: None,
            stacktrace: None,
            tool: None,
            diff: None,
        }
    }
    fn by(mut self, harness: &'a str, session: &'a str) -> Self {
        self.harness = Some(harness);
        self.session = Some(session);
        self
    }
    fn tool(mut self, tool: &'a str) -> Self {
        self.tool = Some(tool);
        self
    }
    fn trace(mut self, has: bool) -> Self {
        self.stacktrace = Some(has);
        self
    }
    fn diff(mut self, lines: i64) -> Self {
        self.diff = Some(lines);
        self
    }
    fn prompt(mut self, len: i64, symbols: i64, trace: bool) -> Self {
        self.prompt_len = Some(len);
        self.symbol_hits = Some(symbols);
        self.stacktrace = Some(trace);
        self
    }
}

struct Writer<'a> {
    db: &'a Connection,
    project: &'a str,
    n: u64,
}

impl Writer<'_> {
    fn event(&mut self, e: Ev<'_>) {
        self.n += 1;
        let manual = e.harness.is_none();
        self.db
            .execute(
                "INSERT INTO traction_event
                     (event_id, schema_version, timestamp_ms, harness_id, session_id,
                      parent_orchestrator_id, event_type, end_reason, cwd, project_id, model_id,
                      network_class, attribution_source, prompt_char_len, repo_symbol_hits,
                      has_stacktrace, tool_name, exit_code, diff_lines_delta, mutation_kind)
                 VALUES (?1, 1, ?2, ?3, ?4, NULL, ?5, NULL, '/home/u/demo', ?6, NULL,
                         ?7, ?8, ?9, ?10, ?11, ?12, NULL, ?13, ?14)",
                params![
                    format!("019a7c2e-8b4d-7000-8000-{:012x}", self.n),
                    e.at as i64,
                    e.harness,
                    e.session,
                    e.kind,
                    self.project,
                    if manual { "manual" } else { "cloud_api" },
                    if manual {
                        "file_watcher"
                    } else {
                        "harness_hook"
                    },
                    e.prompt_len,
                    e.symbol_hits,
                    e.stacktrace,
                    e.tool,
                    e.diff,
                    (e.kind == "FILE_MUTATION").then_some("modified"),
                ],
            )
            .unwrap();
    }

    /// A Presence Minute; `counts` is `(keys, pointer, active sub-slots,
    /// cadence entropy per mille)`, `None` for a minute nobody was there.
    fn presence(&self, minute: u64, counts: Option<(u32, u32, u8, u32)>, category: CategorySec) {
        let present = counts.is_some();
        let (key, pointer, subslots, entropy) = counts.unwrap_or((0, 0, 0, 0));
        self.db
            .execute(
                "INSERT INTO presence_minute
                     (minute_start_ms, key_events, pointer_events, injected_events,
                      active_subslots, cadence_entropy_milli, category_sec,
                      category_switches, idle_sec, telemetry_tier)
                 VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6, ?7, ?8, 'full')",
                params![
                    minute as i64,
                    key,
                    pointer,
                    subslots,
                    present.then_some(entropy),
                    serde_json::to_string(&category).unwrap(),
                    if present { 2 } else { 0 },
                    if present { 0 } else { 60 },
                ],
            )
            .unwrap();
    }
}

/// What a jiggler leaves in a Presence Minute, by host OS (red-team attack
/// 2). The shapes are the exact rows each real backend writes
/// (`docs/protocol.md` 2b).
#[derive(Clone, Copy)]
pub enum Jiggle {
    /// Linux X11, tier `full`: every input event is an XTEST one
    /// (`injected_events == key + pointer`), so no sub-slot has real input.
    X11,
    /// macOS and Windows, tier `reduced`: input counts are `null`, the OS
    /// idle timer keeps resetting, so every sub-slot looks active.
    Reduced,
}

impl Writer<'_> {
    fn jiggled_presence(&self, minute: u64, shape: Jiggle, category: CategorySec) {
        let (keys, pointer, injected, subslots, entropy, tier) = match shape {
            Jiggle::X11 => (Some(0), Some(60), Some(60), Some(0), Some(140), "full"),
            Jiggle::Reduced => (None, None, None, Some(6), None, "reduced"),
        };
        self.db
            .execute(
                "INSERT INTO presence_minute
                     (minute_start_ms, key_events, pointer_events, injected_events,
                      active_subslots, cadence_entropy_milli, category_sec,
                      category_switches, idle_sec, telemetry_tier)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, 0, ?8)",
                params![
                    minute as i64,
                    keys,
                    pointer,
                    injected,
                    subslots,
                    entropy,
                    serde_json::to_string(&category).unwrap(),
                    tier,
                ],
            )
            .unwrap();
    }
}

/// Project C: Project B's scripted OpenCode prompt loop (a prompt every 90 s,
/// edits only in the first and last quarter hour) with a mouse jiggler
/// faking the person at the keyboard for all four hours.
pub fn seed_project_c_x11(dir: &Path, t0: u64) {
    seed_jiggled_loop(dir, t0, Jiggle::X11);
}

/// As [`seed_project_c_x11`], on macOS or Windows.
pub fn seed_project_c_reduced(dir: &Path, t0: u64) {
    seed_jiggled_loop(dir, t0, Jiggle::Reduced);
}

fn seed_jiggled_loop(dir: &Path, t0: u64, shape: Jiggle) {
    let db = Connection::open(dir.join(traction_daemon::DB_FILE)).unwrap();
    register_project(&db, PROJECT_C, "jiggle-factory");
    let mut w = Writer {
        db: &db,
        project: PROJECT_C,
        n: 0,
    };
    let category = CategorySec {
        ide: 60,
        ..CategorySec::default()
    };
    for m in 0..MINUTES {
        w.jiggled_presence(t0 + m * MIN, shape, category);
    }
    for i in 0..MINUTES * MIN / 90_000 {
        let start = t0 + i * 90_000;
        let by = |at, kind| Ev::new(start + at, kind).by("opencode", "sess-c");
        w.event(by(0, "PROMPT_SUBMIT").prompt(112, 0, false));
        w.event(by(20_000, "TOOL_PRE").tool("bash"));
        w.event(by(60_000, "TOOL_POST").tool("bash"));
        let minute = (start - t0) / MIN;
        if !(15..MINUTES - 15).contains(&minute) {
            w.event(by(70_000, "FILE_MUTATION").diff(20));
        }
        w.event(by(85_000, "TURN_END"));
    }
}

fn register_project(db: &Connection, project: &str, name: &str) {
    db.execute(
        "INSERT INTO project (project_id, kind, root_path, home_relative_path, name, first_seen_ms)
         VALUES (?1, 'dir', ?2, ?3, ?4, 1)",
        params![
            project,
            format!("/home/u/{name}"),
            format!("~/{name}"),
            name
        ],
    )
    .unwrap();
}

/// Project A: a person debugging with an agent for four hours. A 12 minute
/// cycle: a steering prompt of a different length and specificity, a failing
/// then passing test loop with harness edits, Manual Work edits, a human
/// commit. The person's input cadence varies minute to minute and they step
/// away now and then.
pub fn seed_project_a(dir: &Path, t0: u64) {
    let db = Connection::open(dir.join(traction_daemon::DB_FILE)).unwrap();
    register_project(&db, PROJECT_A, "payments-api");
    let mut w = Writer {
        db: &db,
        project: PROJECT_A,
        n: 0,
    };
    for m in 0..MINUTES {
        let category = CategorySec {
            ide: 20 + (m % 5) as u32 * 4,
            terminal: 15 + (m % 7) as u32 * 3,
            browser: 5 + (m % 4) as u32 * 3,
            ..CategorySec::default()
        };
        let counts = if m % 17 == 16 {
            (4, 2, 1, 700)
        } else {
            (
                18 + (m * 7 % 41) as u32,
                8 + (m * 13 % 31) as u32,
                3 + (m % 4) as u8,
                1400 + (m * 97 % 1900) as u32,
            )
        };
        w.presence(t0 + m * MIN, Some(counts), category);
    }
    for cycle in 0..MINUTES / 12 {
        let start = t0 + cycle * 12 * MIN;
        let session = format!("sess-a-{cycle}");
        let by = |at, kind| Ev::new(start + at, kind).by("claude-code", &session);
        // Steering prompts of every length: terse nudges, long specific asks.
        w.event(by(5_000, "PROMPT_SUBMIT").prompt(
            18 + (cycle * 53 % 320) as i64,
            (cycle % 5) as i64,
            cycle % 3 == 0,
        ));
        // Failing, then passing, test loops.
        w.event(by(25_000, "TOOL_FAIL").tool("test").trace(true));
        w.event(by(50_000, "FILE_MUTATION").diff(9));
        w.event(by(80_000, "TOOL_FAIL").tool("test").trace(cycle % 2 == 0));
        w.event(by(100_000, "FILE_MUTATION").diff(14));
        w.event(by(130_000, "TOOL_POST").tool("test"));
        w.event(by(150_000, "TURN_END"));
        // Manual Work: the person fixes the rest by hand.
        for offset in [5 * MIN + 20_000, 7 * MIN + 40_000, 9 * MIN] {
            w.event(Ev::new(start + offset, "FILE_MUTATION").diff(3));
        }
        // A human commit once the agent has been quiet for over a minute.
        db.execute(
            "INSERT INTO commit_observation (project_id, commit_oid, observed_ms)
             VALUES (?1, ?2, ?3)",
            params![
                PROJECT_A,
                format!("{:040x}", 0xa000 + cycle),
                (start + 10 * MIN + 5_000) as i64
            ],
        )
        .unwrap();
    }
}

/// Project B: a scripted loop. A machine-regular prompt of identical length
/// every 90 seconds for four hours, no human input at all, edits only in the
/// first and last quarter hour, so one stretch of three and a half hours
/// holds Agent Compute and no change evidence. No commits.
pub fn seed_project_b(dir: &Path, t0: u64) {
    let db = Connection::open(dir.join(traction_daemon::DB_FILE)).unwrap();
    register_project(&db, PROJECT_B, "feature-factory");
    let mut w = Writer {
        db: &db,
        project: PROJECT_B,
        n: 0,
    };
    for m in 0..MINUTES {
        w.presence(t0 + m * MIN, None, CategorySec::default());
    }
    for i in 0..MINUTES * MIN / 90_000 {
        let start = t0 + i * 90_000;
        let by = |at, kind| Ev::new(start + at, kind).by("opencode", "sess-b");
        w.event(by(0, "PROMPT_SUBMIT").prompt(112, 0, false));
        w.event(by(20_000, "TOOL_PRE").tool("bash"));
        w.event(by(60_000, "TOOL_POST").tool("bash"));
        let minute = (start - t0) / MIN;
        if !(15..MINUTES - 15).contains(&minute) {
            w.event(by(70_000, "FILE_MUTATION").diff(20));
        }
        w.event(by(85_000, "TURN_END"));
    }
}

pub fn daemon_config(data: &Path, home: &Path) -> DaemonConfig {
    let mut config = DaemonConfig::new(data.to_path_buf());
    config.home_dir = Some(home.to_path_buf());
    config.finalizer.enabled = false;
    config.presence.enabled = false;
    config.commits.enabled = false;
    config.claude_config_dir = None;
    config.http_port = 0;
    config.writer.commit_interval = Duration::from_millis(50);
    config.sync.interval = Duration::from_millis(100);
    config.sync.max_links_per_request = LINKS_PER_REQUEST;
    config.sync.request_timeout = Duration::from_secs(120);
    #[cfg(unix)]
    {
        config.socket_path = data.join("daemon.sock");
    }
    config
}

pub async fn login(server: &TestServer, data: &Path) {
    let (tx, rx) = std::sync::mpsc::channel();
    let options = LoginOptions {
        data_dir: data.to_path_buf(),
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
    let url = tokio::task::spawn_blocking(move || rx.recv().unwrap())
        .await
        .unwrap();
    approve(server, &url).await;
    login.await.unwrap().expect("login completes");
}

/// A device whose Project was sealed and synced live to the server (real
/// Anchors stored). The daemon is stopped; its data folder is what an
/// attacker with file access would find.
pub struct Synced {
    pub data: tempfile::TempDir,
    pub home: tempfile::TempDir,
    pub project: String,
}

/// Seals and syncs one Project. `offline_after` decides which sealed windows
/// go as an offline backlog.
pub async fn sync_project(
    server: &TestServer,
    project: &str,
    t0: u64,
    offline_after: Duration,
    seed: fn(&Path, u64),
) -> Synced {
    let data = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let mut config = daemon_config(data.path(), home.path());
    config.sync.enabled = false;
    traction_daemon::start(config.clone())
        .unwrap()
        .shutdown()
        .unwrap();
    seed(data.path(), t0);
    seal_and_sync(
        server,
        data,
        home,
        project,
        t0 + MINUTES * MIN,
        offline_after,
    )
    .await
}

/// Seals everything of a stopped daemon's data folder up to `end_ms`, pairs
/// it with the server and syncs the whole chain. `home` is the daemon's
/// `home_dir` (canonical). The finalizer's clock is an argument: everything
/// is sealed as of just after `end_ms`.
pub async fn seal_and_sync(
    server: &TestServer,
    data: tempfile::TempDir,
    home: tempfile::TempDir,
    project: &str,
    end_ms: u64,
    offline_after: Duration,
) -> Synced {
    let mut config = daemon_config(data.path(), home.path());
    let sealed = finalize_settled(
        data.path(),
        end_ms + TRACTION_RULES_2.bucket_settle_ms + TRACTION_RULES_2.context_fwd_ms() + WINDOW,
    )
    .unwrap();
    assert!(sealed > 0);
    login(server, data.path()).await;

    config.sync.enabled = true;
    config.sync.offline_after = offline_after;
    let daemon = traction_daemon::start(config).unwrap();
    let expected: i64 = {
        let db = Connection::open(data.path().join(traction_daemon::DB_FILE)).unwrap();
        db.query_row("SELECT count(*) FROM work_bucket", [], |r| r.get(0))
            .unwrap()
    };
    let mut stored = 0i64;
    for _ in 0..1200 {
        stored = sqlx::query_scalar("SELECT count(*) FROM work_buckets WHERE project_id = $1")
            .bind(project)
            .fetch_one(&server.pool)
            .await
            .unwrap();
        if stored == expected {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(stored, expected, "the daemon synced the whole chain");
    daemon.shutdown().unwrap();
    Synced {
        data,
        home,
        project: project.to_owned(),
    }
}

/// Submission Eligibility (ADR 0002): the Project is linked to a public repo
/// (the link call itself is tested in `postgres_ecosystem.rs`).
pub async fn link_public_repo(server: &TestServer, project: &str) {
    sqlx::query(
        "INSERT INTO linked_repos (user_id, project_id, github_repo_id, full_name,
                                   installation_id, linked_at_ms, repo_private, checked_at_ms)
         SELECT DISTINCT user_id, $1, 1296269, 'octocat/Hello-World', 4242, $2, FALSE, $2
         FROM devices ON CONFLICT DO NOTHING",
    )
    .bind(project)
    .bind(i64::try_from(now_ms()).unwrap())
    .execute(&server.pool)
    .await
    .unwrap();
}

/// `traction submit` of a synced device, as the CLI runs it.
pub async fn submit_synced(server: &TestServer, synced: &Synced) -> String {
    link_public_repo(server, &synced.project).await;
    let dir = synced.data.path().to_path_buf();
    let project = synced.project.clone();
    tokio::task::spawn_blocking(move || traction_daemon::submit_project(&dir, &project))
        .await
        .unwrap()
        .expect("traction submit succeeds")
}

async fn submit(
    server: &TestServer,
    project: &str,
    t0: u64,
    offline_after: Duration,
    seed: fn(&Path, u64),
) -> String {
    let synced = sync_project(server, project, t0, offline_after, seed).await;
    submit_synced(server, &synced).await
}

/// A server with the fake GitHub, a local blob store and one reviewer. The
/// guards keep the helpers alive for the test's length.
pub struct Stack {
    pub server: TestServer,
    _blobs: tempfile::TempDir,
    _app_key: tempfile::TempDir,
    _github: github::FakeGithub,
}

/// `max_anchor_lag_ms` `None` keeps the real lag policy.
pub async fn stack(admin_url: &str, max_anchor_lag_ms: Option<u64>) -> Stack {
    let mut config = Config::default();
    if let Some(lag) = max_anchor_lag_ms {
        config.anchor_policy.max_anchor_lag_ms = lag;
    }
    config.auth.dev_sub = "rev".into();
    config.roles.reviewers = vec!["rev".into()];
    stack_with_config(admin_url, config).await
}

pub async fn stack_with_config(admin_url: &str, mut config: Config) -> Stack {
    let blobs = tempfile::tempdir().unwrap();
    config.blob.local_dir = blobs.path().to_string_lossy().into_owned();
    let github = github::start().await;
    let app_key = tempfile::tempdir().unwrap();
    let key_path = app_key.path().join("app.pem");
    std::fs::write(&key_path, github::APP_KEY_PEM).unwrap();
    config.github.api_base_url = github.base.clone();
    config.github.app_id = github::APP_ID.into();
    config.github.private_key_file = Some(key_path.to_string_lossy().into_owned());
    let server = start(admin_url, config, None).await;
    Stack {
        server,
        _blobs: blobs,
        _app_key: app_key,
        _github: github,
    }
}

/// The reviewer's `/review` session cookie.
pub async fn reviewer_cookie(server: &TestServer) -> String {
    let reply = http(
        "GET",
        format!("{}/auth/review", server.base),
        None,
        vec![],
        None,
    )
    .await;
    assert_eq!(reply.status, 302, "{}", reply.body);
    reply
        .set_cookies
        .iter()
        .filter(|c| c.contains("Path=/review;"))
        .map(|c| c.split(';').next().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join("; ")
}

/// One real Frame per listed window (Visual Proof Mode, Step 3c): a recorded
/// real screen encoded, salted and encrypted by the daemon's post-grab path
/// and recorded by the writer's own insert, before the windows are sealed.
/// The daemon is stopped.
pub fn seed_frames(dir: &Path, t0: u64, windows: &[u64]) {
    traction_daemon::enable_visual_proof(dir).unwrap();
    let key = traction_daemon::VaultKey::load(dir).unwrap().unwrap();
    let fixture: &[u8] = include_bytes!("../data/frames/normal_1280x800.webp");
    let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(fixture)).unwrap();
    let (width, height) = decoder.dimensions();
    let channels = if decoder.has_alpha() { 4 } else { 3 };
    let mut rgb = vec![0u8; decoder.output_buffer_size().unwrap()];
    decoder.read_image(&mut rgb).unwrap();
    for &w in windows {
        let at = t0 + w * WINDOW + 30_000;
        let image = traction_daemon::Bgra {
            width,
            height,
            pixels: rgb
                .chunks_exact(channels)
                .flat_map(|p| {
                    [
                        p[2],
                        p[1].wrapping_add((w as u8).wrapping_mul(40)),
                        p[0],
                        0xFF,
                    ]
                })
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

/// Builds both submissions on one server with a reviewer signed in.
pub async fn build(admin_url: &str) -> ReviewFixtures {
    let blobs = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.blob.local_dir = blobs.path().to_string_lossy().into_owned();
    // Hours-old windows sent in real time must not be `late_anchor`: the
    // fixture's time is compressed, the policy under test is not.
    config.anchor_policy.max_anchor_lag_ms = 48 * 60 * MIN;
    config.auth.dev_sub = "rev".into();
    config.roles.reviewers = vec!["rev".into()];
    let github = github::start().await;
    let app_key = tempfile::tempdir().unwrap();
    let key_path = app_key.path().join("app.pem");
    std::fs::write(&key_path, github::APP_KEY_PEM).unwrap();
    config.github.api_base_url = github.base.clone();
    config.github.app_id = github::APP_ID.into();
    config.github.private_key_file = Some(key_path.to_string_lossy().into_owned());
    let server = start(admin_url, config, None).await;

    let t0 = (now_ms() - (HOURS * 60 + 10) * MIN) / WINDOW * WINDOW;
    // A: every window in real time. B: the first two of four sync requests
    // (the oldest 2 hours) are an offline backlog; the cut sits between
    // request 2 (about 188 minutes old) and request 3 (about 128).
    let day = Duration::from_secs(24 * 3600);
    let bundle_a = submit(&server, PROJECT_A, t0, day, seed_project_a).await;
    let bundle_b = submit(
        &server,
        PROJECT_B,
        t0,
        Duration::from_secs(160 * 60),
        seed_project_b,
    )
    .await;

    let reply = http(
        "GET",
        format!("{}/auth/review", server.base),
        None,
        vec![],
        None,
    )
    .await;
    assert_eq!(reply.status, 302, "{}", reply.body);
    let cookie = reply
        .set_cookies
        .iter()
        .filter(|c| c.contains("Path=/review;"))
        .map(|c| c.split(';').next().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join("; ");
    drop((blobs, app_key, github));
    ReviewFixtures {
        server,
        cookie,
        bundle_a,
        bundle_b,
        t0,
    }
}
