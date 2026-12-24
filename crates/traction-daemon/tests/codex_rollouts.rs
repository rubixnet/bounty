//! Seam A: the Codex rollout tailer through a real in-process daemon.
//! Rollouts are the real ones captured from `codex exec` in
//! `tests/data/codex/` (placeholders swapped for temp paths), written into a
//! temp `CODEX_HOME/sessions/YYYY/MM/DD/` under the test's fake home, and
//! the stored rows are read from SQLite.

mod common;

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::{TestDaemon, fixtures, path_str, poll_until};
use rusqlite::Connection;
use serde_json::Value;
use traction_daemon::DaemonConfig;

const WAIT: Duration = Duration::from_secs(30);

/// Frequent commits so rows appear while the daemon runs.
fn fast(config: &mut DaemonConfig) {
    config.writer.commit_interval = Duration::from_millis(50);
}

/// The captured rollout of `scenario`, placeholders replaced: `<REPO>` by
/// `repo`, the rest by folders under `home`. Returns its file name and lines.
fn rollout(scenario: &str, repo: &Path, home: &Path) -> (String, Vec<String>) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/codex")
        .join(scenario)
        .join("rollouts");
    let file = fs::read_dir(&folder)
        .expect("fixture rollouts")
        .map(|entry| entry.expect("entry").path())
        .find(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .expect("a rollout");
    let substitutions = [
        ("<REPO>", path_str(repo).to_owned()),
        ("<CODEX_HOME>", path_str(&home.join(".codex")).to_owned()),
        ("<HOME>", path_str(home).to_owned()),
        ("<TMP>", path_str(&home.join("tmp")).to_owned()),
        ("<HOST>", "host".to_owned()),
        ("<USER>", "user".to_owned()),
    ];
    let lines = fs::read_to_string(&file)
        .expect("fixture rollout")
        .lines()
        .map(|line| {
            let mut value: Value = serde_json::from_str(line).expect("fixture line is JSON");
            substitute(&mut value, &substitutions);
            value.to_string()
        })
        .collect();
    let name = file.file_name().unwrap().to_str().unwrap().to_owned();
    (name, lines)
}

fn substitute(value: &mut Value, substitutions: &[(&str, String)]) {
    match value {
        Value::String(text) => {
            for (placeholder, replacement) in substitutions {
                *text = text.replace(placeholder, replacement);
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| substitute(item, substitutions)),
        Value::Object(map) => map
            .values_mut()
            .for_each(|item| substitute(item, substitutions)),
        _ => {}
    }
}

/// `$CODEX_HOME/sessions/2026/12/02/`, created, under the fake home.
fn day_folder(home: &Path) -> PathBuf {
    // Built per component: a `/` inside `join` stays literal on Windows, and
    // the stored offset path is compared as a string.
    day_in(&home.join(".codex"))
}

fn day_in(codex_home: &Path) -> PathBuf {
    let dir = codex_home
        .join("sessions")
        .join("2026")
        .join("12")
        .join("02");
    fs::create_dir_all(&dir).expect("day folder");
    dir
}

fn append(path: &Path, bytes: &[u8]) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("open rollout");
    file.write_all(bytes).expect("append");
}

fn append_lines(path: &Path, lines: &[String]) {
    let mut bytes = Vec::new();
    for line in lines {
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
    }
    append(path, &bytes);
}

/// A stored event, as the tests compare it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stored {
    timestamp_ms: i64,
    harness_id: Option<String>,
    session_id: Option<String>,
    event_type: String,
    end_reason: Option<String>,
    cwd: Option<String>,
    project_id: Option<String>,
    model_id: Option<String>,
    network_class: String,
    attribution_source: String,
    prompt_char_len: Option<i64>,
    has_stacktrace: Option<bool>,
    tool_name: Option<String>,
    exit_code: Option<i64>,
}

/// Every stored non-mutation event, in timestamp order.
fn stored(db: &Connection) -> Vec<Stored> {
    let mut stmt = db
        .prepare(
            "SELECT timestamp_ms, harness_id, session_id, event_type, end_reason, cwd,
                    project_id, model_id, network_class, attribution_source,
                    prompt_char_len, has_stacktrace, tool_name, exit_code
             FROM traction_event WHERE event_type <> 'FILE_MUTATION'
             ORDER BY timestamp_ms, event_type <> 'SESSION_START', event_id",
        )
        .expect("prepare");
    stmt.query_map([], |row| {
        Ok(Stored {
            timestamp_ms: row.get(0)?,
            harness_id: row.get(1)?,
            session_id: row.get(2)?,
            event_type: row.get(3)?,
            end_reason: row.get(4)?,
            cwd: row.get(5)?,
            project_id: row.get(6)?,
            model_id: row.get(7)?,
            network_class: row.get(8)?,
            attribution_source: row.get(9)?,
            prompt_char_len: row.get(10)?,
            has_stacktrace: row.get(11)?,
            tool_name: row.get(12)?,
            exit_code: row.get(13)?,
        })
    })
    .expect("query")
    .map(|row| row.expect("row"))
    .collect()
}

/// `(event_type, end_reason or tool_name, exit_code)` per row.
type Shape = (String, Option<String>, Option<i64>);

fn shapes(rows: &[Stored]) -> Vec<Shape> {
    rows.iter()
        .map(|row| {
            let detail = row.end_reason.clone().or_else(|| row.tool_name.clone());
            (row.event_type.clone(), detail, row.exit_code)
        })
        .collect()
}

fn shape(event_type: &str, detail: Option<&str>, exit_code: Option<i64>) -> Shape {
    (event_type.to_owned(), detail.map(str::to_owned), exit_code)
}

/// Waits until the running daemon has stored exactly `count` events.
fn wait_for_events(daemon: &TestDaemon, count: usize) -> Vec<Stored> {
    let db = daemon.live_db();
    poll_until(WAIT, "tailed Codex events", || {
        let rows = stored(&db);
        assert!(rows.len() <= count, "more events than expected: {rows:#?}");
        (rows.len() == count).then_some(rows)
    })
}

/// A fixture repo (a real Git repo with a commit, and `sub/`) under the
/// fake home.
fn repo_under(home: &Path) -> PathBuf {
    let repo = fixtures::repo(&home.join("code/app"), None);
    fs::create_dir_all(repo.join("sub")).expect("sub folder");
    repo
}

