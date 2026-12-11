//! Seam: Visual Proof Mode S2, when a Frame may be triggered (spec Q4, Q10),
//! read from a real daemon database: the active-Project rule, the pause
//! rule and the `PROMPT_SUBMIT` (turn start) / `TOOL_FAIL` triggers.

mod common;

use std::path::Path;

use common::TestDaemon;
use rusqlite::Connection;
use traction_core::FrameTrigger;
use traction_daemon::{
    CAPTURE_ACTIVE_WINDOW, DB_FILE, EventTriggers, TRIGGER_FRESHNESS, read_activity,
};

const NOW: u64 = 1_800_000_000_000;

fn insert(
    dir: &Path,
    n: u64,
    ts: u64,
    event_type: &str,
    harness: Option<&str>,
    session: Option<&str>,
    project: Option<&str>,
) {
    let db = Connection::open(dir.join(DB_FILE)).unwrap();
    db.execute(
        "INSERT INTO traction_event
             (event_id, schema_version, timestamp_ms, harness_id, session_id,
              parent_orchestrator_id, event_type, end_reason, cwd, project_id, model_id,
              network_class, attribution_source, prompt_char_len, repo_symbol_hits,
              has_stacktrace, tool_name, exit_code, diff_lines_delta, mutation_kind)
         VALUES (?1, 1, ?2, ?3, ?4, NULL, ?5, NULL, '/code/alpha', ?6, NULL,
                 'manual', 'file_watcher', NULL, NULL, NULL, NULL, NULL, NULL, NULL)",
        rusqlite::params![
            format!("019a7c2e-8b4d-7000-a000-{n:012x}"),
            i64::try_from(ts).unwrap(),
            harness,
            session,
            event_type,
            project,
        ],
    )
    .unwrap();
}

fn data_dir() -> (TestDaemon, std::path::PathBuf) {
    let mut daemon = TestDaemon::start();
    daemon.shutdown();
    let dir = daemon.data_dir().to_path_buf();
    (daemon, dir)
}

#[test]
fn a_project_is_active_only_after_a_recent_file_mutation_or_harness_event() {
    let (_daemon, dir) = data_dir();
    let window = CAPTURE_ACTIVE_WINDOW;
    assert!(
        !read_activity(&dir, NOW, window).project_active,
        "nothing yet"
    );
    // Too old: just outside the 5 minute window.
    insert(
        &dir,
        1,
        NOW - 300_001,
        "FILE_MUTATION",
        None,
        None,
        Some("dir:alpha"),
    );
    assert!(!read_activity(&dir, NOW, window).project_active);
    // An event for no Project does not count.
    insert(&dir, 2, NOW - 1_000, "FILE_MUTATION", None, None, None);
    assert!(!read_activity(&dir, NOW, window).project_active);
    // A non-mutation event with no Harness does not count.
    insert(
        &dir,
        3,
        NOW - 1_000,
        "CWD_CHANGE",
        None,
        None,
        Some("dir:alpha"),
    );
    assert!(!read_activity(&dir, NOW, window).project_active);
    // A recent FILE_MUTATION for a Project does.
    insert(
        &dir,
        4,
        NOW - 299_000,
        "FILE_MUTATION",
        None,
        None,
        Some("dir:alpha"),
    );
    assert!(read_activity(&dir, NOW, window).project_active);
    assert!(
        !read_activity(&dir, NOW + 2_000, window).project_active,
        "and it expires"
    );
    // So does a recent Harness event.
    insert(
        &dir,
        5,
        NOW - 1_000,
        "TOOL_POST",
        Some("claude-code"),
        Some("s1"),
        Some("dir:alpha"),
    );
    assert!(read_activity(&dir, NOW + 2_000, window).project_active);
}

#[test]
fn future_events_are_inactive_and_do_not_advance_the_cursor() {
    let (_daemon, dir) = data_dir();
    let mut triggers = EventTriggers::new(NOW);
    let future = NOW + 3_600_000;
    insert(
        &dir,
        1,
        future,
        "TOOL_FAIL",
        Some("claude-code"),
        Some("s"),
        Some("dir:alpha"),
    );
    assert!(!read_activity(&dir, NOW, CAPTURE_ACTIVE_WINDOW).project_active);
    assert_eq!(triggers.poll(&dir, NOW, TRIGGER_FRESHNESS), None);
    insert(
        &dir,
        2,
        NOW + 1,
        "PROMPT_SUBMIT",
        Some("claude-code"),
        Some("s"),
        Some("dir:alpha"),
    );
    assert_eq!(
        triggers.poll(&dir, NOW + 1, TRIGGER_FRESHNESS),
        Some(FrameTrigger::TurnStart)
    );
    assert_eq!(
        triggers.poll(&dir, future, TRIGGER_FRESHNESS),
        Some(FrameTrigger::ToolFail)
    );
}

