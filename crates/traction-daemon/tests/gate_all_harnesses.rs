//! Step 1 Exit Gate: "zero duplicates across all 3 fixture sets, zero raw
//! prompt text in SQLite", with every source live in ONE daemon at once.
//!
//! The committed fixtures of all three Harnesses are replayed concurrently:
//! Claude Code hook posts and transcript tailing, Codex rollout tailing,
//! OpenCode plugin posts and the OpenCode DB poller (live because a real
//! child process named `opencode` stands in for OpenCode). Two sessions are
//! reported by BOTH a live and a tailed source (one Claude Code session by
//! hooks and transcript, one OpenCode session by plugin and database), so the
//! live-coverage dedupe is exercised for each live source. Every expectation
//! is derived from the per-Harness tests' tables.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use common::harness_data::{
    append_lines, claude_hooks, claude_session, claude_transcript, claude_transcript_path,
    codex_day_folder, codex_rollout, iso, parse_iso,
};
use common::opencode::{
    FakeOpencode, Fixture, SHIFT_AHEAD_MS, V1_SET, V2_SET, captured_posts, insert_all, now_ms,
};
use common::{TestDaemon, canonical, fixtures, path_str, poll_until};
use rusqlite::Connection;
use serde_json::Value;
use traction_daemon::{CLAUDE_CODE_HOOK_PATH, DaemonConfig, OPENCODE_PLUGIN_PATH};

const WAIT: Duration = Duration::from_secs(60);

/// What the stand-in OpenCode process runs (see `common::opencode`).
#[test]
#[ignore = "runs only as the stand-in opencode process"]
fn stand_in_opencode_process() {
    std::thread::sleep(Duration::from_secs(600));
}

// ---- expectations (from the per-Harness tests) ----

const CLAUDE_HOOKED: &[&str] = &[
    "PROMPT_SUBMIT",
    "TOOL_PRE:Write",
    "TOOL_POST:Write",
    "TOOL_PRE:Read",
    "TOOL_POST:Read",
    "TOOL_PRE:Bash",
    "TOOL_POST:Bash",
    "TURN_END/completed",
    "SESSION_END",
];
const CLAUDE_TAILED: &[&str] = &[
    "SESSION_START",
    "PROMPT_SUBMIT",
    "TOOL_PRE:Read",
    "TOOL_FAIL:Read",
    "TOOL_PRE:Bash",
    "TOOL_FAIL:Bash",
];
const CODEX_NORMAL: &[&str] = &[
    "SESSION_START",
    "PROMPT_SUBMIT",
    "TOOL_PRE:exec",
    "TOOL_POST:exec",
    "TURN_END/completed",
];
const CODEX_FAILURE: &[&str] = &[
    "SESSION_START",
    "PROMPT_SUBMIT",
    "TOOL_PRE:exec",
    "TOOL_FAIL:exec:x1",
    "TURN_END/completed",
];
const CODEX_TWO_TURNS: &[&str] = &[
    "SESSION_START",
    "PROMPT_SUBMIT",
    "TURN_END/completed",
    "PROMPT_SUBMIT",
    "TOOL_PRE:exec",
    "TOOL_POST:exec",
    "TURN_END/completed",
];
const OPENCODE_V1_NORMAL: &[&str] = &[
    "SESSION_START",
    "PROMPT_SUBMIT",
    "TOOL_PRE:write",
    "TOOL_POST:write",
    "TOOL_PRE:bash",
    "TOOL_POST:bash:x0",
    "TURN_END/completed",
];
const OPENCODE_V2_NORMAL: &[&str] = &[
    "SESSION_START",
    "PROMPT_SUBMIT",
    "TOOL_PRE:write",
    "TOOL_POST:write",
    "TOOL_PRE:shell",
    "TOOL_POST:shell:x0",
    "TURN_END/completed",
];
const OPENCODE_V1_TWO_TURNS: &[&str] = &[
    "SESSION_START",
    "PROMPT_SUBMIT",
    "TURN_END/completed",
    "PROMPT_SUBMIT",
    "TOOL_PRE:bash",
    "TOOL_POST:bash:x0",
    "TURN_END/completed",
];
const OPENCODE_V2_FAILURE: &[&str] = &[
    "SESSION_START",
    "PROMPT_SUBMIT",
    "TOOL_PRE:shell",
    "TOOL_POST:shell:x1",
    "TOOL_PRE:read",
    "TOOL_FAIL:read",
    "TURN_END/completed",
];

// ---- stored rows ----

struct Stored {
    event_id: String,
    harness_id: String,
    session_id: String,
    source: String,
    shape: String,
}