fn normal_multi_tool() -> Vec<Shape> {
    vec![
        shape("SESSION_START", None, None),
        shape("PROMPT_SUBMIT", None, None),
        shape("TOOL_PRE", Some("exec"), None),
        shape("TOOL_POST", Some("exec"), None),
        shape("TURN_END", Some("completed"), None),
    ]
}

#[test]
fn a_codex_exec_session_is_fully_recorded() {
    let mut daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = repo_under(&home);
    let (name, lines) = rollout("normal-multi-tool", &repo, &home);

    append_lines(&day_folder(&home).join(name), &lines);

    let rows = wait_for_events(&daemon, 5);
    assert_eq!(shapes(&rows), normal_multi_tool());
    let repo_id = fixtures::git_id(&repo, None);
    for row in &rows {
        assert_eq!(row.harness_id.as_deref(), Some("codex-cli"), "{row:?}");
        assert_eq!(
            row.session_id.as_deref(),
            Some("01a232f6-5b64-7a33-bb63-685f99c9ea37")
        );
        assert_eq!(row.attribution_source, "harness_log", "{row:?}");
        assert_eq!(row.network_class, "cloud_api", "{row:?}");
        assert_eq!(row.cwd.as_deref(), Some(path_str(&repo)), "{row:?}");
        assert_eq!(row.project_id.as_deref(), Some(repo_id.as_str()), "{row:?}");
    }
    assert_eq!(rows[0].model_id.as_deref(), Some("gpt-5.6-luna"));
    // Every timestamp is its record's own: the session starts at the
    // `session_meta` record (2026-12-01T18:55:37.254Z).
    assert_eq!(rows[0].timestamp_ms, 1_796_151_337_254);
    let prompt = &rows[1];
    assert!(
        prompt.prompt_char_len.is_some_and(|len| len > 0),
        "{prompt:?}"
    );
    assert_eq!(prompt.has_stacktrace, Some(false));
    daemon.shutdown();
}

/// The prompts a scenario's manifest records, in turn order.
fn manifest_prompts(scenario: &str) -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/codex")
        .join(scenario)
        .join("manifest.json");
    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(path).expect("manifest")).expect("JSON");
    manifest["prompts"]
        .as_array()
        .expect("prompts")
        .iter()
        .map(|prompt| prompt.as_str().expect("prompt").to_owned())
        .collect()
}

/// The thread ID of a rollout's lines (its `session_meta`).
fn thread_of(lines: &[String]) -> String {
    let meta: Value = serde_json::from_str(&lines[0]).expect("JSON");
    assert_eq!(meta["type"], "session_meta");
    meta["payload"]["id"]
        .as_str()
        .expect("thread id")
        .to_owned()
}

#[test]
fn every_captured_scenario_maps_to_its_exact_event_sequence() {
    let mut daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = repo_under(&home);
    let day = day_folder(&home);
    let scenarios = [
        "tool-failure",
        "apply-patch",
        "interrupted-turn",
        "api-error",
        "cwd-change",
        "two-turns",
    ];
    let mut threads = Vec::new();
    for scenario in scenarios {
        let (name, lines) = rollout(scenario, &repo, &home);
        threads.push(thread_of(&lines));
        append_lines(&day.join(name), &lines);
    }

    let rows = wait_for_events(&daemon, 35);
    let of = |i: usize| -> Vec<Stored> {
        rows.iter()
            .filter(|row| row.session_id.as_deref() == Some(threads[i].as_str()))
            .cloned()
            .collect()
    };
    let turn = |tool: Option<(&str, Option<i64>)>, end: &str| {
        let mut shapes = vec![shape("PROMPT_SUBMIT", None, None)];
        if let Some((post, exit_code)) = tool {
            shapes.push(shape("TOOL_PRE", Some("exec"), None));
            shapes.push(shape(post, Some("exec"), exit_code));
        }
        shapes.push(match end {
            "STOP_FAILURE" => shape("STOP_FAILURE", None, None),
            reason => shape("TURN_END", Some(reason), None),
        });
        shapes
    };
    let start = || vec![shape("SESSION_START", None, None)];
    let expected: Vec<Vec<Shape>> = vec![
        // The model printed the `exec_command` result: exit code 1.
        [start(), turn(Some(("TOOL_FAIL", Some(1))), "completed")].concat(),
        [start(), turn(Some(("TOOL_POST", None)), "completed")].concat(),
        // Interrupted mid-command: the output is Codex's abort notice.
        [start(), turn(Some(("TOOL_POST", None)), "aborted")].concat(),
        // `task_complete` with an `error` (`model_not_found`).
        [start(), turn(None, "STOP_FAILURE")].concat(),
        [
            start(),
            turn(Some(("TOOL_POST", None)), "completed"),
            vec![
                shape("PROMPT_SUBMIT", None, None),
                shape("CWD_CHANGE", None, None),
            ],
            turn(Some(("TOOL_POST", None)), "completed")[1..].to_vec(),
        ]
        .concat(),
        [
            start(),
            turn(None, "completed"),
            turn(Some(("TOOL_POST", None)), "completed"),
        ]
        .concat(),
    ];
    for (i, scenario) in scenarios.iter().enumerate() {
        let rows = of(i);
        assert_eq!(shapes(&rows), expected[i], "{scenario}");
        for row in &rows {
            assert_eq!(row.harness_id.as_deref(), Some("codex-cli"), "{scenario}");
            assert_eq!(row.network_class, "cloud_api", "{scenario}");
        }
        // Each prompt's length is the typed prompt's, not the injected
        // context's.
        let lens: Vec<Option<i64>> = rows
            .iter()
            .filter(|row| row.event_type == "PROMPT_SUBMIT")
            .map(|row| row.prompt_char_len)
            .collect();
        let typed: Vec<Option<i64>> = manifest_prompts(scenario)
            .iter()
            .map(|prompt| Some(i64::try_from(prompt.chars().count()).unwrap()))
            .collect();
        assert_eq!(lens, typed, "{scenario}");
    }
    let api_error = of(3);
    assert_eq!(
        api_error[0].model_id.as_deref(),
        Some("traction-no-such-model")
    );

    // The second `cwd-change` turn ran from `<repo>/sub`: the rollout's own
    // text, stored verbatim (the fixture writes `/` on every OS).
    let sub = format!("{}/sub", path_str(&repo));
    let cwd_rows = of(4);
    let change = cwd_rows
        .iter()
        .position(|row| row.event_type == "CWD_CHANGE")
        .expect("a CWD_CHANGE");
    assert_eq!(cwd_rows[change].cwd.as_deref(), Some(sub.as_str()));
    for row in &cwd_rows[..change - 1] {
        assert_eq!(row.cwd.as_deref(), Some(path_str(&repo)), "{row:?}");
    }
    for row in &cwd_rows[change - 1..] {
        assert_eq!(row.cwd.as_deref(), Some(sub.as_str()), "{row:?}");
    }
    let repo_id = fixtures::git_id(&repo, None);
    assert!(
        cwd_rows
            .iter()
            .all(|row| row.project_id.as_deref() == Some(repo_id.as_str()))
    );
    daemon.shutdown();
}

