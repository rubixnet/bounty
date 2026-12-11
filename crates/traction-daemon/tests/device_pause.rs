//! Seam A: Device Pause (Step 1e, ticket 02) through a real in-process
//! daemon, real SQLite and the real file watcher. The pause is driven
//! through the daemon's internal API (the bus routes are ticket 03).
//!
//! While paused nothing is recorded: Harness events (hooks and tailed
//! lines), `FILE_MUTATION`s, Presence Minutes and Frames. Entering a pause
//! closes every open Attribution Window and Agent Compute timer; the pause
//! survives a restart and an expired one is closed on restart.

mod common;

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use common::{
    BusResponse, MutationRow, TestDaemon, fast_watcher, fixtures, path_str, poll_until, wall_ms,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use traction_daemon::{CLAUDE_CODE_HOOK_PATH, DaemonConfig, WINDOW_CLOSE_GRACE};

const WAIT: Duration = Duration::from_secs(30);
const PAUSED: &str =
    r#"{"decision":"block","reason":"Traction tracking paused for this session."}"#;
const RESUMED: &str =
    r#"{"decision":"block","reason":"Traction tracking resumed for this session."}"#;
const TWO_HOURS_MS: i64 = 2 * 60 * 60 * 1000;

fn post_hook(daemon: &TestDaemon, payload: &Value) -> BusResponse {
    daemon
        .caller()
        .request("POST", CLAUDE_CODE_HOOK_PATH)
        .body(payload.to_string())
        .send()
}

fn hook(name: &str, session: &str, cwd: &Path, extra: Value) -> Value {
    let mut payload = json!({
        "session_id": session,
        "transcript_path": format!("/nowhere/{session}.jsonl"),
        "cwd": path_str(cwd),
        "permission_mode": "acceptEdits",
        "hook_event_name": name,
    });
    for (key, value) in extra.as_object().expect("object").clone() {
        payload[key] = value;
    }
    payload
}

fn send(daemon: &TestDaemon, payload: &Value) {
    let response = post_hook(daemon, payload);
    assert_eq!(response.status, 200, "{}", response.body);
}

fn prompt(daemon: &TestDaemon, session: &str, cwd: &Path) {
    send(
        daemon,
        &hook(
            "UserPromptSubmit",
            session,
            cwd,
            json!({ "prompt": "fix the build" }),
        ),
    );
}

fn tool_pre(daemon: &TestDaemon, session: &str, cwd: &Path) {
    let extra = json!({ "tool_name": "Write" });
    send(daemon, &hook("PreToolUse", session, cwd, extra));
}

fn stop_hook(daemon: &TestDaemon, session: &str, cwd: &Path) {
    send(daemon, &hook("Stop", session, cwd, json!({})));
}

fn command(daemon: &TestDaemon, session: &str, cwd: &Path, text: &str, expected: &str) {
    let response = post_hook(
        daemon,
        &hook("UserPromptSubmit", session, cwd, json!({ "prompt": text })),
    );
    assert_eq!(
        (response.status, response.body.as_str()),
        (200, expected),
        "{text}"
    );
}

/// `(session_id, event_type, attribution_source)` of every stored event
/// that is not a `FILE_MUTATION`, oldest first.
fn stored(db: &Connection) -> Vec<(String, String, String)> {
    let mut stmt = db
        .prepare(
            "SELECT session_id, event_type, attribution_source FROM traction_event
             WHERE event_type <> 'FILE_MUTATION' ORDER BY timestamp_ms, event_id",
        )
        .unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn types(db: &Connection) -> Vec<String> {
    stored(db).into_iter().map(|row| row.1).collect()
}

/// Every stored `device_pause` row: `(from_ms, until_ms, resumed_ms)`.
fn spans(db: &Connection) -> Vec<(i64, Option<i64>, Option<i64>)> {
    let mut stmt = db
        .prepare("SELECT from_ms, until_ms, resumed_ms FROM device_pause ORDER BY from_ms")
        .unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// A short settle so a sent hook or file event is stamped before the
/// pause call that follows it (and after the one before it).
fn tick() {
    sleep(Duration::from_millis(15));
}

fn wait_past_grace() {
    sleep(WINDOW_CLOSE_GRACE + Duration::from_millis(300));
}

fn registered(daemon: &TestDaemon, name: &str) -> PathBuf {
    let root = fixtures::folder(&daemon.home().join(name), &[]);
    let response = daemon.caller().register_project(&root);
    assert_eq!(response.status, 200, "{}", response.body);
    // The watcher attaches on registration; give it a moment to settle.
    sleep(Duration::from_millis(500));
    root
}

fn mutations(daemon: &TestDaemon) -> Vec<MutationRow> {
    common::stored_mutations(&daemon.live_db())
}

// --- Harness events --------------------------------------------------------

#[test]
fn a_harness_event_inside_a_device_pause_is_not_stored_and_the_same_after_resume_is() {
    let mut daemon = TestDaemon::start_with(fast_watcher);
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    prompt(&daemon, "s", &repo);
    tick();
    let status = daemon.pause_device(None);
    assert!(status.paused && status.until_ms.is_none(), "{status:?}");
    tick();
    prompt(&daemon, "s", &repo);
    tool_pre(&daemon, "s", &repo);
    stop_hook(&daemon, "s", &repo);
    // A session's first event inside the pause is dropped whole.
    prompt(&daemon, "fresh", &repo);
    tick();
    assert!(!daemon.resume_device().paused);
    tick();
    prompt(&daemon, "s", &repo);
    tick();
    prompt(&daemon, "fresh", &repo);
    let db = daemon.shutdown_and_open_db();
    assert_eq!(
        stored(&db),
        vec![
            ("s".into(), "PROMPT_SUBMIT".into(), "harness_hook".into()),
            // The open turn ended at the pause (see the timer test).
            ("s".into(), "STOP_FAILURE".into(), "harness_hook".into()),
            ("s".into(), "PROMPT_SUBMIT".into(), "harness_hook".into()),
            (
                "fresh".into(),
                "PROMPT_SUBMIT".into(),
                "harness_hook".into()
            ),
        ]
    );
}

#[test]
fn directory_added_during_device_pause_does_not_register_a_project() {
    let daemon = TestDaemon::start_with(fast_watcher);
    let folder = daemon.home().join("code").join("unregistered");
    fs::create_dir_all(&folder).unwrap();
    let directory_added = hook(
        "DirectoryAdded",
        "one",
        &folder,
        json!({"directory": path_str(&folder)}),
    );
    daemon.pause_device(None);
    send(&daemon, &directory_added);
    daemon.resume_device();
    let db = daemon.live_db();
    assert!(common::registered_projects(&db).is_empty());

    send(&daemon, &directory_added);
    poll_until(WAIT, "the active DirectoryAdded registration", || {
        (!common::registered_projects(&db).is_empty()).then_some(())
    });
}

#[test]
fn a_session_start_inside_the_pause_does_not_use_up_the_sessions_one_start() {
    let mut daemon = TestDaemon::start();
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    daemon.pause_device(None);
    tick();
    send(&daemon, &hook("SessionStart", "s", &repo, json!({})));
    tick();
    daemon.resume_device();
    tick();
    send(&daemon, &hook("SessionStart", "s", &repo, json!({})));
    let db = daemon.shutdown_and_open_db();
    assert_eq!(types(&db), vec!["SESSION_START"]);
}

// --- Hand edits ------------------------------------------------------------

#[test]
fn a_hand_edit_inside_a_device_pause_is_not_stored_and_the_same_after_resume_is() {
    let daemon = TestDaemon::start_with(fast_watcher);
    let root = registered(&daemon, "game");
    daemon.pause_device(None);
    tick();
    fs::write(root.join("paused.txt"), "written while paused").unwrap();
    // Past the watcher hold and the commit interval.
    sleep(Duration::from_millis(2_500));
    assert_eq!(mutations(&daemon), vec![], "a paused edit was stored");
    daemon.resume_device();
    sleep(Duration::from_millis(300));
    fs::write(root.join("after.txt"), "written after resume").unwrap();
    let rows = daemon.wait_for_mutations(1);
    assert_eq!(rows[0].harness_id, None, "{rows:?}");
    assert_eq!(rows[0].network_class, "manual", "{rows:?}");
    // And the paused edit never turns up late.
    sleep(Duration::from_millis(1_500));
    assert_eq!(daemon.wait_for_mutations(1).len(), 1);
}

#[test]
fn an_open_tool_window_at_pause_entry_claims_no_edit_made_after_resume() {
    let mut daemon = TestDaemon::start_with(fast_watcher);
    let root = registered(&daemon, "game");
    prompt(&daemon, "s", &root);
    tool_pre(&daemon, "s", &root);
    tick();
    daemon.pause_device(None);
    tick();
    fs::write(root.join("during.txt"), "claude's edit, then the pause").unwrap();
    sleep(Duration::from_millis(2_500));
    assert_eq!(mutations(&daemon), vec![], "a paused edit was stored");
    let resumed = wall_ms();
    daemon.resume_device();
    wait_past_grace();
    // The Harness never sent another event: this edit is the user's.
    fs::write(root.join("mine.txt"), "by hand after resume").unwrap();
    let rows = daemon.wait_for_mutations(1);
    assert_eq!(rows[0].harness_id, None, "{rows:?}");
    assert_eq!(rows[0].session_id, None, "{rows:?}");
    assert_eq!(rows[0].network_class, "manual", "{rows:?}");
    // The agent turn ended at the pause: a STOP_FAILURE the pause itself
    // stored, stamped before Resume.
    let db = daemon.shutdown_and_open_db();
    let ended: Vec<i64> = db
        .prepare(
            "SELECT timestamp_ms FROM traction_event
             WHERE event_type = 'STOP_FAILURE' AND session_id = 's'",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert!(ended[0] < resumed, "{ended:?} vs {resumed}");
}

#[test]
fn entering_a_pause_aborts_the_open_timer_of_every_session_at_the_pause_time() {
    let mut daemon = TestDaemon::start();
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    prompt(&daemon, "open-a", &repo);
    prompt(&daemon, "open-b", &repo);
    prompt(&daemon, "done", &repo);
    stop_hook(&daemon, "done", &repo);
    tick();
    let before = wall_ms();
    let status = daemon.pause_device(None);
    let from = status.from_ms.expect("a running span has a start");
    assert!(from >= before, "{from} vs {before}");
    // Pausing again is not an entry: nothing more is aborted.
    daemon.pause_device(None);
    daemon.resume_device();
    let db = daemon.shutdown_and_open_db();
    let ends: Vec<(String, i64)> = db
        .prepare(
            "SELECT session_id, timestamp_ms FROM traction_event
             WHERE event_type = 'STOP_FAILURE' ORDER BY session_id",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        ends,
        vec![("open-a".to_owned(), from), ("open-b".to_owned(), from)]
    );
}

// --- Presence --------------------------------------------------------------

#[test]
fn no_presence_minute_overlaps_a_device_pause_and_minutes_resume_after_it() {
    const MINUTE_MS: i64 = 360;
    let daemon = TestDaemon::start_with(|config| {
        config.presence.subslot = Duration::from_millis(60);
        config.writer.commit_interval = Duration::from_millis(40);
    });
    let live = daemon.live_db();
    let minutes = |db: &Connection| -> Vec<i64> {
        let mut stmt = db
            .prepare("SELECT minute_start_ms FROM presence_minute ORDER BY minute_start_ms")
            .unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    poll_until(WAIT, "a presence minute before the pause", || {
        (!minutes(&live).is_empty()).then_some(())
    });
    let from = daemon.pause_device(None).from_ms.unwrap();
    sleep(Duration::from_millis(2_000));
    let until = wall_ms();
    daemon.resume_device();
    poll_until(WAIT, "a presence minute after the pause", || {
        minutes(&live)
            .iter()
            .any(|start| *start >= until)
            .then_some(())
    });
    let all = minutes(&live);
    assert!(
        all.iter().any(|start| *start + MINUTE_MS <= from),
        "{all:?}"
    );
    for start in &all {
        let overlaps = *start < until && *start + MINUTE_MS > from;
        assert!(
            !overlaps,
            "minute {start} overlaps the pause {from}..{until}: {all:?}"
        );
    }
}

// --- Restart ---------------------------------------------------------------

#[test]
fn a_two_hour_pause_survives_a_daemon_restart_and_resume_closes_it() {
    let daemon = TestDaemon::start();
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    let paused = daemon.pause_device(Some(TWO_HOURS_MS));
    let until = paused.from_ms.unwrap() + TWO_HOURS_MS;
    assert_eq!((paused.paused, paused.until_ms), (true, Some(until)));
    let mut daemon = daemon.restart();
    let status = daemon.device_status();
    assert_eq!(
        (status.paused, status.from_ms, status.until_ms),
        (true, paused.from_ms, Some(until))
    );
    tick();
    prompt(&daemon, "s", &repo);
    assert!(!daemon.resume_device().paused);
    tick();
    prompt(&daemon, "s", &repo);
    let db = daemon.shutdown_and_open_db();
    assert_eq!(types(&db), vec!["PROMPT_SUBMIT"]);
    let rows = spans(&db);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        (rows[0].0, rows[0].1),
        (paused.from_ms.unwrap(), Some(until))
    );
    assert!(rows[0].2.is_some_and(|resumed| resumed < until), "{rows:?}");
}

#[test]
fn a_pause_whose_planned_end_passed_while_the_daemon_was_down_is_closed_on_restart() {
    let mut daemon = TestDaemon::start();
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    let until = daemon
        .pause_device(Some(700))
        .until_ms
        .expect("a planned end");
    daemon.shutdown();
    sleep(Duration::from_millis(900));
    let mut daemon = daemon.restart();
    let status = daemon.device_status();
    assert!(!status.paused, "{status:?}");
    prompt(&daemon, "s", &repo);
    tick();
    // A Pause now starts a fresh span; the expired row was closed first.
    let second = daemon.pause_device(None);
    assert!(second.paused && second.from_ms > Some(until));
    let db = daemon.shutdown_and_open_db();
    assert_eq!(types(&db), vec!["PROMPT_SUBMIT", "STOP_FAILURE"]);
    let rows = spans(&db);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0].2, Some(until), "the expired span closes at its end");
    assert_eq!(rows[1].2, None);
    let open: i64 = db
        .query_row(
            "SELECT count(*) FROM device_pause WHERE resumed_ms IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(open, 1);
}

#[test]
fn repeating_pause_replaces_the_end_and_resume_when_not_paused_changes_nothing() {
    let mut daemon = TestDaemon::start();
    let none = daemon.resume_device();
    assert!(!none.paused);
    let one = daemon.pause_device(Some(60_000));
    let before = wall_ms();
    let two = daemon.pause_device(Some(120_000));
    assert_eq!(one.from_ms, two.from_ms, "one span, not two");
    // A repeat ends `length` after the repeat, not after the span began.
    assert!(two.until_ms >= Some(before + 120_000), "{two:?}");
    assert!(two.until_ms <= Some(wall_ms() + 120_000), "{two:?}");
    assert_eq!(daemon.device_status(), two);
    let open = daemon.pause_device(None);
    assert_eq!((open.from_ms, open.until_ms), (one.from_ms, None));
    daemon.resume_device();
    assert!(!daemon.resume_device().paused);
    let db = daemon.shutdown_and_open_db();
    let rows = spans(&db);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0].0, rows[0].1), (one.from_ms.unwrap(), None));
    assert!(rows[0].2.is_some());
}

