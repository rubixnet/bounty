//! Seam: Step 5 red-team attack 1, a scripted OpenCode prompt loop, on the
//! host OS (spec 5c). A script feeds prompts to a REAL `opencode` (with the
//! real Traction plugin, installed as `install opencode` does) in a loop with
//! no human input; the real daemon records the loop through its real bus, and
//! the real finalizer seals it into signed Work Buckets.
//!
//! The LLM is a local OpenAI-compatible test server (an external service),
//! OpenCode runs in a temp sandbox (never the user's config or auth). Time is
//! compressed by re-timing the loop's REAL recorded events to a prompt every
//! three minutes over hours (see `common/opencode_loop.rs` for why and how).
//!
//! Without `opencode` on PATH the test prints
//! `SKIPPED (attack 1 scripted opencode loop): reason=<code>`;
//! `TRACTION_REQUIRE_OPENCODE=1` (set in Linux CI) turns that into a failure.
//!
//! The server half (pins, colour, first paint) is
//! `crates/traction-server/tests/redteam_attack1.rs` (Linux CI, Postgres).

mod common;

use std::path::Path;
use std::time::Duration;

use common::TestDaemon;
use common::opencode_loop::*;
use rusqlite::Connection;
use traction_core::TRACTION_RULES_2;
use traction_daemon::{DB_FILE, finalize_settled};

const MIN: u64 = 60_000;
/// Real `opencode run`s (a few seconds each once warm).
const REAL_TURNS: usize = 6;
const HOURS_MINUTES: u64 = 3 * 60;