/// The stored `(path, offset)` rows of the Codex tailer.
fn codex_offsets(db: &Connection) -> Vec<(String, i64)> {
    db.prepare(
        "SELECT path, \"offset\" FROM transcript_offset WHERE harness_id = 'codex-cli'
         ORDER BY path",
    )
    .and_then(|mut stmt| {
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
    })
    .expect("offsets")
}

/// Waits until the Codex tailer has committed `offset` for `path`.
fn wait_for_offset(db: &Connection, path: &Path, offset: u64) {
    let offset = i64::try_from(offset).unwrap();
    poll_until(WAIT, "the Codex tailer's offset", || {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM transcript_offset WHERE path = ?1 AND \"offset\" = ?2)",
            (path_str(path), offset),
            |row| row.get::<_, bool>(0),
        )
        .ok()
        .filter(|complete| *complete)
    });
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).expect("rollout").len()
}

/// The index of the first line whose payload `type` is `payload_type`.
fn index_of(lines: &[String], payload_type: &str) -> usize {
    lines
        .iter()
        .position(|line| {
            let value: Value = serde_json::from_str(line).expect("JSON");
            value["payload"]["type"] == payload_type
        })
        .unwrap_or_else(|| panic!("a {payload_type} line"))
}

/// `lines` with their `session_meta` edited by `edit` (a new thread ID
/// keeps edited copies apart from the original).
fn edited_meta(lines: &[String], thread: &str, edit: impl Fn(&mut Value)) -> Vec<String> {
    let mut lines = lines.to_vec();
    let mut meta: Value = serde_json::from_str(&lines[0]).expect("JSON");
    meta["payload"]["id"] = Value::String(thread.to_owned());
    meta["payload"]["session_id"] = Value::String(thread.to_owned());
    edit(&mut meta);
    lines[0] = meta.to_string();
    lines
}

fn sessions_of(rows: &[Stored], thread: &str) -> Vec<Stored> {
    rows.iter()
        .filter(|row| row.session_id.as_deref() == Some(thread))
        .cloned()
        .collect()
}

#[test]
fn a_restart_resumes_from_saved_offsets_with_nothing_lost_or_duplicated() {
    let mut daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = repo_under(&home);
    let (name, lines) = rollout("normal-multi-tool", &repo, &home);
    let path = day_folder(&home).join(name);
    // Up to the open tool call: its output comes while the daemon is down.
    let split = index_of(&lines, "custom_tool_call") + 1;
    append_lines(&path, &lines[..split]);
    wait_for_events(&daemon, 3);

    daemon.shutdown();
    append_lines(&path, &lines[split..]);
    let daemon = daemon.restart_with(fast);

    let rows = wait_for_events(&daemon, 5);
    assert_eq!(shapes(&rows), normal_multi_tool());
    wait_for_offset(&daemon.live_db(), &path, file_len(&path));
    // A later restart reads nothing again.
    let mut daemon = daemon.restart_with(fast);
    std::thread::sleep(Duration::from_millis(500));
    let db = daemon.shutdown_and_open_db();
    assert_eq!(shapes(&stored(&db)), normal_multi_tool());
    assert_eq!(
        codex_offsets(&db),
        vec![(
            path_str(&path).to_owned(),
            i64::try_from(file_len(&path)).unwrap()
        )]
    );
}

#[test]
fn a_held_task_started_survives_a_restart_neither_lost_nor_duplicated() {
    let mut daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = repo_under(&home);
    let (name, lines) = rollout("normal-multi-tool", &repo, &home);
    let path = day_folder(&home).join(name);
    // `session_meta` and `task_started`: the prompt is not written yet.
    let split = index_of(&lines, "task_started") + 1;
    append_lines(&path, &lines[..split]);
    // The saved offset stops before the held `task_started` line.
    let meta_len = u64::try_from(lines[0].len() + 1).unwrap();
    wait_for_offset(&daemon.live_db(), &path, meta_len);
    assert_eq!(stored(&daemon.live_db()), vec![]);

    daemon.shutdown();
    append_lines(&path, &lines[split..]);
    let daemon = daemon.restart_with(fast);

    let rows = wait_for_events(&daemon, 5);
    assert_eq!(shapes(&rows), normal_multi_tool());
    assert!(rows[1].prompt_char_len.is_some(), "the prompt's metrics");
    let mut daemon = daemon;
    daemon.shutdown();
}

#[test]
fn rereads_and_a_reverts_replayed_history_add_no_rows() {
    let mut daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = repo_under(&home);
    let day = day_folder(&home);
    let (name, lines) = rollout("two-turns", &repo, &home);
    let path = day.join(&name);
    append_lines(&path, &lines);
    wait_for_events(&daemon, 7);

    // A new file (new identity) renamed over the old one: read from 0.
    let replacement = day.join("replacement.tmp");
    append_lines(&replacement, &lines);
    fs::rename(&replacement, &path).expect("replace rollout");
    // `thread/revert`: a new `<name>_<rollout_id>.jsonl` replaying history.
    let revert = day.join(name.replace(".jsonl", "_01a23300-0000-7000-8000-000000000001.jsonl"));
    append_lines(&revert, &lines);
    wait_for_offset(&daemon.live_db(), &revert, file_len(&revert));
    wait_for_offset(&daemon.live_db(), &path, file_len(&path));

    let db = daemon.shutdown_and_open_db();
    assert_eq!(stored(&db).len(), 7);
}