// --- Tailers ---------------------------------------------------------------

fn iso(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let in_day = ms.rem_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        in_day / 3_600_000,
        in_day / 60_000 % 60,
        in_day / 1000 % 60,
        in_day % 1000
    )
}

fn prompt_line(session: &str, n: u32, ts_ms: i64, cwd: &Path) -> String {
    json!({
        "type": "user",
        "message": { "role": "user", "content": "please do the thing" },
        "uuid": format!("00000000-0000-4000-8000-{n:012}"),
        "timestamp": iso(ts_ms),
        "cwd": path_str(cwd),
        "sessionId": session,
    })
    .to_string()
}

fn transcript_path(home: &Path, session: &str) -> PathBuf {
    let folder = home.join(".claude").join("projects").join("-code-app");
    fs::create_dir_all(&folder).expect("slug folder");
    folder.join(format!("{session}.jsonl"))
}

fn append_line(path: &Path, line: &str) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("open transcript");
    writeln!(file, "{line}").expect("append");
}

fn wait_for_tailer(db: &Connection, path: &Path) {
    let len = i64::try_from(fs::metadata(path).expect("transcript").len()).expect("fits");
    poll_until(WAIT, "the tailer to reach the end of the file", || {
        let offset: Option<i64> = db
            .query_row(
                "SELECT \"offset\" FROM transcript_offset WHERE path = ?1",
                [path_str(path)],
                |row| row.get(0),
            )
            .ok();
        (offset == Some(len)).then_some(())
    });
}