#[test]
fn a_session_paused_with_recent_activity_pauses_capture() {
    let (_daemon, dir) = data_dir();
    let window = CAPTURE_ACTIVE_WINDOW;
    insert(
        &dir,
        1,
        NOW - 100_000,
        "TOOL_POST",
        Some("claude-code"),
        Some("s1"),
        Some("dir:alpha"),
    );
    assert!(!read_activity(&dir, NOW, window).paused);
    let db = Connection::open(dir.join(DB_FILE)).unwrap();
    // /stop-track: an open span for that session.
    db.execute(
        "INSERT INTO session_pause (harness_id, session_id, from_ms, to_ms)
         VALUES ('claude-code', 's1', ?1, NULL)",
        [i64::try_from(NOW - 50_000).unwrap()],
    )
    .unwrap();
    assert!(read_activity(&dir, NOW, window).paused);
    // /resume-track closes it.
    db.execute(
        "UPDATE session_pause SET to_ms = ?1",
        [i64::try_from(NOW - 10_000).unwrap()],
    )
    .unwrap();
    assert!(!read_activity(&dir, NOW, window).paused);
}

#[test]
fn an_open_pause_blocks_capture_however_old_until_it_is_resumed() {
    let (_daemon, dir) = data_dir();
    let window = CAPTURE_ACTIVE_WINDOW;
    // Both the pause and the session's last event are far outside the
    // 5 minute window.
    insert(
        &dir,
        1,
        NOW - 3_700_000,
        "TOOL_POST",
        Some("claude-code"),
        Some("s1"),
        Some("dir:alpha"),
    );
    let db = Connection::open(dir.join(DB_FILE)).unwrap();
    db.execute(
        "INSERT INTO session_pause (harness_id, session_id, from_ms, to_ms)
         VALUES ('claude-code', 's1', ?1, NULL)",
        [i64::try_from(NOW - 3_600_000).unwrap()],
    )
    .unwrap();
    assert!(read_activity(&dir, NOW, window).paused, "an hour in");
    assert!(
        read_activity(&dir, NOW + 86_400_000, window).paused,
        "a day in"
    );
    // A pause with no events at all blocks too.
    db.execute(
        "INSERT INTO session_pause (harness_id, session_id, from_ms, to_ms)
         VALUES ('codex-cli', 'quiet', ?1, NULL)",
        [i64::try_from(NOW - 7_200_000).unwrap()],
    )
    .unwrap();
    // /resume-track closes one; the other still blocks.
    db.execute(
        "UPDATE session_pause SET to_ms = ?1 WHERE harness_id = 'claude-code'",
        [i64::try_from(NOW - 1_000).unwrap()],
    )
    .unwrap();
    assert!(read_activity(&dir, NOW, window).paused);
    db.execute(
        "UPDATE session_pause SET to_ms = ?1 WHERE to_ms IS NULL",
        [i64::try_from(NOW - 500).unwrap()],
    )
    .unwrap();
    assert!(!read_activity(&dir, NOW, window).paused, "all resumed");
}

#[test]
fn an_unreadable_database_is_inactive_and_paused() {
    let dir = tempfile::tempdir().unwrap();
    let a = read_activity(dir.path(), NOW, CAPTURE_ACTIVE_WINDOW);
    assert!(!a.project_active && a.paused, "fail closed");
}

#[test]
fn a_fresh_turn_start_or_tool_fail_triggers_once_and_a_backfill_does_not() {
    let (_daemon, dir) = data_dir();
    let mut triggers = EventTriggers::new(NOW);
    let poll = |t: &mut EventTriggers, now: u64| t.poll(&dir, now, TRIGGER_FRESHNESS);
    assert_eq!(poll(&mut triggers, NOW + 1_000), None);
    // Before the scheduler started: never a trigger.
    insert(
        &dir,
        1,
        NOW - 5_000,
        "PROMPT_SUBMIT",
        Some("claude-code"),
        Some("s1"),
        Some("dir:alpha"),
    );
    assert_eq!(poll(&mut triggers, NOW + 1_000), None);
    // A fresh prompt submission is a turn start.
    insert(
        &dir,
        2,
        NOW + 2_000,
        "PROMPT_SUBMIT",
        Some("claude-code"),
        Some("s1"),
        Some("dir:alpha"),
    );
    assert_eq!(
        poll(&mut triggers, NOW + 3_000),
        Some(FrameTrigger::TurnStart)
    );
    assert_eq!(poll(&mut triggers, NOW + 4_000), None, "seen once");
    // A tool failure.
    insert(
        &dir,
        3,
        NOW + 5_000,
        "TOOL_FAIL",
        Some("claude-code"),
        Some("s1"),
        Some("dir:alpha"),
    );
    assert_eq!(
        poll(&mut triggers, NOW + 6_000),
        Some(FrameTrigger::ToolFail)
    );
    // A backfilled event (stamped well before it was seen) triggers nothing,
    // and neither do other event types.
    insert(
        &dir,
        4,
        NOW + 7_000,
        "TOOL_POST",
        Some("claude-code"),
        Some("s1"),
        Some("dir:alpha"),
    );
    insert(
        &dir,
        5,
        NOW + 7_500,
        "TOOL_FAIL",
        Some("claude-code"),
        Some("s1"),
        Some("dir:alpha"),
    );
    let late = NOW + 7_500 + TRIGGER_FRESHNESS.as_millis() as u64 + 1;
    assert_eq!(poll(&mut triggers, late), None);
}