#[test]
fn the_first_ever_start_begins_at_the_end_of_existing_rollouts() {
    let fixture = std::sync::Mutex::new(None);
    let mut daemon = TestDaemon::start_with(|config| {
        fast(config);
        let home = config.home_dir.clone().expect("fake home");
        let repo = repo_under(&home);
        let (name, lines) = rollout("two-turns", &repo, &home);
        let path = day_folder(&home).join(name);
        // The first turn happened before Traction was installed.
        let split = index_of(&lines, "task_complete") + 1;
        append_lines(&path, &lines[..split]);
        *fixture.lock().unwrap() = Some((path, lines, split));
    });
    let (path, lines, split) = fixture.into_inner().unwrap().expect("fixture");

    append_lines(&path, &lines[split..]);

    // Only the second turn, announced by its session's start.
    let rows = wait_for_events(&daemon, 5);
    let expected = [
        shape("SESSION_START", None, None),
        shape("PROMPT_SUBMIT", None, None),
        shape("TOOL_PRE", Some("exec"), None),
        shape("TOOL_POST", Some("exec"), None),
        shape("TURN_END", Some("completed"), None),
    ];
    assert_eq!(shapes(&rows), expected);
    daemon.shutdown();
}

#[test]
fn codexs_first_start_skips_existing_rollouts_on_a_daemon_whose_claude_tailer_started_earlier() {
    // A daemon that ran before the Codex tailer existed: Claude's first
    // start is recorded, Codex's is not.
    let mut daemon = TestDaemon::start_with(|config| {
        fast(config);
        config.codex_home = None;
    });
    let home = daemon.home();
    let repo = repo_under(&home);
    daemon.shutdown();
    let (name, lines) = rollout("two-turns", &repo, &home);
    let path = day_folder(&home).join(name);
    let split = index_of(&lines, "task_complete") + 1;
    append_lines(&path, &lines[..split]);

    let daemon = daemon.restart_with(fast);
    append_lines(&path, &lines[split..]);

    let rows = wait_for_events(&daemon, 5);
    assert_eq!(rows[1].event_type, "PROMPT_SUBMIT");
    assert_eq!(
        rows.iter()
            .filter(|r| r.event_type == "PROMPT_SUBMIT")
            .count(),
        1
    );
    let mut daemon = daemon;
    daemon.shutdown();
}

#[test]
fn a_rollout_recompressed_to_zst_drops_its_offset_without_a_reread() {
    let daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = repo_under(&home);
    let (name, lines) = rollout("normal-multi-tool", &repo, &home);
    let path = day_folder(&home).join(&name);
    append_lines(&path, &lines);
    wait_for_events(&daemon, 5);
    let db = daemon.live_db();
    wait_for_offset(&db, &path, file_len(&path));

    // Codex writes `<name>.zst` and removes the `.jsonl`.
    let zst = path.with_file_name(format!("{name}.zst"));
    fs::write(&zst, b"(zstd frames)").expect("zst");
    fs::remove_file(&path).expect("remove rollout");
    poll_until(WAIT, "the vanished rollout's offset row to go", || {
        codex_offsets(&db).is_empty().then_some(())
    });

    let mut daemon = daemon.restart_with(fast);
    std::thread::sleep(Duration::from_millis(500));
    let db = daemon.shutdown_and_open_db();
    assert_eq!(shapes(&stored(&db)), normal_multi_tool());
    assert_eq!(codex_offsets(&db), vec![]);
}

#[test]
fn partial_lines_wait_and_malformed_or_oversized_lines_are_skipped() {
    let mut daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = repo_under(&home);
    let (name, mut lines) = rollout("normal-multi-tool", &repo, &home);
    let path = day_folder(&home).join(name);
    let prompt = index_of(&lines, "custom_tool_call");
    lines.insert(
        prompt,
        "{\"type\": \"response_item\", \"payload\": tru".to_owned(),
    );
    lines.insert(
        prompt,
        "{\"type\": \"event_msg\", \"timestamp\": 7, \"payload\": {\"type\": \"task_complete\"}}"
            .to_owned(),
    );
    lines.insert(prompt, "[1, 2]".to_owned());
    lines.insert(prompt, String::new());
    // Longer than MAX_LINE_BYTES (8 MiB): skipped without being buffered.
    lines.insert(
        prompt,
        format!(
            "{{\"type\": \"response_item\", \"payload\": {{\"type\": \"message\", \"text\": \"{}\"}}}}",
            "x".repeat(9 * 1024 * 1024)
        ),
    );
    // The tool call, after the five lines inserted before it.
    let call = prompt + 5;

    append_lines(&path, &lines[..call]);
    let (head, tail) = lines[call].split_at(lines[call].len() / 2);
    append(&path, head.as_bytes());
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        shapes(&stored(&daemon.live_db())).len(),
        2,
        "a partial line was read"
    );

    append(&path, format!("{tail}\n").as_bytes());
    append_lines(&path, &lines[call + 1..]);
    let rows = wait_for_events(&daemon, 5);
    assert_eq!(shapes(&rows), normal_multi_tool());
    daemon.shutdown();
}

#[test]
fn subagent_and_guardian_rollouts_store_nothing() {
    let mut daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = repo_under(&home);
    let day = day_folder(&home);
    let (name, lines) = rollout("normal-multi-tool", &repo, &home);
    let subagents = [
        serde_json::json!({"subagent": "guardian"}),
        serde_json::json!({"subagent": {"other": "guardian"}}),
        serde_json::json!({"subagent": {"thread_spawn": {"parent_thread_id": "p", "depth": 1}}}),
        serde_json::json!({"subagent": "review"}),
    ];
    let mut files = Vec::new();
    for (i, source) in subagents.iter().enumerate() {
        let thread = format!("01a23300-0000-7000-8000-00000000010{i}");
        let copy = edited_meta(&lines, &thread, |meta| {
            meta["payload"]["source"] = source.clone()
        });
        let path = day.join(format!("rollout-2026-12-02T00-00-0{i}-{thread}.jsonl"));
        append_lines(&path, &copy);
        files.push(path);
    }
    append_lines(&day.join(&name), &lines);

    let rows = wait_for_events(&daemon, 5);
    let db = daemon.live_db();
    for path in &files {
        wait_for_offset(&db, path, file_len(path));
    }
    assert_eq!(stored(&db), rows);
    daemon.shutdown();
}

