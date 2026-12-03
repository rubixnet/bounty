//! Seam A: the OpenCode DB poller through a real in-process daemon. The
//! databases are real SQLite files built from the DDL and rows captured by
//! `opencode run` on OpenCode 1.19.6 (V1) and 2.4.3 (V2) in
//! `tests/data/opencode/` (placeholders swapped for a temp repo, timestamps
//! moved to just after the test starts), appended over time through a
//! writer connection standing in for OpenCode. A real child process named
//! `opencode` stands in for a running OpenCode.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{RwLock, RwLockReadGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::{TestDaemon, canonical, fixtures, path_str, poll_until};
use rusqlite::{Connection, params_from_iter, types::Value as Sql};
use serde_json::{Value, json};
use tempfile::TempDir;
use traction_daemon::{DaemonConfig, OPENCODE_PLUGIN_PATH};

const WAIT: Duration = Duration::from_secs(40);
/// Longer than the poller's 2 s gap between queries and process scans.
const GAP: Duration = Duration::from_millis(2300);
/// Fixture timestamps are moved to start this long after "now".
const SHIFT_AHEAD_MS: i64 = 1500;

fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

// ---- a stand-in OpenCode process ----

/// A real process whose executable is named `opencode` (`opencode.exe` on
/// Windows). Killed on drop.
struct FakeOpencode {
    child: Child,
    _dir: TempDir,
}

/// What the stand-in process runs: this very test binary, copied to a file
/// named `opencode`, asked for this one ignored test. (A copied system
/// binary such as `sleep` is killed by macOS code signing.)
#[test]
#[ignore = "runs only as the stand-in opencode process"]
fn stand_in_opencode_process() {
    std::thread::sleep(Duration::from_secs(600));
}