/// `TYPE[/end_reason][:tool][:xN]`.
fn shape(
    event_type: &str,
    end_reason: Option<String>,
    tool: Option<String>,
    exit: Option<i64>,
) -> String {
    let mut text = event_type.to_owned();
    if let Some(reason) = end_reason {
        text += &format!("/{reason}");
    }
    if let Some(tool) = tool {
        text += &format!(":{tool}");
    }
    if let Some(code) = exit {
        text += &format!(":x{code}");
    }
    text
}

fn stored(db: &Connection) -> Vec<Stored> {
    let mut stmt = db
        .prepare(
            "SELECT event_id, harness_id, session_id, attribution_source, event_type,
                    end_reason, tool_name, exit_code
             FROM traction_event WHERE event_type <> 'FILE_MUTATION'",
        )
        .expect("prepare");
    stmt.query_map([], |row| {
        Ok(Stored {
            event_id: row.get(0)?,
            harness_id: row.get(1)?,
            session_id: row.get(2)?,
            source: row.get(3)?,
            shape: shape(
                &row.get::<_, String>(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
            ),
        })
    })
    .expect("query")
    .map(|row| row.expect("row"))
    .collect()
}

/// One expected session: its Harness, ID, exact (sorted) event shapes and the
/// only `attribution_source` its events may carry.
struct Expect {
    harness: &'static str,
    session: String,
    shapes: Vec<String>,
    source: &'static str,
}

fn expect(harness: &'static str, session: &str, shapes: &[&str], source: &'static str) -> Expect {
    let mut shapes: Vec<String> = shapes.iter().map(|s| (*s).to_owned()).collect();
    shapes.sort();
    Expect {
        harness,
        session: session.to_owned(),
        shapes,
        source,
    }
}

/// Compares `rows` with `expected`, session by session. `Err` says what
/// differs.
fn compare(rows: &[Stored], expected: &[Expect]) -> Result<(), String> {
    let mut by_session: BTreeMap<(&str, &str), Vec<&Stored>> = BTreeMap::new();
    for row in rows {
        by_session
            .entry((row.harness_id.as_str(), row.session_id.as_str()))
            .or_default()
            .push(row);
    }
    if by_session.len() != expected.len() {
        let seen: Vec<_> = by_session.keys().collect();
        return Err(format!("sessions seen: {seen:?}"));
    }
    for want in expected {
        let got = by_session
            .get(&(want.harness, want.session.as_str()))
            .ok_or_else(|| format!("no events for {} {}", want.harness, want.session))?;
        let mut shapes: Vec<String> = got.iter().map(|r| r.shape.clone()).collect();
        shapes.sort();
        if shapes != want.shapes {
            return Err(format!(
                "{} {}: stored {shapes:?}, expected {:?}",
                want.harness, want.session, want.shapes
            ));
        }
        if let Some(row) = got.iter().find(|r| r.source != want.source) {
            return Err(format!(
                "{} {}: {} stored from {}, expected {}",
                want.harness, want.session, row.shape, row.source, want.source
            ));
        }
    }
    Ok(())
}

// ---- rig pieces ----

fn session_of_posts(posts: &[Value]) -> String {
    posts[0]["session_id"].as_str().expect("session").to_owned()
}

fn thread_of(lines: &[String]) -> String {
    let meta: Value = serde_json::from_str(&lines[0]).expect("JSON");
    meta["payload"]["id"]
        .as_str()
        .expect("thread id")
        .to_owned()
}

fn post(caller: &common::BusCaller, path: &str, payload: &Value) {
    let response = caller
        .request("POST", path)
        .body(payload.to_string())
        .send();
    assert_eq!(response.status, 200, "{payload}");
}

fn cursors(daemon: &TestDaemon) -> BTreeMap<String, i64> {
    let db = daemon.live_db();
    let mut stmt = db
        .prepare("SELECT table_set, cursor_ms FROM opencode_poll_cursor")
        .unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Every prompt the used scenarios recorded, plus tool outputs and the shared
/// canary: none may appear in any table or file of the data folder.
fn raw_text_needles() -> Vec<String> {
    let mut needles: Vec<String> = [
        "TRACTION-CANARY",
        "File created successfully",
        "Script completed",
        "Use your file tools",
        "Reply with the phrase",
        "Create a file named notes.txt",
    ]
    .map(str::to_owned)
    .to_vec();
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    for scenario in [
        "claude-code/normal-multi-tool",
        "claude-code/tool-failure",
        "codex/normal-multi-tool",
        "codex/tool-failure",
        "codex/two-turns",
        "opencode/v1/normal-multi-tool",
        "opencode/v1/two-turns",
        "opencode/v2/normal-multi-tool",
        "opencode/v2/tool-failure",
    ] {
        let manifest: Value = serde_json::from_str(
            &fs::read_to_string(data.join(scenario).join("manifest.json")).expect("manifest"),
        )
        .expect("JSON");
        for prompt in manifest["prompts"].as_array().expect("prompts") {
            needles.push(prompt.as_str().expect("prompt").to_owned());
        }
    }
    needles
}

#[test]
fn every_source_live_at_once_stores_each_fact_once_and_no_raw_text() {
    // OpenCode's database: both table sets (a V1 database also holds the V2
    // tables), created before the daemon starts as for a user who installs
    // Traction later.
    let v1_normal = Fixture::load("v1", "normal-multi-tool");
    let v1_two_turns = Fixture::load("v1", "two-turns");
    let v2_normal = Fixture::load("v2", "normal-multi-tool");
    let mut ddl = v1_normal.ddl(&V1_SET);
    ddl.extend(v2_normal.ddl(&["session_v2", "session_part"]));
    let oc = tempfile::tempdir().expect("temp");
    let db_path = canonical(oc.path()).join("opencode.db");
    let writer = Connection::open(&db_path).expect("opencode.db");
    writer.pragma_update(None, "journal_mode", "WAL").unwrap();
    writer.pragma_update(None, "foreign_keys", "OFF").unwrap();
    for sql in &ddl {
        writer.execute_batch(sql).expect("captured DDL");
    }
    writer
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();

    let _opencode = FakeOpencode::spawn();
    let mut daemon = TestDaemon::start_with({
        let db_path = db_path.clone();
        move |config: &mut DaemonConfig| {
            config.writer.commit_interval = Duration::from_millis(50);
            config.opencode_db = Some(db_path);
        }
    });
    let home = daemon.home();
    let repo = |name: &str| canonical(&fixtures::repo(&home.join("code").join(name), None));
    let (claude_repo, codex_repo, oc_repo) =
        (repo("claude-app"), repo("codex-app"), repo("oc-app"));

    // The poller has seen both table sets once: what is written next is live.
    poll_until(WAIT, "the poller's first sight of both table sets", || {
        if cursors(&daemon).len() >= 2 {
            return Some(());
        }
        writer
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS traction_wake (n INTEGER);
                 INSERT INTO traction_wake VALUES (1);",
            )
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        None
    });

    // ---- the fixtures ----
    let hooks = claude_hooks("normal-multi-tool", &claude_repo, &home);
    let claude_hooked = hooks[0]["session_id"].as_str().unwrap().to_owned();
    let tailed_lines = claude_transcript("tool-failure", &claude_repo, &home);
    let claude_tailed = claude_session(&tailed_lines);
    let tailed_strings: Vec<String> = tailed_lines.iter().map(Value::to_string).collect();

    let rollouts: Vec<(String, Vec<String>, &[&str])> = [
        ("normal-multi-tool", CODEX_NORMAL),
        ("tool-failure", CODEX_FAILURE),
        ("two-turns", CODEX_TWO_TURNS),
    ]
    .map(|(scenario, shapes)| {
        let (name, lines) = codex_rollout(scenario, &codex_repo, &home);
        (name, lines, shapes)
    })
    .into();

    let plugin_both = captured_posts("v1", "normal-multi-tool", &oc_repo);
    let plugin_only = captured_posts("v2", "tool-failure", &oc_repo);
    let oc_both = session_of_posts(&plugin_both);
    let oc_plugin_only = session_of_posts(&plugin_only);
    let oc_db_v2 = session_id_of(&v2_normal);
    let oc_db_v1 = session_id_of(&v1_two_turns);

    // ---- phase 1: every source at once ----
    let day = codex_day_folder(&home);
    let tailed_path = claude_transcript_path(&home, &claude_repo, &claude_tailed);
    std::thread::scope(|scope| {
        let (caller, hooks) = (daemon.caller(), &hooks);
        scope.spawn(move || {
            for payload in hooks {
                post(&caller, CLAUDE_CODE_HOOK_PATH, payload);
            }
        });
        let (plugin_caller, both, only) = (daemon.caller(), &plugin_both, &plugin_only);
        scope.spawn(move || {
            for payload in both.iter().chain(only) {
                // Distinct receive times, so the span rule sees a real run.
                std::thread::sleep(Duration::from_millis(15));
                post(&plugin_caller, OPENCODE_PLUGIN_PATH, payload);
            }
        });
        scope.spawn(|| {
            append_lines(&tailed_path, &tailed_strings);
            for (name, lines, _) in &rollouts {
                append_lines(&day.join(name), lines);
            }
        });
        // OpenCode writes two sessions to its database meanwhile.
        let at = now_ms() + SHIFT_AHEAD_MS;
        insert_all(&writer, &v2_normal, &V2_SET, at, &oc_repo);
        insert_all(
            &writer,
            &v1_two_turns,
            &["session", "message", "part"],
            at,
            &oc_repo,
        );
    });

    let mut expected = vec![
        expect("claude-code", &claude_hooked, CLAUDE_HOOKED, "harness_hook"),
        expect("claude-code", &claude_tailed, CLAUDE_TAILED, "harness_log"),
        expect("opencode", &oc_both, OPENCODE_V1_NORMAL, "harness_plugin"),
        expect(
            "opencode",
            &oc_plugin_only,
            OPENCODE_V2_FAILURE,
            "harness_plugin",
        ),
        expect("opencode", &oc_db_v2, OPENCODE_V2_NORMAL, "harness_db_poll"),
        expect(
            "opencode",
            &oc_db_v1,
            OPENCODE_V1_TWO_TURNS,
            "harness_db_poll",
        ),
    ];
    for (_, lines, shapes) in &rollouts {
        expected.push(expect(
            "codex-cli",
            &thread_of(lines),
            shapes,
            "harness_log",
        ));
    }
    let total: usize = expected.iter().map(|e| e.shapes.len()).sum();
    let live = daemon.live_db();
    poll_until(WAIT, "every first-pass event", || {
        let rows = stored(&live);
        assert!(rows.len() <= total, "more events than expected");
        (rows.len() == total && compare(&rows, &expected).is_ok()).then_some(())
    });

    // ---- phase 2: the tailed twins of the two live sessions ----
    // Claude's transcript for the hooked session, stamped as Claude wrote it
    // while the hooks were delivering (squeezed into the first hook's
    // millisecond; only the span rule matters here).
    let first_hook_ms: i64 = live
        .query_row(
            "SELECT MIN(timestamp_ms) FROM traction_event WHERE session_id = ?1",
            [&claude_hooked],
            |row| row.get(0),
        )
        .unwrap();
    let mut twin = claude_transcript("normal-multi-tool", &claude_repo, &home);
    assert_eq!(claude_session(&twin), claude_hooked);
    let stamps: Vec<i64> = twin
        .iter()
        .filter_map(|line| line["timestamp"].as_str().and_then(parse_iso))
        .collect();
    let first = *stamps.iter().min().expect("timestamps");
    for line in &mut twin {
        if let Some(ms) = line["timestamp"].as_str().and_then(parse_iso) {
            line["timestamp"] = Value::String(iso(first_hook_ms + (ms - first) / 1_000_000));
        }
    }
    let twin_path = claude_transcript_path(&home, &claude_repo, &claude_hooked);
    let twin_lines: Vec<String> = twin.iter().map(Value::to_string).collect();
    append_lines(&twin_path, &twin_lines);
    let twin_len = i64::try_from(fs::metadata(&twin_path).unwrap().len()).unwrap();

    // OpenCode's database rows for the plugin-reported session.
    let at = now_ms() + SHIFT_AHEAD_MS;
    insert_all(
        &writer,
        &v1_normal,
        &["session", "message", "part"],
        at,
        &oc_repo,
    );
    let last_row = v1_normal.last_updated(at);

    poll_until(
        WAIT,
        "the Claude tailer to read the twin transcript",
        || {
            let offset: Option<i64> = live
                .query_row(
                    "SELECT \"offset\" FROM transcript_offset WHERE path = ?1",
                    [path_str(&twin_path)],
                    |row| row.get(0),
                )
                .ok();
            (offset == Some(twin_len)).then_some(())
        },
    );
    poll_until(WAIT, "the poller to read past the twin rows", || {
        (cursors(&daemon)["v1"] >= last_row).then_some(())
    });

    // Both twins were read and dropped: nothing changed.
    let rows = stored(&live);
    if let Err(difference) = compare(&rows, &expected) {
        panic!("{difference}");
    }
    let mut ids: Vec<&str> = rows.iter().map(|r| r.event_id.as_str()).collect();
    ids.sort_unstable();
    let before = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), before, "a stored event_id repeats");
    assert_eq!(before, total);

    // ---- zero raw text anywhere ----
    let db = daemon.shutdown_and_open_db();
    assert_eq!(stored(&db).len(), total, "events appeared at shutdown");
    for needle in raw_text_needles() {
        assert_eq!(
            common::sentinel_hits_in_tables(&db, &needle),
            0,
            "{needle:?} reached SQLite"
        );
    }
    drop(db);
    for needle in raw_text_needles() {
        common::assert_no_file_contains(daemon.data_dir(), &needle);
    }
}

/// The session id of a captured OpenCode database.
fn session_id_of(fixture: &Fixture) -> String {
    let rows = fixture.rows("session_v2", 0, Path::new("/"));
    let rows = if rows.is_empty() {
        fixture.rows("session", 0, Path::new("/"))
    } else {
        rows
    };
    rows[0]["id"].as_str().expect("session id").to_owned()
}