#[test]
fn originators_pick_the_harness_and_local_providers_are_local_models() {
    let mut daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = repo_under(&home);
    let day = day_folder(&home);
    let (_, lines) = rollout("api-error", &repo, &home);
    let cases = [
        ("Codex Desktop", "openai", "codex-desktop", "cloud_api"),
        ("codex_desktop", "openai", "codex-desktop", "cloud_api"),
        ("codex_work_desktop", "openai", "codex-desktop", "cloud_api"),
        ("codex_cli_rs", "openai", "codex-cli", "cloud_api"),
        ("T3 Code", "openai", "codex-cli", "cloud_api"),
        ("some_future_client", "openai", "codex-cli", "cloud_api"),
        ("codex_exec", "ollama", "codex-cli", "local_model"),
        ("codex_exec", "lmstudio", "codex-cli", "local_model"),
        ("codex_exec", "my-localhost-proxy", "codex-cli", "cloud_api"),
    ];
    for (i, (originator, provider, _, _)) in cases.iter().enumerate() {
        let thread = format!("01a23300-0000-7000-8000-00000000020{i}");
        let copy = edited_meta(&lines, &thread, |meta| {
            meta["payload"]["originator"] = Value::from(*originator);
            meta["payload"]["model_provider"] = Value::from(*provider);
        });
        append_lines(
            &day.join(format!("rollout-2026-12-02T00-00-1{i}-{thread}.jsonl")),
            &copy,
        );
    }

    let rows = wait_for_events(&daemon, 3 * cases.len());
    for (i, (originator, provider, harness, network)) in cases.iter().enumerate() {
        let thread = format!("01a23300-0000-7000-8000-00000000020{i}");
        let session = sessions_of(&rows, &thread);
        assert_eq!(session.len(), 3, "{originator}/{provider}");
        for row in &session {
            assert_eq!(row.harness_id.as_deref(), Some(*harness), "{originator}");
            assert_eq!(row.network_class, *network, "{provider}");
        }
    }
    daemon.shutdown();
}

#[test]
fn t3_capture_routes_to_the_canonical_project_and_retries_without_merging_sessions() {
    let mut daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = repo_under(&home);
    let worktree = fixtures::worktree(&repo, &home.join("code/linked"), "t3-fixture");
    let project = fixtures::git_id(&repo, None);
    let day = day_folder(&home);
    let (name, lines) = rollout("t3-linked-worktree", &worktree, &home);
    let path = day.join(name);
    let thread = "01a27ce8-64bb-7000-8000-000000000025";
    let split = lines.len() - 1;
    append_lines(&path, &lines[..split]);
    let live = wait_for_events(&daemon, 2);
    assert!(
        live.iter()
            .all(|row| row.project_id.as_deref() == Some(&project))
    );
    wait_for_offset(&daemon.live_db(), &path, file_len(&path));

    // Completion after the daemon stops is replayed into the existing native
    // session. The same-repo direct invocation keeps its own session.
    daemon.shutdown();
    append_lines(&path, &lines[split..]);
    let (name, lines) = rollout("normal-multi-tool", &repo, &home);
    append_lines(&day.join(name), &lines);
    let daemon = daemon.restart_with(fast);
    wait_for_events(&daemon, 8);
    wait_for_offset(&daemon.live_db(), &path, file_len(&path));
    let mut daemon = daemon.restart_with(fast);
    let db = daemon.shutdown_and_open_db();
    let rows = stored(&db);
    assert_eq!(rows.len(), 8);
    assert!(
        rows.iter()
            .all(|row| row.project_id.as_deref() == Some(&project))
    );
    assert_eq!(
        shapes(&sessions_of(&rows, thread)),
        vec![
            shape("SESSION_START", None, None),
            shape("PROMPT_SUBMIT", None, None),
            shape("TURN_END", Some("completed"), None),
        ]
    );
    assert_eq!(
        sessions_of(&rows, "01a232f6-5b64-7a33-bb63-685f99c9ea37").len(),
        5
    );
    let attributed: i64 = db
        .query_row(
            "SELECT count(*) FROM traction_event WHERE parent_orchestrator_id LIKE 't3:%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(attributed, 0, "replay has no live process evidence");
    assert_eq!(
        common::sentinel_hits_in_tables(&db, "TRACTION-CANARY-t3-linked-worktree"),
        0
    );
}

#[test]
fn codex_and_t3_sqlite_canaries_are_outside_the_rollout_reader() {
    let mut daemon = TestDaemon::start_with(fast);
    daemon.shutdown();
    let home = daemon.home();
    let repo = repo_under(&home);
    let day = day_folder(&home);
    let planted = [
        home.join(".codex").join("state_5.sqlite"),
        home.join(".codex").join("sessions").join("state_5.sqlite"),
        day.join("rollout-2026-12-02T00-00-00-x.sqlite"),
        day.join("rollout-2026-12-02T00-00-00-x.sqlite-wal"),
        home.join("statev2.sqlite"),
    ];
    for path in &planted {
        fs::write(path, b"SQLite format 3\0").expect("planted file");
        // On macOS, an unexpected open should fail without exposing the file.
        // On Linux, use readable canaries so inotify reports any actual open.
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o000)).expect("chmod");
        }
    }
    #[cfg(target_os = "linux")]
    let (mut watcher, opens, barrier) = {
        use notify::{Config, EventKindMask, INotifyWatcher, RecursiveMode, Watcher};
        let barrier = home.join("open-watch-control");
        fs::write(&barrier, b"control").unwrap();
        let (send, opens) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
        let config = Config::default().with_event_kinds(EventKindMask::ACCESS_OPEN);
        let mut watcher = INotifyWatcher::new(send, config).unwrap();
        for path in planted.iter().chain(std::iter::once(&barrier)) {
            watcher.watch(path, RecursiveMode::NonRecursive).unwrap();
        }
        (watcher, opens, barrier)
    };
    let mut daemon = daemon.restart_with(fast);
    let (name, lines) = rollout("normal-multi-tool", &repo, &home);
    let path = day.join(name);
    append_lines(&path, &lines);

    wait_for_events(&daemon, 5);
    let db = daemon.live_db();
    wait_for_offset(&db, &path, file_len(&path));
    assert_eq!(
        codex_offsets(&db),
        vec![(
            path_str(&path).to_owned(),
            i64::try_from(file_len(&path)).unwrap()
        )]
    );
    daemon.shutdown();
    #[cfg(target_os = "linux")]
    {
        use notify::Watcher;
        fs::File::open(&barrier).unwrap();
        let event = opens.recv_timeout(WAIT).unwrap().unwrap();
        assert_eq!(event.paths, vec![barrier], "a database canary was opened");
        for path in &planted {
            watcher.unwatch(path).unwrap();
        }
    }
    #[cfg(target_os = "macos")]
    for path in &planted {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    for path in planted {
        assert_eq!(fs::read(path).unwrap(), b"SQLite format 3\0");
    }
}