impl FakeOpencode {
    fn spawn() -> Self {
        let dir = tempfile::tempdir().expect("temp");
        let name = if cfg!(windows) {
            "opencode.exe"
        } else {
            "opencode"
        };
        let program = dir.path().join(name);
        fs::copy(std::env::current_exe().expect("test binary"), &program)
            .expect("copy the test binary");
        let child = Command::new(&program)
            .args(["--ignored", "--exact", "stand_in_opencode_process"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn the stand-in opencode");
        Self { child, _dir: dir }
    }
}

impl Drop for FakeOpencode {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---- captured databases ----

struct Fixture {
    master: Vec<Value>,
    tables: BTreeMap<String, Vec<Value>>,
    min_time: i64,
}

const V1_SET: [&str; 4] = ["session", "message", "part", "session_message"];
const V2_SET: [&str; 3] = ["session_v2", "session_message", "session_part"];

fn is_time(n: i64) -> bool {
    (1_700_000_000_000..1_900_000_000_000).contains(&n)
}

fn min_time(value: &Value, min: &mut i64) {
    match value {
        Value::Number(n) => {
            if let Some(n) = n.as_i64().filter(|n| is_time(*n)) {
                *min = (*min).min(n);
            }
        }
        Value::Array(items) => items.iter().for_each(|v| min_time(v, min)),
        Value::Object(map) => map.values().for_each(|v| min_time(v, min)),
        _ => {}
    }
}

/// Moves every timestamp by `delta` and swaps `<REPO>`.
fn transform(value: &mut Value, delta: i64, repo: &str) {
    match value {
        Value::Number(n) => {
            if let Some(n) = n.as_i64().filter(|n| is_time(*n)) {
                *value = json!(n + delta);
            }
        }
        Value::String(text) => {
            if text.contains("<REPO>") {
                *text = text.replace("<REPO>", repo);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| transform(v, delta, repo)),
        Value::Object(map) => map.values_mut().for_each(|v| transform(v, delta, repo)),
        _ => {}
    }
}

impl Fixture {
    fn load(major: &str, scenario: &str) -> Self {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/opencode")
            .join(major)
            .join(scenario)
            .join("db.json");
        let json: Value = serde_json::from_str(&fs::read_to_string(file).expect("db.json"))
            .expect("db.json is JSON");
        let tables: BTreeMap<String, Vec<Value>> = json["tables"]
            .as_object()
            .expect("tables")
            .iter()
            .map(|(name, rows)| (name.clone(), rows.as_array().expect("rows").clone()))
            .collect();
        let mut min = i64::MAX;
        tables
            .values()
            .flatten()
            .for_each(|r| min_time(r, &mut min));
        Self {
            master: json["sqlite_master"].as_array().expect("master").clone(),
            tables,
            min_time: min,
        }
    }

    /// The captured DDL (tables and their indexes) of `names`.
    fn ddl(&self, names: &[&str]) -> Vec<String> {
        self.master
            .iter()
            .filter(|e| {
                e["sql"].is_string()
                    && names.contains(&e["tbl_name"].as_str().unwrap_or_default())
                    && !e["name"]
                        .as_str()
                        .unwrap_or_default()
                        .starts_with("sqlite_")
            })
            .map(|e| e["sql"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The rows of `table`, moved so the fixture starts `at` ms.
    fn rows(&self, table: &str, at: i64, repo: &Path) -> Vec<Value> {
        let delta = at - self.min_time;
        let mut rows = self.tables.get(table).cloned().unwrap_or_default();
        rows.iter_mut()
            .for_each(|row| transform(row, delta, path_str(repo)));
        rows
    }
}

fn sql_value(value: &Value) -> Sql {
    match value {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(i64::from(*b)),
        Value::Number(n) => n
            .as_i64()
            .map_or_else(|| Sql::Real(n.as_f64().unwrap()), Sql::Integer),
        Value::String(s) => Sql::Text(s.clone()),
        other => Sql::Text(other.to_string()),
    }
}

fn insert(db: &Connection, table: &str, rows: &[Value]) {
    for row in rows {
        let map = row.as_object().expect("row object");
        let columns: Vec<String> = map.keys().map(|c| format!("\"{c}\"")).collect();
        let marks = vec!["?"; columns.len()].join(", ");
        db.execute(
            &format!(
                "INSERT INTO \"{table}\" ({}) VALUES ({marks})",
                columns.join(", ")
            ),
            params_from_iter(map.values().map(sql_value)),
        )
        .expect("insert a captured row");
    }
}

/// Inserts every row of the fixture's tables in `tables`.
fn insert_all(db: &Connection, fixture: &Fixture, tables: &[&str], at: i64, repo: &Path) {
    let tx = db.unchecked_transaction().unwrap();
    for table in tables {
        insert(&tx, table, &fixture.rows(table, at, repo));
    }
    tx.commit().unwrap();
}

// ---- the rig ----

/// Any process named `opencode` makes the poller query, so the one test that
/// needs none running takes this exclusively; every other test holds it shared
/// for as long as its stand-in process lives.
static PROCESSES: RwLock<()> = RwLock::new(());

struct Rig {
    daemon: TestDaemon,
    db_path: PathBuf,
    writer: Connection,
    fake: Option<FakeOpencode>,
    repo: PathBuf,
    _oc: TempDir,
    _repo_dir: TempDir,
    _shared: Option<RwLockReadGuard<'static, ()>>,
}

fn fast(config: &mut DaemonConfig) {
    config.writer.commit_interval = Duration::from_millis(50);
}

impl Rig {
    /// A database holding `ddl` (and what `seed` writes), then a daemon
    /// polling it. `with_process` starts the stand-in OpenCode first.
    fn start(ddl: &[String], with_process: bool, seed: impl FnOnce(&Connection, &Path)) -> Self {
        let shared = PROCESSES.read().unwrap_or_else(|e| e.into_inner());
        let mut rig = Self::start_unlocked(ddl, with_process, seed);
        rig._shared = Some(shared);
        rig
    }

    /// [`Self::start`], with the database created after the daemon started.
    fn start_later(
        ddl: &[String],
        with_process: bool,
        seed: impl FnOnce(&Connection, &Path),
    ) -> Self {
        let shared = PROCESSES.read().unwrap_or_else(|e| e.into_inner());
        let mut rig = Self::start_inner(ddl, with_process, false, seed);
        rig._shared = Some(shared);
        rig
    }

    fn start_unlocked(
        ddl: &[String],
        with_process: bool,
        seed: impl FnOnce(&Connection, &Path),
    ) -> Self {
        Self::start_inner(ddl, with_process, true, seed)
    }

    /// `db_first`: the database (DDL and `seed`) exists before the daemon
    /// starts, as OpenCode's does for a user who installs Traction later;
    /// otherwise it is created after the daemon started.
    fn start_inner(
        ddl: &[String],
        with_process: bool,
        db_first: bool,
        seed: impl FnOnce(&Connection, &Path),
    ) -> Self {
        let mut seed = Some(seed);
        let mut seed = move |db: &Connection, repo: &Path| {
            if let Some(seed) = seed.take() {
                seed(db, repo);
            }
        };
        let oc = tempfile::tempdir().expect("temp");
        let db_path = canonical(oc.path()).join("opencode.db");
        let repo_dir = tempfile::tempdir().expect("temp");
        let repo = canonical(&fixtures::repo(
            &canonical(repo_dir.path()).join("repo"),
            None,
        ));
        let create = |seed: &mut dyn FnMut(&Connection, &Path)| {
            let writer = Connection::open(&db_path).expect("db");
            writer.pragma_update(None, "journal_mode", "WAL").unwrap();
            // OpenCode's captured rows reference tables (`project`) not built here.
            writer.pragma_update(None, "foreign_keys", "OFF").unwrap();
            for sql in ddl {
                writer.execute_batch(sql).expect("captured DDL");
            }
            seed(&writer, &repo);
            writer
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
                .unwrap();
            writer
        };
        let start_daemon = || {
            let path = db_path.clone();
            TestDaemon::start_with(move |config| {
                fast(config);
                config.opencode_db = Some(path);
            })
        };
        let fake = with_process.then(FakeOpencode::spawn);
        let (daemon, writer) = if db_first {
            let writer = create(&mut seed);
            (start_daemon(), writer)
        } else {
            let daemon = start_daemon();
            (daemon, create(&mut seed))
        };
        Self {
            daemon,
            db_path,
            writer,
            fake,
            repo,
            _oc: oc,
            _repo_dir: repo_dir,
            _shared: None,
        }
    }

    /// A write to something the poller does not read: a wake, no data.
    fn wake(&self) {
        self.writer
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS traction_wake (n INTEGER);
                 INSERT INTO traction_wake VALUES (1);",
            )
            .unwrap();
    }

    fn cursors(&self) -> BTreeMap<String, i64> {
        let db = self.daemon.live_db();
        let mut stmt = db
            .prepare("SELECT table_set, cursor_ms FROM opencode_poll_cursor")
            .unwrap();
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    /// Wakes the poller until `sets` cursors are stored: every set has been
    /// seen once, so what is written next counts as live.
    fn prime(&self, sets: usize) {
        poll_until(WAIT, "the poller's first sight", || {
            if self.cursors().len() >= sets {
                return Some(());
            }
            self.wake();
            std::thread::sleep(Duration::from_millis(300));
            None
        });
    }

    fn events(&self) -> Vec<Row> {
        stored(&self.daemon.live_db())
    }

    /// Waits until the stored sequence is `expected`.
    fn expect(&self, expected: &[&str]) -> Vec<Row> {
        let deadline = Instant::now() + WAIT;
        loop {
            let rows = self.events();
            let shapes: Vec<String> = rows.iter().map(shape).collect();
            if shapes == expected {
                return rows;
            }
            assert!(
                Instant::now() < deadline,
                "expected {expected:?}, stored {shapes:?} {:?}",
                rows.iter()
                    .map(|r| (r.timestamp_ms - now_ms(), r.event_type.clone()))
                    .collect::<Vec<_>>()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn v1_ddl() -> Vec<String> {
    Fixture::load("v1", "normal-multi-tool").ddl(&V1_SET)
}

fn v2_ddl() -> Vec<String> {
    Fixture::load("v2", "normal-multi-tool").ddl(&V2_SET)
}

// ---- stored rows ----

#[derive(Debug, Clone)]
struct Row {
    event_id: String,
    timestamp_ms: i64,
    session_id: String,
    parent: Option<String>,
    event_type: String,
    end_reason: Option<String>,
    cwd: Option<String>,
    attribution_source: String,
    prompt_char_len: Option<i64>,
    tool_name: Option<String>,
    exit_code: Option<i64>,
}

fn rank(event_type: &str) -> u8 {
    match event_type {
        "SESSION_START" => 0,
        "PROMPT_SUBMIT" => 1,
        "TOOL_PRE" => 2,
        "TOOL_POST" | "TOOL_FAIL" => 3,
        _ => 4,
    }
}

fn stored(db: &Connection) -> Vec<Row> {
    let mut stmt = db
        .prepare(
            "SELECT event_id, timestamp_ms, session_id, parent_orchestrator_id, event_type,
                    end_reason, cwd, attribution_source, prompt_char_len, tool_name, exit_code
             FROM traction_event WHERE event_type <> 'FILE_MUTATION' AND harness_id = 'opencode'",
        )
        .unwrap();
    let mut rows: Vec<Row> = stmt
        .query_map([], |row| {
            Ok(Row {
                event_id: row.get(0)?,
                timestamp_ms: row.get(1)?,
                session_id: row.get(2)?,
                parent: row.get(3)?,
                event_type: row.get(4)?,
                end_reason: row.get(5)?,
                cwd: row.get(6)?,
                attribution_source: row.get(7)?,
                prompt_char_len: row.get(8)?,
                tool_name: row.get(9)?,
                exit_code: row.get(10)?,
            })
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    rows.sort_by(|a, b| {
        (a.timestamp_ms, rank(&a.event_type), &a.event_id).cmp(&(
            b.timestamp_ms,
            rank(&b.event_type),
            &b.event_id,
        ))
    });
    rows
}

/// `TYPE[/end_reason][:tool][:xN]`.
fn shape(row: &Row) -> String {
    let mut text = row.event_type.clone();
    if let Some(reason) = &row.end_reason {
        text += &format!("/{reason}");
    }
    if let Some(tool) = &row.tool_name {
        text += &format!(":{tool}");
    }
    if let Some(code) = row.exit_code {
        text += &format!(":x{code}");
    }
    text
}

fn sorted_ids(rows: &[Row]) -> Vec<String> {
    let mut ids: Vec<String> = rows.iter().map(|r| r.event_id.clone()).collect();
    ids.sort();
    ids
}

fn has_no_duplicates(rows: &[Row]) -> bool {
    let ids = sorted_ids(rows);
    let mut unique = ids.clone();
    unique.dedup();
    unique.len() == ids.len()
}

// ---- scenarios ----

const NORMAL_V1: &[&str] = &[
    "SESSION_START",
    "PROMPT_SUBMIT",
    "TOOL_PRE:write",
    "TOOL_POST:write",
    "TOOL_PRE:bash",
    "TOOL_POST:bash:x0",
    "TURN_END/completed",
];
const NORMAL_V2: &[&str] = &[
    "SESSION_START",
    "PROMPT_SUBMIT",
    "TOOL_PRE:write",
    "TOOL_POST:write",
    "TOOL_PRE:shell",
    "TOOL_POST:shell:x0",
    "TURN_END/completed",
];
const FAILURE_V1: &[&str] = &[
    "SESSION_START",
    "PROMPT_SUBMIT",
    "TOOL_PRE:bash",
    "TOOL_POST:bash:x1",
    "TOOL_PRE:read",
    "TOOL_FAIL:read",
    "TURN_END/completed",
];
const TWO_TURNS_V1: &[&str] = &[
    "SESSION_START",
    "PROMPT_SUBMIT",
    "TURN_END/completed",
    "PROMPT_SUBMIT",
    "TOOL_PRE:bash",
    "TOOL_POST:bash:x0",
    "TURN_END/completed",
];
const TWO_TURNS_V2: &[&str] = &[
    "SESSION_START",
    "PROMPT_SUBMIT",
    "TURN_END/completed",
    "PROMPT_SUBMIT",
    "TOOL_PRE:shell",
    "TOOL_POST:shell:x0",
    "TURN_END/completed",
];

const SCENARIOS: &[(&str, &str, &[&str])] = &[
    ("v1", "normal-multi-tool", NORMAL_V1),
    ("v1", "tool-failure", FAILURE_V1),
    (
        "v1",
        "interrupted-turn",
        &["SESSION_START", "PROMPT_SUBMIT", "TOOL_PRE:bash"],
    ),
    ("v1", "api-error", &["SESSION_START", "PROMPT_SUBMIT"]),
    ("v1", "two-turns", TWO_TURNS_V1),
    (
        "v1",
        "stop-resume-track",
        &["SESSION_START", "PROMPT_SUBMIT", "TURN_END/completed"],
    ),
    ("v2", "normal-multi-tool", NORMAL_V2),
    (
        "v2",
        "tool-failure",
        &[
            "SESSION_START",
            "PROMPT_SUBMIT",
            "TOOL_PRE:shell",
            "TOOL_POST:shell:x1",
            "TOOL_PRE:read",
            "TOOL_FAIL:read",
            "TURN_END/completed",
        ],
    ),
    (
        "v2",
        "interrupted-turn",
        &[
            "SESSION_START",
            "PROMPT_SUBMIT",
            "TOOL_PRE:shell",
            "TOOL_FAIL:shell",
            "TURN_END/aborted",
        ],
    ),
    (
        "v2",
        "api-error",
        &["SESSION_START", "PROMPT_SUBMIT", "STOP_FAILURE"],
    ),
    ("v2", "two-turns", TWO_TURNS_V2),
    (
        "v2",
        "stop-resume-track",
        &["SESSION_START", "PROMPT_SUBMIT", "TURN_END/completed"],
    ),
    (
        "v2",
        "command-collision",
        &[
            "SESSION_START",
            "PROMPT_SUBMIT",
            "TURN_END/completed",
            // The markdown command ran as a prompt; the capture ends there.
            "PROMPT_SUBMIT",
        ],
    ),
];

fn normal(major: &str) -> &'static [&'static str] {
    if major == "v1" { NORMAL_V1 } else { NORMAL_V2 }
}

fn set_tables(major: &str) -> &'static [&'static str] {
    if major == "v1" {
        &["session", "message", "part"]
    } else {
        &V2_SET
    }
}

fn ddl_of(major: &str) -> Vec<String> {
    if major == "v1" { v1_ddl() } else { v2_ddl() }
}

#[test]
fn every_captured_scenario_maps_to_its_exact_event_sequence() {
    for (major, scenario, expected) in SCENARIOS {
        let fixture = Fixture::load(major, scenario);
        let rig = Rig::start(&ddl_of(major), true, |_, _| {});
        rig.prime(1);
        let at = now_ms() + SHIFT_AHEAD_MS;
        insert_all(&rig.writer, &fixture, set_tables(major), at, &rig.repo);
        let rows = rig.expect(expected);
        for row in &rows {
            assert_eq!(
                row.attribution_source, "harness_db_poll",
                "{major}/{scenario}"
            );
            assert_eq!(
                row.cwd.as_deref(),
                Some(path_str(&rig.repo)),
                "{major}/{scenario}"
            );
        }
        let mut daemon = rig.daemon;
        // Nothing more arrives, and nothing is stored twice.
        std::thread::sleep(GAP);
        let db = daemon.shutdown_and_open_db();
        let after = stored(&db);
        assert_eq!(
            after.iter().map(shape).collect::<Vec<_>>(),
            *expected,
            "{major}/{scenario}"
        );
        assert!(has_no_duplicates(&after), "{major}/{scenario}");
    }
}

#[test]
fn prompt_metrics_are_computed_and_no_text_is_stored() {
    for major in ["v1", "v2"] {
        let fixture = Fixture::load(major, "normal-multi-tool");
        let rig = Rig::start(&ddl_of(major), true, |_, _| {});
        rig.prime(1);
        insert_all(
            &rig.writer,
            &fixture,
            set_tables(major),
            now_ms() + SHIFT_AHEAD_MS,
            &rig.repo,
        );
        let rows = rig.expect(normal(major));
        let prompt = rows
            .iter()
            .find(|r| r.event_type == "PROMPT_SUBMIT")
            .unwrap();
        // The captured prompt, without the JSON quotes V1 wraps it in.
        assert_eq!(prompt.prompt_char_len, Some(176), "{major}");
        let mut daemon = rig.daemon;
        let db = daemon.shutdown_and_open_db();
        for needle in ["TRACTION-CANARY", "notes.txt", "Created notes"] {
            assert_eq!(
                common::sentinel_hits_in_tables(&db, needle),
                0,
                "{major} {needle}"
            );
            common::assert_no_file_contains(daemon.data_dir(), needle);
        }
    }
}

#[test]
fn first_start_skips_history_and_reads_only_what_is_written_after() {
    let old = Fixture::load("v1", "normal-multi-tool");
    let live = Fixture::load("v1", "tool-failure");
    let rig = Rig::start(&v1_ddl(), true, |db, repo| {
        // History: an hour old.
        insert_all(
            db,
            &old,
            &["session", "message", "part"],
            now_ms() - 3_600_000,
            repo,
        );
    });
    rig.prime(1);
    // Seeded just past the newest history row (an hour old), not at now.
    assert!(rig.cursors()["v1"] >= now_ms() - 3_700_000);
    assert!(rig.events().is_empty(), "history is not backfilled");
    insert_all(
        &rig.writer,
        &live,
        &["session", "message", "part"],
        now_ms() + SHIFT_AHEAD_MS,
        &rig.repo,
    );
    let rows = rig.expect(FAILURE_V1);
    assert!(
        rows.iter()
            .all(|r| r.session_id.starts_with("ses_dc5b8ee5"))
    );
}

#[test]
fn a_v2_set_appearing_later_is_not_backfilled_while_v1_keeps_its_cursor() {
    let v1 = Fixture::load("v1", "normal-multi-tool");
    let v1_second = Fixture::load("v1", "two-turns");
    let v2_old = Fixture::load("v2", "tool-failure");
    let v2_live = Fixture::load("v2", "normal-multi-tool");
    // The V2-only tables (a V1 database already has `session_message`).
    let v2_extra = v2_live.ddl(&["session_v2", "session_part"]);
    let v1_tables = ["session", "message", "part"];

    for empty_v2_from_the_start in [true, false] {
        let mut ddl = v1_ddl();
        if empty_v2_from_the_start {
            ddl.extend(v2_extra.clone());
        }
        let rig = Rig::start(&ddl, true, |_, _| {});
        rig.prime(if empty_v2_from_the_start { 2 } else { 1 });
        let v1_cursor = rig.cursors()["v1"];

        // V1 live rows.
        insert_all(
            &rig.writer,
            &v1,
            &v1_tables,
            now_ms() + SHIFT_AHEAD_MS,
            &rig.repo,
        );
        rig.expect(NORMAL_V1);

        // A migration copies V1 history into the V2 tables, old
        // `time_updated` and all.
        if !empty_v2_from_the_start {
            for sql in &v2_extra {
                rig.writer.execute_batch(sql).unwrap();
            }
        }
        insert_all(
            &rig.writer,
            &v2_old,
            &V2_SET,
            now_ms() - 3_600_000,
            &rig.repo,
        );
        // V1 keeps going meanwhile.
        insert_all(
            &rig.writer,
            &v1_second,
            &v1_tables,
            // After the first run's rows (the V1 cursor is past them).
            now_ms() + 15_000,
            &rig.repo,
        );
        rig.prime(2);
        // Each session's own sequence (the two runs overlap in time).
        let by_session = |prefix: &str| -> Vec<String> {
            rig.events()
                .iter()
                .filter(|r| r.session_id.starts_with(prefix))
                .map(shape)
                .collect()
        };
        let deadline = Instant::now() + WAIT;
        while by_session("ses_dc5b68b1") != TWO_TURNS_V1 {
            assert!(
                Instant::now() < deadline,
                "{:?}",
                by_session("ses_dc5b68b1")
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(by_session("ses_dc5b9de9"), NORMAL_V1);
        assert!(
            rig.events()
                .iter()
                .all(|r| !r.session_id.starts_with("ses_dc5b8ee5")),
            "nothing from the migrated V2 rows"
        );
        assert!(rig.cursors()["v1"] > v1_cursor);

        // Live V2 rows are read from then on.
        insert_all(
            &rig.writer,
            &v2_live,
            &V2_SET,
            now_ms() + SHIFT_AHEAD_MS,
            &rig.repo,
        );
        let deadline = Instant::now() + WAIT;
        loop {
            let v2: Vec<String> = rig
                .events()
                .iter()
                .filter(|r| r.session_id.starts_with("ses_dc5b9ad7"))
                .map(shape)
                .collect();
            if !v2.is_empty() {
                assert_eq!(
                    v2, NORMAL_V2,
                    "empty_v2_from_the_start={empty_v2_from_the_start}"
                );
                break;
            }
            assert!(Instant::now() < deadline, "live V2 rows were never read");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            !rig.events()
                .iter()
                .any(|r| r.session_id.starts_with("ses_dc5b8ee5")),
            "the migrated history was never emitted"
        );
    }
}

#[test]
fn restarting_the_daemon_resumes_from_the_saved_cursor_with_nothing_lost_or_doubled() {
    for major in ["v1", "v2"] {
        let fixture = Fixture::load(major, "two-turns");
        let mut rig = Rig::start(&ddl_of(major), true, |_, _| {});
        rig.prime(1);
        let at = now_ms() + SHIFT_AHEAD_MS;
        let (session_table, message_table, part_table) = if major == "v1" {
            ("session", "message", "part")
        } else {
            ("session_v2", "session_message", "session_part")
        };

        // Turn one ends at the first finished assistant message / idle row.
        let split = fixture
            .rows(message_table, at, &rig.repo)
            .iter()
            .filter(|r| {
                if major == "v1" {
                    r["data"]["finish"] == "stop"
                } else {
                    r["data"]["outcome"] == "succeeded"
                }
            })
            .map(|r| r["time_updated"].as_i64().unwrap())
            .min()
            .unwrap();
        // The session row as first written; its last update comes later.
        let mut session = fixture.rows(session_table, at, &rig.repo);
        let final_updated = session[0]["time_updated"].as_i64().unwrap();
        session[0]["time_updated"] = session[0]["time_created"].clone();
        insert(&rig.writer, session_table, &session);
        let batch = |rig: &Rig, first: bool| {
            let tx = rig.writer.unchecked_transaction().unwrap();
            for table in [message_table, part_table] {
                let rows: Vec<Value> = fixture
                    .rows(table, at, &rig.repo)
                    .into_iter()
                    .filter(|r| (r["time_updated"].as_i64().unwrap() <= split) == first)
                    .collect();
                insert(&tx, table, &rows);
            }
            tx.commit().unwrap();
        };
        batch(&rig, true);
        rig.expect(&["SESSION_START", "PROMPT_SUBMIT", "TURN_END/completed"]);

        // The daemon goes down and comes back; OpenCode carried on.
        let path = rig.db_path.clone();
        rig.daemon.restart_in_place(|config| {
            fast(config);
            config.opencode_db = Some(path);
        });
        batch(&rig, false);
        rig.writer
            .execute(
                &format!("UPDATE {session_table} SET time_updated = ?1"),
                [final_updated],
            )
            .unwrap();
        let expected = if major == "v1" {
            TWO_TURNS_V1
        } else {
            TWO_TURNS_V2
        };
        rig.expect(expected);
        let mut daemon = rig.daemon;
        std::thread::sleep(GAP);
        let db = daemon.shutdown_and_open_db();
        let rows = stored(&db);
        assert!(has_no_duplicates(&rows), "{major}: no duplicate");
        assert_eq!(rows.len(), expected.len(), "{major}: no loss");
    }
}

#[test]
fn rows_with_the_same_millisecond_in_separate_commits_are_all_read() {
    let rig = Rig::start(&v2_ddl(), true, |_, _| {});
    rig.prime(1);
    let t = now_ms() + SHIFT_AHEAD_MS;
    rig.writer
        .execute(
            "INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated)
             VALUES ('ses_same', 'p', 's', ?1, '2', ?2, ?2)",
            rusqlite::params![path_str(&rig.repo), t],
        )
        .unwrap();
    let user = |id: &str, seq: i64| {
        rig.writer
            .execute(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data)
                 VALUES (?1, 'ses_same', 'user', ?2, ?3, ?3, '{\"text\":\"hello there\",\"files\":[]}')",
                rusqlite::params![id, seq, t],
            )
            .unwrap();
    };
    user("msg_a", 1);
    rig.expect(&["SESSION_START", "PROMPT_SUBMIT"]);
    user("msg_b", 2);
    let rows = rig.expect(&["SESSION_START", "PROMPT_SUBMIT", "PROMPT_SUBMIT"]);
    assert!(rows.iter().all(|r| r.timestamp_ms == t));
}

#[test]
fn a_v1_prompt_whose_text_part_lands_after_its_message_row_is_measured_once_complete() {
    let rig = Rig::start(&v1_ddl(), true, |_, _| {});
    rig.prime(1);
    let t = now_ms() + SHIFT_AHEAD_MS;
    rig.writer
        .execute(
            "INSERT INTO session (id, project_id, slug, directory, title, version, time_created, time_updated)
             VALUES ('ses_late', 'p', 's', ?1, 't', '1', ?2, ?2)",
            rusqlite::params![path_str(&rig.repo), t],
        )
        .unwrap();
    rig.writer
        .execute(
            "INSERT INTO message (id, session_id, time_created, time_updated, data)
             VALUES ('msg_late', 'ses_late', ?1, ?1, '{\"role\":\"user\"}')",
            [t],
        )
        .unwrap();
    // The poller has seen the message but must wait for its text.
    rig.expect(&["SESSION_START"]);
    rig.writer
        .execute(
            "INSERT INTO part (id, message_id, session_id, time_created, time_updated, data)
             VALUES ('prt_late', 'msg_late', 'ses_late', ?1, ?1, '{\"type\":\"text\",\"text\":\"\\\"twelve chars\\\"\"}')",
            [t + 5],
        )
        .unwrap();
    let rows = rig.expect(&["SESSION_START", "PROMPT_SUBMIT"]);
    assert_eq!(rows[1].prompt_char_len, Some(12));
}

#[test]
fn a_child_session_links_its_parent() {
    let rig = Rig::start(&v2_ddl(), true, |_, _| {});
    rig.prime(1);
    let t = now_ms() + SHIFT_AHEAD_MS;
    rig.writer
        .execute(
            "INSERT INTO session_v2 (id, project_id, parent_id, slug, directory, version, time_created, time_updated)
             VALUES ('ses_child', 'p', 'ses_parent', 's', ?1, '2', ?2, ?2)",
            rusqlite::params![path_str(&rig.repo), t],
        )
        .unwrap();
    let rows = rig.expect(&["SESSION_START"]);
    assert_eq!(rows[0].parent.as_deref(), Some("ses_parent"));
}

#[test]
fn nothing_is_queried_without_a_live_opencode_process_and_what_was_written_meanwhile_is_read_once_one_runs()
 {
    let live = Fixture::load("v1", "tool-failure");
    let v1_tables = ["session", "message", "part"];
    let _exclusive = PROCESSES.write().unwrap_or_else(|e| e.into_inner());
    // The database exists, empty, when the daemon starts: the start-up seed
    // is the one read that needs no process.
    let mut rig = Rig::start_unlocked(&v1_ddl(), false, |_, _| {});
    let seeded = poll_until(WAIT, "the start-up seed", || {
        rig.cursors().get("v1").copied()
    });

    // OpenCode is not running, yet writes (as a crashed or hidden one
    // might): nothing is checked or queried.
    for _ in 0..2 {
        rig.wake();
        std::thread::sleep(GAP);
    }
    insert_all(
        &rig.writer,
        &live,
        &v1_tables,
        now_ms() + SHIFT_AHEAD_MS,
        &rig.repo,
    );
    std::thread::sleep(GAP * 2);
    assert_eq!(rig.cursors()["v1"], seeded, "no query ran");
    assert!(rig.events().is_empty());

    // OpenCode starts: the next write wakes the poller, which now reads what
    // was written since the daemon started (the first session included).
    rig.fake = Some(FakeOpencode::spawn());
    rig.wake();
    rig.expect(FAILURE_V1);

    // OpenCode exits: writes are not read any more.
    rig.fake = None;
    std::thread::sleep(GAP);
    rig.wake();
    std::thread::sleep(GAP);
    let again = Fixture::load("v1", "two-turns");
    insert_all(
        &rig.writer,
        &again,
        &v1_tables,
        now_ms() + 15_000,
        &rig.repo,
    );
    std::thread::sleep(GAP * 2);
    assert_eq!(rig.events().len(), FAILURE_V1.len());
}

#[test]
fn a_wake_answered_from_a_fresh_not_running_is_rescanned_when_it_expires() {
    let live = Fixture::load("v1", "normal-multi-tool");
    let _exclusive = PROCESSES.write().unwrap_or_else(|e| e.into_inner());
    let mut rig = Rig::start_unlocked(&v1_ddl(), false, |_, _| {});
    poll_until(WAIT, "the start-up seed", || {
        rig.cursors().get("v1").copied()
    });
    // A write with no OpenCode running: the scan says "not running".
    rig.wake();
    std::thread::sleep(Duration::from_millis(300));
    // OpenCode starts and writes at once: the poller gets no further
    // notification after the answer expires, so only the rescan finds it.
    rig.fake = Some(FakeOpencode::spawn());
    insert_all(
        &rig.writer,
        &live,
        &["session", "message", "part"],
        now_ms() + SHIFT_AHEAD_MS,
        &rig.repo,
    );
    rig.expect(NORMAL_V1);
}

#[test]
fn a_database_created_after_the_daemon_started_has_its_first_session_read() {
    for major in ["v1", "v2"] {
        let fixture = Fixture::load(major, "normal-multi-tool");
        let rig = Rig::start_later(&ddl_of(major), true, |_, _| {});
        insert_all(
            &rig.writer,
            &fixture,
            set_tables(major),
            now_ms() + SHIFT_AHEAD_MS,
            &rig.repo,
        );
        rig.expect(normal(major));
    }
}

#[test]
fn a_backlog_larger_than_one_page_is_read_whole_with_no_row_lost_at_a_page_edge() {
    let rig = Rig::start(&v2_ddl(), true, |_, _| {});
    rig.prime(1);
    let t = now_ms() + SHIFT_AHEAD_MS;
    let tx = rig.writer.unchecked_transaction().unwrap();
    tx.execute(
        "INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated)
         VALUES ('ses_big', 'p', 's', ?1, '2', ?2, ?2)",
        rusqlite::params![path_str(&rig.repo), t],
    )
    .unwrap();
    // Three tool parts per millisecond, so a page edge falls inside one.
    let parts = 1300i64;
    for i in 0..parts {
        let at = t + i / 3;
        tx.execute(
            "INSERT INTO session_part (message_id, session_id, ordinal, type, call_id, time_created, time_updated, data)
             VALUES ('msg_big', 'ses_big', ?1, 'tool', ?2, ?3, ?3, ?4)",
            rusqlite::params![
                i,
                format!("call_{i}"),
                at,
                json!({"type": "tool", "name": "shell", "state": {"status": "completed"},
                       "time": {"ran": at, "completed": at}}).to_string(),
            ],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    let want = 1 + 2 * usize::try_from(parts).unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        let rows = rig.events();
        if rows.len() == want {
            assert!(has_no_duplicates(&rows));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "stored {} of {want} events",
            rows.len()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_row_committed_late_below_the_cursor_is_read_once() {
    let rig = Rig::start(&v2_ddl(), true, |_, _| {});
    rig.prime(1);
    let t = now_ms() + 5_000;
    rig.writer
        .execute(
            "INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated)
             VALUES ('ses_late', 'p', 's', ?1, '2', ?2, ?2)",
            rusqlite::params![path_str(&rig.repo), t],
        )
        .unwrap();
    let user = |id: &str, seq: i64, at: i64| {
        rig.writer
            .execute(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data)
                 VALUES (?1, 'ses_late', 'user', ?2, ?3, ?3, '{\"text\":\"hello there\",\"files\":[]}')",
                rusqlite::params![id, seq, at],
            )
            .unwrap();
    };
    user("msg_later", 2, t + 1_000);
    rig.expect(&["SESSION_START", "PROMPT_SUBMIT"]);
    // Committed after a row 500 ms newer was read: its time is below the
    // cursor, inside the lookback.
    user("msg_earlier", 1, t + 500);
    let rows = rig.expect(&["SESSION_START", "PROMPT_SUBMIT", "PROMPT_SUBMIT"]);
    assert_eq!(rows[1].timestamp_ms, t + 500);
    // And nothing is stored twice however often the window is read again.
    rig.wake();
    std::thread::sleep(GAP * 2);
    assert!(has_no_duplicates(&rig.events()));
    assert_eq!(rig.events().len(), 3);
}

#[test]
fn an_old_user_message_with_no_text_part_is_a_prompt_with_no_metrics() {
    let rig = Rig::start(&v1_ddl(), true, |_, _| {});
    rig.prime(1);
    let t = now_ms() + SHIFT_AHEAD_MS;
    rig.writer
        .execute(
            "INSERT INTO session (id, project_id, slug, directory, title, version, time_created, time_updated)
             VALUES ('ses_files', 'p', 's', ?1, 't', '1', ?2, ?2)",
            rusqlite::params![path_str(&rig.repo), t],
        )
        .unwrap();
    // Created 30 s ago, touched now: past the wait for its text part.
    rig.writer
        .execute(
            "INSERT INTO message (id, session_id, time_created, time_updated, data)
             VALUES ('msg_files', 'ses_files', ?1, ?2, '{\"role\":\"user\"}')",
            [now_ms() - 30_000, t],
        )
        .unwrap();
    // The prompt predates the session row, so it sorts first.
    let rows = rig.expect(&["PROMPT_SUBMIT", "SESSION_START"]);
    assert_eq!(rows[0].prompt_char_len, None);
}

#[test]
fn the_database_is_never_written_and_a_concurrent_writer_is_never_blocked() {
    let fixture = Fixture::load("v2", "normal-multi-tool");
    let rig = Rig::start(&v2_ddl(), true, |_, _| {});
    // The writer keeps its changes in the WAL, as OpenCode's does while it
    // runs; only the main file is compared.
    rig.writer
        .pragma_update(None, "wal_autocheckpoint", 0)
        .unwrap();
    rig.writer
        .execute_batch("CREATE TABLE traction_wake (n INTEGER);")
        .unwrap();
    rig.writer
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    rig.prime(1);
    let main_file = |path: &Path| {
        (
            fs::read(path).unwrap(),
            fs::metadata(path).unwrap().modified().unwrap(),
        )
    };
    let before = main_file(&rig.db_path);

    // The captured rows land first (one writer at a time: the test's own
    // two writers would otherwise block each other).
    insert_all(
        &rig.writer,
        &fixture,
        &V2_SET,
        now_ms() + SHIFT_AHEAD_MS,
        &rig.repo,
    );
    // Then a second connection writes in a loop with no busy timeout while
    // the poller reads: one SQLITE_BUSY caused by a query would fail it.
    let path = rig.db_path.clone();
    let writer = std::thread::spawn(move || {
        let conn = Connection::open(path).unwrap();
        conn.busy_timeout(Duration::ZERO).unwrap();
        conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
        let until = Instant::now() + Duration::from_secs(6);
        let mut writes = 0u32;
        while Instant::now() < until {
            conn.execute("INSERT INTO traction_wake VALUES (1)", [])
                .expect("the poller must never block a writer");
            writes += 1;
            std::thread::sleep(Duration::from_millis(3));
        }
        writes
    });
    rig.expect(NORMAL_V2);
    assert!(writer.join().unwrap() > 50);
    let after = main_file(&rig.db_path);
    assert!(before == after, "opencode.db bytes or mtime changed");
}

// ---- plugin + poller ----

fn plugin_post(daemon: &TestDaemon, payload: &Value) {
    let response = daemon
        .caller()
        .request("POST", OPENCODE_PLUGIN_PATH)
        .body(payload.to_string())
        .send();
    assert_eq!(response.status, 200, "{payload}");
}

fn captured_posts(major: &str, scenario: &str, repo: &Path) -> Vec<Value> {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/opencode")
        .join(major)
        .join(scenario)
        .join("posts.jsonl");
    fs::read_to_string(file)
        .unwrap()
        .lines()
        .map(|line| {
            let mut value: Value = serde_json::from_str(line).unwrap();
            if let Some(cwd) = value["cwd"].as_str() {
                value["cwd"] = json!(cwd.replace("<REPO>", path_str(repo)));
            }
            value
        })
        .collect()
}

#[test]
fn the_poller_derives_the_same_tool_and_prompt_ids_as_the_plugin_route() {
    for major in ["v1", "v2"] {
        // The plugin's view.
        let mut plugin_daemon = TestDaemon::start_with(fast);
        let repo = canonical(&fixtures::repo(&plugin_daemon.home().join("repo"), None));
        for post in captured_posts(major, "normal-multi-tool", &repo) {
            plugin_post(&plugin_daemon, &post);
        }
        let plugin_rows = stored(&plugin_daemon.shutdown_and_open_db());

        // The poller's view of the same run.
        let fixture = Fixture::load(major, "normal-multi-tool");
        let rig = Rig::start(&ddl_of(major), true, |_, _| {});
        rig.prime(1);
        insert_all(
            &rig.writer,
            &fixture,
            set_tables(major),
            now_ms() + SHIFT_AHEAD_MS,
            &rig.repo,
        );
        let polled = rig.expect(normal(major));

        let keyed = |rows: &[Row]| {
            let mut v: Vec<(String, String)> = rows
                .iter()
                .filter(|r| r.event_type.starts_with("TOOL_") || r.event_type == "PROMPT_SUBMIT")
                .map(|r| (r.event_type.clone(), r.event_id.clone()))
                .collect();
            v.sort();
            v
        };
        assert_eq!(keyed(&polled), keyed(&plugin_rows), "{major}");
        assert_eq!(keyed(&polled).len(), 5);
    }
}

#[test]
fn plugin_posts_and_db_rows_for_one_session_store_each_fact_once() {
    for major in ["v1", "v2"] {
        let fixture = Fixture::load(major, "normal-multi-tool");
        let rig = Rig::start(&ddl_of(major), true, |_, _| {});
        rig.prime(1);
        for post in captured_posts(major, "normal-multi-tool", &rig.repo) {
            std::thread::sleep(Duration::from_millis(15));
            plugin_post(&rig.daemon, &post);
        }
        // The same run is then written to the database; the plugin's span
        // covers it.
        insert_all(
            &rig.writer,
            &fixture,
            set_tables(major),
            now_ms() + SHIFT_AHEAD_MS,
            &rig.repo,
        );
        std::thread::sleep(GAP * 2);
        assert!(
            rig.events()
                .iter()
                .all(|r| r.attribution_source == "harness_plugin"),
            "{major}: the plugin span covers the rows"
        );
        let mut daemon = rig.daemon;
        let rows = stored(&daemon.shutdown_and_open_db());
        let facts = |ty: &str| rows.iter().filter(|r| r.event_type == ty).count();
        assert_eq!(facts("PROMPT_SUBMIT"), 1, "{major}");
        assert_eq!(facts("TOOL_PRE"), 2, "{major}");
        assert_eq!(facts("TOOL_POST"), 2, "{major}");
        assert_eq!(facts("SESSION_START"), 1, "{major}");
        assert!(has_no_duplicates(&rows), "{major}");
    }
}

#[test]
fn a_span_the_plugin_missed_is_filled_from_the_database() {
    let major = "v1";
    let fixture = Fixture::load(major, "normal-multi-tool");
    let mut rig = Rig::start(&ddl_of(major), true, |_, _| {});
    rig.prime(1);
    // The plugin reports the session's first turn, live.
    for post in captured_posts(major, "normal-multi-tool", &rig.repo) {
        std::thread::sleep(Duration::from_millis(15));
        plugin_post(&rig.daemon, &post);
    }
    let live = rig.expect(NORMAL_V1);
    assert!(
        live.iter()
            .all(|r| r.attribution_source == "harness_plugin")
    );

    // The daemon goes down; OpenCode runs on meanwhile (here the same
    // captured rows, stamped after the plugin's span ended).
    let path = rig.db_path.clone();
    rig.daemon.restart_in_place(|config| {
        fast(config);
        config.opencode_db = Some(path);
    });
    insert_all(
        &rig.writer,
        &fixture,
        set_tables(major),
        now_ms() + 60_000,
        &rig.repo,
    );
    let deadline = Instant::now() + WAIT;
    loop {
        let rows = rig.events();
        if rows
            .iter()
            .any(|r| r.attribution_source == "harness_db_poll")
        {
            assert!(has_no_duplicates(&rows));
            // The session start is stored once (the plugin's); the tools and
            // turn end after the gap come from the database.
            let count = |ty: &str| rows.iter().filter(|r| r.event_type == ty).count();
            assert_eq!(count("SESSION_START"), 1);
            assert_eq!(
                count("TOOL_PRE"),
                2,
                "same ids as the plugin's: stored once"
            );
            break;
        }
        assert!(Instant::now() < deadline, "the database filled nothing");
        rig.wake();
        std::thread::sleep(Duration::from_millis(100));
    }
}