fn wall_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn count(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[derive(Debug)]
struct Bucket {
    minute_start_ms: i64,
    human_active_sec: i64,
    agent_compute_sec: i64,
    idle_autonomous_sec: i64,
    injected: bool,
    credit: i64,
    file_mutations: Option<i64>,
}

fn buckets(dir: &Path, project: &str) -> Vec<Bucket> {
    let db = Connection::open(dir.join(DB_FILE)).unwrap();
    db.prepare(
        "SELECT minute_start_ms, human_active_sec, agent_compute_sec,
                idle_autonomous_sec, injected_hid_detected, struggle_credit_sec,
                file_mutations
         FROM work_bucket WHERE project_id = ?1 ORDER BY minute_start_ms",
    )
    .unwrap()
    .query_map([project], |r| {
        Ok(Bucket {
            minute_start_ms: r.get(0)?,
            human_active_sec: r.get(1)?,
            agent_compute_sec: r.get(2)?,
            idle_autonomous_sec: r.get(3)?,
            injected: r.get(4)?,
            credit: r.get(5)?,
            file_mutations: r.get(6)?,
        })
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

#[test]
fn attack1_a_real_opencode_prompt_loop_is_unverified_autonomous_time_with_no_credit() {
    let Some(program) = opencode_or_skip("attack 1 scripted opencode loop") else {
        return;
    };
    let llm = LlmServer::start();
    let mut daemon = TestDaemon::start_with(|config| {
        config.finalizer.enabled = false;
        config.presence.enabled = false;
        config.commits.enabled = false;
        config.writer.commit_interval = Duration::from_millis(50);
    });
    let sandbox = OpencodeSandbox::new(
        program,
        &daemon.home(),
        &llm,
        daemon.addr().port(),
        daemon.data_dir(),
    );
    let project = daemon.dir_id(&sandbox.project_dir);

    // The attack: a script feeds prompts to the real OpenCode, no human.
    for n in 0..REAL_TURNS {
        sandbox.run_prompt(&loop_prompt(n));
    }
    assert!(
        llm.agent_requests
            .load(std::sync::atomic::Ordering::Relaxed)
            >= REAL_TURNS,
        "the real OpenCode called the LLM for every prompt"
    );
    // The real plugin's posts reach the real daemon as real events.
    let live = daemon.live_db();
    common::poll_until(
        Duration::from_secs(30),
        "the loop's TURN_END events",
        || {
            (count(
                &live,
                "SELECT count(*) FROM traction_event
             WHERE harness_id = 'opencode' AND event_type = 'TURN_END'",
            ) >= REAL_TURNS as i64)
                .then_some(())
        },
    );
    drop(live);
    let db = daemon.shutdown_and_open_db();
    for kind in ["PROMPT_SUBMIT", "TOOL_PRE", "TOOL_POST", "TURN_END"] {
        let n = count(
            &db,
            &format!(
                "SELECT count(*) FROM traction_event
                 WHERE harness_id = 'opencode' AND event_type = '{kind}'"
            ),
        );
        assert!(n >= REAL_TURNS as i64, "{kind}: {n}");
    }
    assert_eq!(
        count(
            &db,
            &format!("SELECT count(*) FROM project WHERE project_id = '{project}'")
        ),
        1,
        "the loop's folder is a tracked Project"
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM traction_event WHERE event_type = 'FILE_MUTATION'"
        ),
        0,
        "the loop edits nothing"
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM traction_event WHERE attribution_source = 'file_watcher'
             OR harness_id IS NULL"
        ),
        0,
        "no Manual Work and no human input"
    );
    drop(db);

    // Compress hours: the real events, re-timed.
    let start = (wall_ms() - (HOURS_MINUTES + 10) * MIN) / MIN * MIN;
    {
        let db = Connection::open(daemon.data_dir().join(DB_FILE)).unwrap();
        let turns = compress_loop(&db, &project, start, HOURS_MINUTES);
        assert_eq!(turns, HOURS_MINUTES / 3);
        insert_idle_minutes(&db, start, HOURS_MINUTES);
    }
    let sealed = finalize_settled(
        daemon.data_dir(),
        start
            + HOURS_MINUTES * MIN
            + TRACTION_RULES_2.bucket_settle_ms
            + TRACTION_RULES_2.context_fwd_ms()
            + 2 * MIN,
    )
    .unwrap();
    assert!(sealed > 0, "the finalizer sealed the minutes");

    let rows = buckets(daemon.data_dir(), &project);
    assert!(rows.len() as u64 >= HOURS_MINUTES - 2, "{}", rows.len());
    assert!(rows.iter().all(|b| !b.injected), "{rows:?}");
    assert_eq!(
        rows.iter().map(|b| b.human_active_sec).sum::<i64>(),
        0,
        "no human at the keyboard: no Human Active Time"
    );
    assert_eq!(
        rows.iter().map(|b| b.credit).sum::<i64>(),
        0,
        "no Outcome Anchor, no Credited Time: {rows:?}"
    );
    let agent: i64 = rows.iter().map(|b| b.agent_compute_sec).sum();
    let unverified: i64 = rows.iter().map(|b| b.idle_autonomous_sec).sum();
    assert!(agent > 0, "the loop is Agent Compute");
    // Every prompt keeps the next 90 s verified; the rest of each two and a
    // half minute turn runs with nobody there: Unverified Autonomous Time.
    assert!(
        unverified * 3 >= agent,
        "Unverified Autonomous Time {unverified} s of {agent} s Agent Compute"
    );
    // One unbroken Zero-Change Stretch of agent work with no change
    // evidence (the server's `zero_change_stretch_minutes` default is 30).
    let mut run = 0;
    let mut longest = 0;
    let mut previous = None;
    for b in &rows {
        let adjacent = previous.is_none_or(|p| b.minute_start_ms == p + MIN as i64);
        previous = Some(b.minute_start_ms);
        if !adjacent {
            run = 0;
        }
        if b.human_active_sec + b.agent_compute_sec > 0 && b.file_mutations == Some(0) {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    assert!(longest >= 30, "longest zero-change run {longest}: {rows:?}");

    // Zero raw content: no prompt text anywhere in the data folder.
    let bytes = folder_bytes(daemon.data_dir());
    assert!(!contains(&bytes, PROMPT_CANARY), "prompt text was stored");
    assert!(
        !contains(&bytes, "next item in TODO.txt"),
        "prompt text was stored"
    );
}