/// Codex may rename and delete a rollout while the daemon reads it; on
/// Windows that needs `FILE_SHARE_DELETE` on every daemon handle.
#[test]
fn codex_can_rename_and_delete_rollouts_while_they_are_tailed() {
    let mut daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = repo_under(&home);
    let day = day_folder(&home);
    let (_, lines) = rollout("normal-multi-tool", &repo, &home);
    for i in 0..40 {
        let path = day.join(format!("rollout-2026-12-02T01-00-00-churn-{i:02}.jsonl"));
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .expect("open rollout");
        for line in &lines {
            file.write_all(line.as_bytes()).expect("append");
            file.write_all(b"\n").expect("append");
            file.flush().expect("flush");
        }
        drop(file);
        let moved = path.with_file_name(format!("rollout-2026-12-02T01-00-00-moved-{i:02}.jsonl"));
        fs::rename(&path, &moved).expect("Codex renames a tailed rollout");
        fs::remove_file(&moved).expect("Codex deletes a tailed rollout");
    }
    // The tailer is still alive and reading.
    let (name, lines) = rollout("api-error", &repo, &home);
    append_lines(&day.join(name), &lines);
    let thread = thread_of(&lines);
    let db = daemon.live_db();
    poll_until(WAIT, "the api-error session", || {
        (sessions_of(&stored(&db), &thread).len() == 3).then_some(())
    });
    daemon.shutdown();
}

#[test]
fn an_exec_command_exit_code_line_fails_and_an_output_without_a_call_is_nothing() {
    let mut daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = repo_under(&home);
    let (name, mut lines) = rollout("normal-multi-tool", &repo, &home);
    // The direct (non-code-mode) shape Codex Desktop writes.
    let call = index_of(&lines, "custom_tool_call");
    let mut record: Value = serde_json::from_str(&lines[call]).expect("JSON");
    let call_id = record["payload"]["call_id"].clone();
    record["payload"] = serde_json::json!({
        "type": "function_call", "name": "exec_command",
        "arguments": "{\"cmd\":\"ls missing\"}", "call_id": call_id,
    });
    lines[call] = record.to_string();
    let output = index_of(&lines, "custom_tool_call_output");
    let mut record: Value = serde_json::from_str(&lines[output]).expect("JSON");
    record["payload"] = serde_json::json!({
        "type": "function_call_output", "call_id": call_id,
        "output": "Chunk ID: 0f1e2d\nWall time: 0.0 seconds\nProcess exited with code 2\n\
                   Original token count: 9\nOutput:\nls: missing: No such file or directory\n",
    });
    lines[output] = record.to_string();
    // An output with no `call_id` (seen in Codex Desktop rollouts).
    let mut orphan = record.clone();
    orphan["payload"] = serde_json::json!({
        "type": "function_call_output", "name": "exec_command", "output": "Exit code: 1",
    });
    lines.insert(output + 1, orphan.to_string());
    append_lines(&day_folder(&home).join(name), &lines);

    let rows = wait_for_events(&daemon, 5);
    assert_eq!(
        shapes(&rows),
        vec![
            shape("SESSION_START", None, None),
            shape("PROMPT_SUBMIT", None, None),
            shape("TOOL_PRE", Some("exec_command"), None),
            shape("TOOL_FAIL", Some("exec_command"), Some(2)),
            shape("TURN_END", Some("completed"), None),
        ]
    );
    daemon.shutdown();
}

#[test]
fn a_turn_with_no_typed_prompt_still_submits_with_null_metrics() {
    let mut daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = repo_under(&home);
    let (name, lines) = rollout("normal-multi-tool", &repo, &home);
    // Drop the typed prompt: only injected context remains before the
    // first tool call.
    let lines: Vec<String> = lines
        .into_iter()
        .filter(|line| !line.contains("TRACTION-CANARY-normal-multi-tool.\"}]"))
        .filter(|line| {
            let value: Value = serde_json::from_str(line).expect("JSON");
            !(value["payload"]["role"] == "user"
                && value["payload"]["content"][0]["text"]
                    .as_str()
                    .is_some_and(|text| text.starts_with("Run the shell command")))
        })
        .collect();
    append_lines(&day_folder(&home).join(name), &lines);

    let rows = wait_for_events(&daemon, 5);
    assert_eq!(shapes(&rows), normal_multi_tool());
    assert_eq!(rows[1].prompt_char_len, None);
    assert_eq!(rows[1].has_stacktrace, None);
    daemon.shutdown();
}

#[test]
fn no_rollout_text_reaches_sqlite_or_the_data_folder() {
    let mut daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = repo_under(&home);
    let day = day_folder(&home);
    let mut total = 0;
    for (scenario, count) in [
        ("normal-multi-tool", 5),
        ("tool-failure", 5),
        ("apply-patch", 5),
        ("interrupted-turn", 5),
        ("api-error", 3),
        ("cwd-change", 10),
        ("two-turns", 7),
    ] {
        let (name, lines) = rollout(scenario, &repo, &home);
        append_lines(&day.join(name), &lines);
        total += count;
    }
    // A prompt with a pasted screenshot (an edited copy: no fixture has one).
    let image = "data:image/png;base64,QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVo=";
    let (_, lines) = rollout("api-error", &repo, &home);
    let mut lines = edited_meta(&lines, "01a23300-0000-7000-8000-000000000300", |_| {});
    let prompt = lines
        .iter()
        .rposition(|line| line.contains("\"role\":\"user\""))
        .expect("the typed prompt");
    let mut record: Value = serde_json::from_str(&lines[prompt]).expect("JSON");
    record["payload"]["content"]
        .as_array_mut()
        .expect("content")
        .push(serde_json::json!({"type": "input_image", "image_url": image}));
    lines[prompt] = record.to_string();
    append_lines(
        &day.join("rollout-2026-12-02T02-00-00-01a23300-0000-7000-8000-000000000300.jsonl"),
        &lines,
    );
    total += 3;
    wait_for_events(&daemon, total);

    let db = daemon.shutdown_and_open_db();
    for needle in [
        "TRACTION-CANARY",
        "Script completed",
        "environment_context",
        "README.md",
        "QUJDREVGR0hJSktM",
    ] {
        assert_eq!(
            common::sentinel_hits_in_tables(&db, needle),
            0,
            "{needle:?} reached SQLite"
        );
    }
    drop(db);
    common::assert_no_file_contains(daemon.data_dir(), "TRACTION-CANARY");
    common::assert_no_file_contains(daemon.data_dir(), "QUJDREVGR0hJSktM");
}