fn tailed_prompts(db: &Connection) -> Vec<i64> {
    let mut stmt = db
        .prepare(
            "SELECT timestamp_ms FROM traction_event
             WHERE event_type = 'PROMPT_SUBMIT' ORDER BY timestamp_ms",
        )
        .unwrap();
    stmt.query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn fast(config: &mut DaemonConfig) {
    config.writer.commit_interval = Duration::from_millis(50);
}

#[test]
fn a_tailer_line_written_during_the_pause_is_never_stored_not_even_after_resume() {
    let daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = fixtures::repo(&home.join("code/app"), None);
    let session = "2f1c8a54-0000-4000-8000-0000000000aa";
    let path = transcript_path(&home, session);
    let db = daemon.live_db();

    daemon.pause_device(None);
    tick();
    append_line(&path, &prompt_line(session, 1, wall_ms(), &repo));
    // The tailer keeps advancing through the pause...
    wait_for_tailer(&db, &path);
    assert_eq!(tailed_prompts(&db), Vec::<i64>::new());
    tick();
    daemon.resume_device();
    let resumed = wall_ms();
    sleep(Duration::from_millis(600));
    // ...and nothing is replayed on Resume.
    assert_eq!(tailed_prompts(&db), Vec::<i64>::new());
    tick();
    append_line(&path, &prompt_line(session, 2, wall_ms(), &repo));
    wait_for_tailer(&db, &path);
    let prompts = poll_until(WAIT, "the line after Resume", || {
        let prompts = tailed_prompts(&db);
        (!prompts.is_empty()).then_some(prompts)
    });
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    assert!(prompts[0] >= resumed, "{prompts:?} vs {resumed}");
}

#[test]
fn a_tailer_line_read_after_a_restart_inside_the_pause_is_never_stored() {
    let daemon = TestDaemon::start_with(fast);
    let home = daemon.home();
    let repo = fixtures::repo(&home.join("code/app"), None);
    let session = "2f1c8a54-0000-4000-8000-0000000000bb";
    let path = transcript_path(&home, session);
    daemon.pause_device(Some(TWO_HOURS_MS));
    // Written while the daemon is down, stamped inside the pause.
    let mut daemon = daemon;
    daemon.shutdown();
    append_line(&path, &prompt_line(session, 1, wall_ms(), &repo));
    daemon.restart_in_place(fast);
    let db = daemon.live_db();
    wait_for_tailer(&db, &path);
    assert!(daemon.device_status().paused);
    assert_eq!(tailed_prompts(&db), Vec::<i64>::new());
    tick();
    daemon.resume_device();
    sleep(Duration::from_millis(600));
    assert_eq!(tailed_prompts(&db), Vec::<i64>::new());
}

// --- Session Pause together ------------------------------------------------

#[test]
fn either_pause_drops_an_event_and_resuming_one_does_not_resume_the_other() {
    let mut daemon = TestDaemon::start();
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    command(&daemon, "s", &repo, "/stop-track", PAUSED);
    tick();
    daemon.pause_device(None);
    tick();
    prompt(&daemon, "s", &repo);
    prompt(&daemon, "t", &repo);
    tick();
    daemon.resume_device();
    tick();
    // Device Pause is over, Session Pause is not: `s` stays dropped, `t`
    // (never session-paused) is recorded again.
    prompt(&daemon, "s", &repo);
    prompt(&daemon, "t", &repo);
    tick();
    command(&daemon, "s", &repo, "/resume-track", RESUMED);
    prompt(&daemon, "s", &repo);
    let db = daemon.shutdown_and_open_db();
    assert_eq!(
        stored(&db),
        vec![
            ("t".into(), "PROMPT_SUBMIT".into(), "harness_hook".into()),
            ("s".into(), "PROMPT_SUBMIT".into(), "harness_hook".into()),
        ]
    );
}

#[test]
fn a_session_under_session_pause_stores_no_stop_failure_when_a_device_pause_begins() {
    let mut daemon = TestDaemon::start();
    let repo = fixtures::repo(&daemon.home().join("repo"), None);
    prompt(&daemon, "s", &repo);
    command(&daemon, "s", &repo, "/stop-track", PAUSED);
    tick();
    daemon.pause_device(None);
    let db = daemon.shutdown_and_open_db();
    assert_eq!(types(&db), vec!["PROMPT_SUBMIT"]);
}

// --- Frames ----------------------------------------------------------------

/// A Device Pause takes no screenshot at all. Where the OS forbids real
/// grabs (macOS without Screen Recording) the scheduler never grabs either
/// way and only the gate's unit test (`grab_allowed`) proves the rule; on
/// Linux (Xvfb) and Windows the same setup grabs for real once resumed, so
/// the zero before it is not vacuous.
#[test]
fn no_frame_is_grabbed_while_a_device_pause_runs_and_one_is_after_resume() {
    if cfg!(target_os = "linux") && std::env::var_os("DISPLAY").is_none() {
        assert!(std::env::var_os("CI").is_none(), "CI runs under Xvfb");
        eprintln!("SKIPPED (no X display)");
        return;
    }
    #[cfg(any(target_os = "linux", windows))]
    let _window = common::focus_window::FocusedWindow::open(
        &common::focus_window::EDITOR,
        Some(CAPTURABLE_TITLE),
    );
    let mut daemon = TestDaemon::start_with(|c| {
        common::live_frames(c);
        c.capture.program = Some(env!("CARGO_BIN_EXE_traction-daemon").into());
        c.capture.interval_override = Some(Duration::from_millis(300));
        c.capture.min_gap = Duration::from_millis(1);
        c.capture.active_window = Duration::from_secs(100 * 365 * 86_400);
    });
    let dir = daemon.data_dir().to_path_buf();
    daemon.pause_device(None);
    traction_daemon::enable_visual_proof(&dir).unwrap();
    {
        let db = Connection::open(dir.join(traction_daemon::DB_FILE)).unwrap();
        common::chain::event(&db, 1, common::chain::ALPHA, wall_ms() as u64);
    }
    let frames = |dir: &Path| -> i64 {
        Connection::open(dir.join(traction_daemon::DB_FILE))
            .and_then(|db| db.query_row("SELECT count(*) FROM frame", [], |r| r.get(0)))
            .unwrap_or(0)
    };
    // Dozens of schedule slots pass (and the scheduler's idle wait is 5 s).
    sleep(Duration::from_secs(7));
    // The zero below is the pause's doing: the policy would capture this
    // window right now (a Project is active, the editor has focus).
    #[cfg(any(target_os = "linux", windows))]
    assert!(
        matches!(policy_now(&dir), traction_daemon::Decision::Allow(_)),
        "the control window is not capturable even before Resume; {}",
        diagnosis(&dir)
    );
    assert_eq!(frames(&dir), 0, "a Frame was grabbed during the pause");
    // No child wrote a Vault file either, committed or not.
    assert_eq!(
        screenshots(&dir),
        0,
        "a screenshot was taken during the pause"
    );
    daemon.resume_device();
    #[cfg(any(target_os = "linux", windows))]
    {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while frames(&dir) == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "no Frame within 60 s after Resume (the control); {}",
                diagnosis(&dir)
            );
            sleep(Duration::from_millis(200));
        }
    }
    daemon.shutdown();
}

/// Files in the Vault besides its key: Frame files, finished or partial.
fn screenshots(dir: &Path) -> usize {
    fs::read_dir(dir.join(traction_daemon::VAULT_DIR)).map_or(0, |entries| {
        entries
            .filter_map(Result::ok)
            .filter(|e| e.file_name() != traction_daemon::VAULT_KEY_FILE)
            .count()
    })
}

#[cfg(any(target_os = "linux", windows))]
const CAPTURABLE_TITLE: &str = "main.rs - project - Visual Studio Code";

/// The policy's answer for the real focused window, with the daemon's own
/// activity reading.
#[cfg(any(target_os = "linux", windows))]
fn policy_now(dir: &Path) -> traction_daemon::Decision {
    let activity =
        traction_daemon::read_activity(dir, wall_ms() as u64, Duration::from_secs(365 * 86_400));
    traction_daemon::decide(activity, traction_daemon::current_focus_snapshot())
}

/// What a failed control saw, for its message: the daemon's own activity
/// reading, the policy on the real focused window, the Frame rows, the
/// Vault files (a file with no row means the daemon dropped a `written`
/// report), and what a real capture child answers on the current focus,
/// unchained and then chained on its own dHash as the daemon chains them.
#[cfg(any(target_os = "linux", windows))]
fn diagnosis(dir: &Path) -> String {
    let activity =
        traction_daemon::read_activity(dir, wall_ms() as u64, Duration::from_secs(365 * 86_400));
    let frames: i64 = Connection::open(dir.join(traction_daemon::DB_FILE))
        .and_then(|db| db.query_row("SELECT count(*) FROM frame", [], |r| r.get(0)))
        .unwrap_or(-1);
    let vault_files = screenshots(dir);
    let (first, dhash) = direct_capture(dir, None);
    let (chained, _) = direct_capture(dir, dhash.as_deref());
    format!(
        "activity {activity:?}; policy on the focused window {:?}; {frames} frame row(s); \
         {vault_files} Vault Frame file(s) before probing; a direct capture child reports {first}, \
         and chained on its dHash {chained}",
        policy_now(dir)
    )
}

/// One real capture child on the current focus: its status line and its
/// dHash, if it reported one.
#[cfg(any(target_os = "linux", windows))]
fn direct_capture(dir: &Path, prev_dhash: Option<&str>) -> (String, Option<String>) {
    let Some(focus) = traction_daemon::current_focus() else {
        return ("no focus".to_owned(), None);
    };
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_traction-daemon"))
        .args(["capture-frame", "--data-dir"])
        .arg(dir)
        .args(["--display", &focus.display])
        .args(["--prev-dhash", prev_dhash.unwrap_or("none")])
        .args(["--trigger", "scheduled", "--scheduled-at-ms", "none"])
        .args(["--nonce-id", "none", "--expect-focus", &focus.token])
        .output();
    match out {
        Ok(out) => {
            let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            let dhash = serde_json::from_str::<Value>(&line)
                .ok()
                .and_then(|v| v.get("dhash")?.as_str().map(str::to_owned));
            (line, dhash)
        }
        Err(e) => (format!("not run: {e}"), None),
    }
}

/// The copied test binary runs this as the Windows helper window (see
/// `common::focus_window`); in a normal run it returns at once.
#[cfg(windows)]
#[test]
fn focus_window_helper() {
    common::focus_window::helper_main();
}