// ------------------------------------------------------------ attribution

fn now_ms() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

/// `ms` as an RFC 3339 UTC timestamp, the way Codex writes them.
fn rfc3339(ms: u64) -> String {
    let secs = ms / 1000;
    let days = i64::try_from(secs / 86_400).unwrap();
    let rem = secs % 86_400;
    // Civil date from days since 1970-01-01 (H. Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        ms % 1000
    )
}

/// `lines` with every record stamped at `ms`.
fn stamped(lines: &[String], ms: u64) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            let mut value: Value = serde_json::from_str(line).expect("JSON");
            value["timestamp"] = Value::String(rfc3339(ms));
            value.to_string()
        })
        .collect()
}

fn register(daemon: &TestDaemon, root: &Path) -> String {
    let response = daemon.caller().register_project(root);
    assert_eq!(response.status, 200, "{}", response.body);
    // Let the new watch settle before the first edit.
    std::thread::sleep(Duration::from_millis(500));
    serde_json::from_str::<Value>(&response.body).unwrap()["project_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Sleeps until the wall clock is past a window close at `ts_ms` plus its
/// grace, by a safe margin.
fn wait_past(ts_ms: u64) {
    let grace = u64::try_from(traction_daemon::WINDOW_CLOSE_GRACE.as_millis()).unwrap();
    let target = ts_ms + grace + 300;
    let now = now_ms();
    if now < target {
        std::thread::sleep(Duration::from_millis(target - now));
    }
}

#[test]
fn edits_during_a_codex_turn_are_its_own_and_edits_after_it_are_manual() {
    let mut daemon = TestDaemon::start_with(common::fast_watcher);
    let home = daemon.home();
    let repo = repo_under(&home);
    let project = register(&daemon, &repo);
    let (name, lines) = rollout("normal-multi-tool", &repo, &home);
    let thread = thread_of(&lines);
    let path = day_folder(&home).join(name);
    let output = index_of(&lines, "custom_tool_call_output");

    // The turn is open (prompt and tool call) when Codex edits a file.
    append_lines(&path, &stamped(&lines[..output], now_ms()));
    fs::write(repo.join("by-codex.txt"), "written by the agent").unwrap();
    let end = now_ms();
    append_lines(&path, &stamped(&lines[output..], end));
    let rows = daemon.wait_for_mutations(1);
    assert_eq!(
        rows[0].harness_id.as_deref(),
        Some("codex-cli"),
        "{:?}",
        rows[0]
    );
    assert_eq!(rows[0].session_id.as_deref(), Some(thread.as_str()));
    assert_eq!(rows[0].project_id.as_deref(), Some(project.as_str()));

    // After TURN_END plus its grace: the user's own edit.
    wait_past(end);
    fs::write(repo.join("by-hand.txt"), "typed by the user").unwrap();
    let rows = daemon.wait_for_mutations(2);
    assert_eq!(rows[1].harness_id, None, "{:?}", rows[1]);
    assert_eq!(rows[1].network_class, "manual");
    daemon.shutdown();
}

#[test]
fn a_codex_turn_left_open_past_the_stale_timeout_stops_claiming_edits() {
    let mut daemon = TestDaemon::start_with(|config| {
        common::fast_watcher(config);
        config.watcher.stale_turn_timeout = Duration::from_secs(3);
    });
    let home = daemon.home();
    let repo = repo_under(&home);
    register(&daemon, &repo);
    let (name, lines) = rollout("normal-multi-tool", &repo, &home);
    let path = day_folder(&home).join(name);
    // A turn that opened 5 s ago and never ended (Codex was killed).
    let output = index_of(&lines, "custom_tool_call_output");
    append_lines(&path, &stamped(&lines[..output], now_ms() - 5000));
    wait_for_events(&daemon, 3);

    fs::write(repo.join("by-hand.txt"), "typed by the user").unwrap();
    let rows = daemon.wait_for_mutations(1);
    assert_eq!(rows[0].harness_id, None, "{:?}", rows[0]);
    daemon.shutdown();
}

#[test]
fn additional_homes_enroll_independently_and_resume_after_reordering() {
    let tmp = tempfile::tempdir().unwrap();
    let tmp = common::canonical(tmp.path());
    let roots: Vec<_> = (0..4)
        .map(|i| tmp.join(format!("Codex home {i}")))
        .collect();
    let (name, lines) = rollout("normal-multi-tool", &tmp, &tmp);
    for root in &roots {
        append_lines(
            &day_in(root).join("rollout-preexisting.jsonl"),
            &stamped(&lines, 1),
        );
    }
    let unavailable = tmp.join("unavailable");
    let mut daemon = TestDaemon::start_with(|config| {
        fast(config);
        config.codex_extra_homes = roots
            .iter()
            .cloned()
            .chain([
                roots[0].join("."),
                roots[1].join("sessions/2026"),
                unavailable.clone(),
            ])
            .collect();
    });
    let report = || {
        let reply = daemon.caller().request("GET", "/v1/internal/doctor").send();
        assert_eq!(reply.status, 200);
        assert!(!reply.body.contains(path_str(&tmp)));
        serde_json::from_str::<Value>(&reply.body).unwrap()
    };
    let health = report();
    let health = health["codex_sources"].as_array().unwrap();
    assert_eq!(health.len(), 8);
    assert_eq!(health[1]["evidence"], "no_evidence_yet");
    assert_eq!(health[5]["discovery"], "duplicate");
    assert_eq!(health[6]["discovery"], "duplicate");
    assert_eq!(health[7]["evidence"], "pending");
    assert_ne!(health[7]["watch"], "ready");

    let live = stamped(&lines, now_ms() + 10);
    let paths: Vec<_> = roots.iter().map(|root| day_in(root).join(&name)).collect();
    for path in &paths[..3] {
        append_lines(path, &live);
    }
    let partial = &paths[3];
    let split = index_of(&live, "task_started");
    append_lines(partial, &live[..split]);
    let fragment = live[split].len() / 2;
    append(partial, &live[split].as_bytes()[..fragment]);
    let rows = wait_for_events(&daemon, 15);
    let sessions = rows
        .iter()
        .filter(|row| row.event_type == "SESSION_START")
        .map(|row| row.session_id.as_ref().unwrap())
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(
        sessions.len(),
        3,
        "same native thread ID remains independent per home"
    );
    assert!(rows.iter().all(|row| row.timestamp_ms > 1));
    assert_eq!(report()["codex_sources"][1]["evidence"], "processed");
    assert_eq!(report()["codex_sources"][4]["evidence"], "no_evidence_yet");

    daemon.shutdown();
    append(partial, &live[split].as_bytes()[fragment..]);
    append(partial, b"\n");
    append_lines(partial, &live[split + 1..]);
    let mut daemon = daemon.restart_with(|config| {
        fast(config);
        config.codex_extra_homes = roots.iter().rev().cloned().collect();
    });
    wait_for_events(&daemon, 20);

    let replay = paths[0].with_file_name("rollout-replay.jsonl");
    append_lines(&replay, &live);
    wait_for_offset(&daemon.live_db(), &replay, file_len(&replay));
    let historical = paths[1].with_file_name("rollout-historical-copy.jsonl");
    append_lines(&historical, &stamped(&lines, 1));
    wait_for_offset(&daemon.live_db(), &historical, file_len(&historical));
    assert_eq!(stored(&daemon.shutdown_and_open_db()).len(), 20);
}

#[cfg(unix)]
#[test]
fn symlinks_and_rollouts_outside_dated_folders_are_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let dir = common::canonical(dir.path());
    let root = dir.join("source");
    let day = day_in(&root);
    let redirect = dir.join("redirect");
    std::os::unix::fs::symlink(&root, &redirect).unwrap();
    let mut daemon = TestDaemon::start_with(|config| {
        fast(config);
        config.codex_extra_homes = vec![redirect.clone(), root.clone()];
    });
    let (name, lines) = rollout("normal-multi-tool", &dir, &dir);
    let lines = stamped(&lines, now_ms() + 10);
    append_lines(&root.join("sessions").join(&name), &lines);
    let victim = dir.join("private.jsonl");
    append_lines(&victim, &lines);
    std::os::unix::fs::symlink(&victim, day.join("rollout-redirect.jsonl")).unwrap();
    fs::hard_link(&victim, day.join("rollout-hardlink.jsonl")).unwrap();
    append_lines(&day.join(name), &lines);
    wait_for_events(&daemon, 5);
    let result = daemon.caller().request("GET", "/v1/internal/doctor").send();
    let report: Value = serde_json::from_str(&result.body).unwrap();
    assert_eq!(report["codex_sources"][1]["discovery"], "unsafe");
    assert_eq!(report["codex_sources"][2]["watch"], "ready");
    let db = daemon.shutdown_and_open_db();
    let offsets: i64 = db
        .query_row("SELECT count(*) FROM transcript_offset", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(offsets, 1);
}

#[test]
fn a_legacy_primary_resumes_after_schema_upgrade_and_offline_root_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let dir = common::canonical(dir.path());
    let extra = dir.join("Codex extra");
    let mut daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = repo_under(&home);
    let (name, lines) = rollout("two-turns", &repo, &home);
    let primary = day_folder(&home).join(name);
    let split = lines
        .iter()
        .rposition(|line| {
            serde_json::from_str::<Value>(line).unwrap()["payload"]["type"] == "task_started"
        })
        .unwrap();
    append_lines(&primary, &lines[..split]);
    let before = wait_for_events(&daemon, 3);
    daemon.shutdown();
    // Reproduce the schema shipped before the primary binding existed,
    // leaving the actual event and offset rows in place.
    {
        let db = Connection::open(daemon.data_dir().join(traction_daemon::DB_FILE)).unwrap();
        db.execute_batch("DROP TABLE codex_primary_source; PRAGMA user_version = 20;")
            .unwrap();
    }
    let mut daemon = daemon.restart_with(|config| {
        fast(config);
        config.codex_home = Some(extra.clone());
        config.codex_extra_homes = vec![home.join(".codex")];
    });
    let before_offset = file_len(&primary);
    wait_for_offset(&daemon.live_db(), &primary, before_offset);
    let sessions = home.join(".codex").join("sessions");
    let offline = sessions.with_file_name("offline");
    fs::rename(&sessions, &offline).unwrap();
    let watching = || {
        let reply = daemon.caller().request("GET", "/v1/internal/doctor").send();
        let report: Value = serde_json::from_str(&reply.body).unwrap();
        report["codex_sources"][1]["watch"] == "ready"
    };
    poll_until(WAIT, "removed source becomes unavailable", || {
        (!watching()).then_some(())
    });
    fs::rename(&offline, &sessions).unwrap();
    poll_until(WAIT, "returned source resumes watching", || {
        watching().then_some(())
    });
    append_lines(&primary, &lines[split..]);
    let after = wait_for_events(&daemon, 7);
    assert_eq!(&after[..before.len()], before.as_slice());
    assert!(
        after
            .iter()
            .all(|row| row.session_id == before[0].session_id)
    );
    daemon.shutdown();
}

#[cfg(windows)]
#[test]
fn a_windows_junction_is_not_an_enrolled_source() {
    let dir = tempfile::tempdir().unwrap();
    let dir = common::canonical(dir.path());
    let root = dir.join("real Codex home");
    let day = day_in(&root);
    let junction = dir.join("Codex junction");
    let result = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "New-Item -ErrorAction Stop -ItemType Junction -Path $env:TRACTION_TEST_JUNCTION -Target $env:TRACTION_TEST_ROOT | Out-Null",
        ])
        .env("TRACTION_TEST_JUNCTION", &junction)
        .env("TRACTION_TEST_ROOT", &root)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "could not create the fixture junction"
    );
    let mut daemon = TestDaemon::start_with(|config| {
        fast(config);
        config.codex_extra_homes = vec![junction.clone(), root.clone()];
    });
    let (name, lines) = rollout("normal-multi-tool", &dir, &dir);
    append_lines(&day.join(name), &stamped(&lines, now_ms() + 10));
    wait_for_events(&daemon, 5);
    let reply = daemon.caller().request("GET", "/v1/internal/doctor").send();
    let report: Value = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(report["codex_sources"][1]["discovery"], "unsafe");
    assert_eq!(report["codex_sources"][2]["watch"], "ready");
    daemon.shutdown();
    fs::remove_dir(&junction).unwrap();
}
