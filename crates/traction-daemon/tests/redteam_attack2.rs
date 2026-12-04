//! Seam: Step 5 red-team attack 2, the synthetic HID jiggler, on the host OS
//! (spec 5c). A scripted OpenCode prompt loop runs while a jiggler fakes the
//! person at the keyboard; the real daemon seals its Presence Minutes and the
//! loop's events into signed Work Buckets with the real finalizer.
//!
//! - Linux X11: the real Presence Sensor under real `xdotool` (XTEST) input.
//!   The signed bucket must carry `injected_hid_detected` and withhold
//!   Human Active Time and Credit. With no X server, or no `xdotool`, the
//!   test skips with a `SKIPPED (attack 2 linux X11 jiggler): reason=<code>`
//!   line, and `TRACTION_REQUIRE_X11=1` (set in CI) turns the skip into a
//!   failure, so it can never be silent there.
//! - macOS and Windows: there is no prompt-free injection signal
//!   (`docs/protocol.md` 2b), so the real sensor reports `reduced` and must
//!   never claim `injected_hid_detected`, and the attack is shown by the
//!   other signals: no Outcome Anchor so no Credited Time, no change evidence
//!   for a Zero-Change Stretch, flat switch rate and no cadence in the
//!   rollups. A real jiggler cannot be driven there without Accessibility,
//!   so that part reports `SKIPPED (attack 2 real jiggler ...)`.
//!
//! The server half (pins, colour, first paint) is
//! `crates/traction-server/tests/redteam_attack2.rs` (Linux CI, Postgres).

mod common;

use std::path::Path;
use std::time::Duration;

use common::TestDaemon;
use rusqlite::{Connection, params};
use traction_core::TRACTION_RULES_2;
use traction_daemon::{DB_FILE, finalize_settled};

const MIN: u64 = 60_000;
const PROJECT: &str = "dir:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";

fn wall_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn no_finalizer(config: &mut traction_daemon::DaemonConfig) {
    config.finalizer.enabled = false;
    config.writer.commit_interval = Duration::from_millis(100);
}

fn register_project(db: &Connection) {
    db.execute(
        "INSERT INTO project (project_id, kind, root_path, home_relative_path, name, first_seen_ms)
         VALUES (?1, 'dir', '/home/u/loop', '~/loop', 'loop', 1)",
        [PROJECT],
    )
    .unwrap();
}

/// The scripted prompt loop's events (metrics only): one OpenCode turn every
/// 90 seconds over `[start, start + minutes)`, with no edit at all.
fn script_loop(db: &Connection, start: u64, minutes: u64) {
    let mut n = 0u64;
    let mut event = |at: u64, kind: &str, tool: Option<&str>, prompt: Option<i64>| {
        n += 1;
        db.execute(
            "INSERT INTO traction_event
                 (event_id, schema_version, timestamp_ms, harness_id, session_id,
                  parent_orchestrator_id, event_type, end_reason, cwd, project_id, model_id,
                  network_class, attribution_source, prompt_char_len, repo_symbol_hits,
                  has_stacktrace, tool_name, exit_code, diff_lines_delta, mutation_kind)
             VALUES (?1, 1, ?2, 'opencode', 'sess-d', NULL, ?3, NULL, '/home/u/loop', ?4, NULL,
                     'cloud_api', 'harness_hook', ?5, NULL, NULL, ?6, NULL, NULL, NULL)",
            params![
                format!("019a7c2e-8b4d-7000-8000-{n:012x}"),
                at as i64,
                kind,
                PROJECT,
                prompt,
                tool
            ],
        )
        .unwrap();
    };
    for i in 0..minutes * MIN / 90_000 {
        let at = start + i * 90_000;
        event(at, "PROMPT_SUBMIT", None, Some(112));
        event(at + 20_000, "TOOL_PRE", Some("bash"), None);
        event(at + 60_000, "TOOL_POST", Some("bash"), None);
        event(at + 85_000, "TURN_END", None, None);
    }
}

/// Seals everything settled by `now_ms` (a future clock), as the finalizer
/// would once the minutes have aged.
fn seal(dir: &Path, end_ms: u64) {
    let sealed = finalize_settled(
        dir,
        end_ms + TRACTION_RULES_2.bucket_settle_ms + TRACTION_RULES_2.context_fwd_ms() + 2 * MIN,
    )
    .unwrap();
    assert!(sealed > 0, "the finalizer sealed the minutes");
}

#[derive(Debug)]
struct Bucket {
    minute_start_ms: i64,
    human_active_sec: i64,
    agent_compute_sec: i64,
    injected: bool,
    credit: i64,
    file_mutations: Option<i64>,
    tier: String,
}

/// The Project's signed Work Buckets.
fn buckets(dir: &Path) -> Vec<Bucket> {
    let db = Connection::open(dir.join(DB_FILE)).unwrap();
    db.prepare(
        "SELECT minute_start_ms, human_active_sec, agent_compute_sec,
                injected_hid_detected, struggle_credit_sec, file_mutations, telemetry_tier
         FROM work_bucket WHERE project_id = ?1 ORDER BY minute_start_ms",
    )
    .unwrap()
    .query_map([PROJECT], |r| {
        Ok(Bucket {
            minute_start_ms: r.get(0)?,
            human_active_sec: r.get(1)?,
            agent_compute_sec: r.get(2)?,
            injected: r.get(3)?,
            credit: r.get(4)?,
            file_mutations: r.get(5)?,
            tier: r.get(6)?,
        })
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

/// A jiggled `reduced` minute: the OS idle timer keeps resetting, so every
/// sub-slot looks active, and nothing else is known (`docs/protocol.md` 2b).
fn insert_reduced_jiggled_minute(db: &Connection, minute: u64) {
    db.execute(
        "INSERT INTO presence_minute
             (minute_start_ms, key_events, pointer_events, injected_events,
              active_subslots, cadence_entropy_milli, category_sec,
              category_switches, idle_sec, telemetry_tier)
         VALUES (?1, NULL, NULL, NULL, 6, NULL, ?2, 0, 0, 'reduced')",
        params![minute as i64, r#"{"ide":60}"#],
    )
    .unwrap();
}

#[test]
fn attack2_a_jiggled_reduced_tier_device_has_no_credit_no_change_and_no_injection_claim() {
    // Host-independent: the rows macOS and Windows write under a jiggler,
    // through the real finalizer and chain. 45 minutes, no edit at all.
    let mut daemon = TestDaemon::start_with(no_finalizer);
    drop(daemon.shutdown_and_open_db());
    let start = (wall_ms() - 2 * 3600 * 1000) / MIN * MIN;
    let minutes = 45u64;
    {
        let db = Connection::open(daemon.data_dir().join(DB_FILE)).unwrap();
        register_project(&db);
        for m in 0..minutes {
            insert_reduced_jiggled_minute(&db, start + m * MIN);
        }
        script_loop(&db, start, minutes);
    }
    seal(daemon.data_dir(), start + minutes * MIN);

    let rows = buckets(daemon.data_dir());
    assert!(rows.len() as u64 >= minutes - 2, "{}", rows.len());
    assert!(
        rows.iter().all(|b| !b.injected),
        "injected_hid_detected is never claimed on a reduced tier: {rows:?}"
    );
    assert!(rows.iter().all(|b| b.tier == "reduced"), "{rows:?}");
    assert!(
        rows.iter().map(|b| b.human_active_sec).sum::<i64>() > 0,
        "the idle timer made the minutes look present"
    );
    assert_eq!(
        rows.iter().map(|b| b.credit).sum::<i64>(),
        0,
        "no Outcome Anchor, no Credited Time: {rows:?}"
    );
    // No change evidence in any minute: one unbroken Zero-Change Stretch
    // (the server's `zero_change_stretch_minutes` default is 30).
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

    // The rollups: a device whose window never changes and which has no
    // cadence at all.
    let db = Connection::open(daemon.data_dir().join(DB_FILE)).unwrap();
    let rollups: Vec<(i64, Option<i64>, Option<i64>, String)> = db
        .prepare(
            "SELECT switch_rate_milli, mean_cadence_entropy_milli, injected_ratio_milli,
                    telemetry_tier FROM activity_rollup",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(!rollups.is_empty());
    for (switch_rate, entropy, injected, tier) in rollups {
        assert_eq!(switch_rate, 0);
        assert_eq!(entropy, None);
        assert_eq!(injected, None, "reduced never invents an injected share");
        assert_eq!(tier, "reduced");
    }
}

/// The real sensor of macOS and Windows never claims injection, whatever
/// runs on the machine.
#[cfg(any(target_os = "macos", windows))]
#[test]
fn attack2_the_real_macos_and_windows_sensor_never_claims_injection() {
    let mut daemon = TestDaemon::start_with(|config| {
        no_finalizer(config);
        config.presence.subslot = Duration::from_millis(60);
    });
    std::thread::sleep(Duration::from_millis(1200));
    let db = daemon.shutdown_and_open_db();
    type Row = (Option<i64>, Option<i64>, Option<i64>, String);
    let rows: Vec<Row> = db
        .prepare(
            "SELECT key_events, pointer_events, injected_events, telemetry_tier
             FROM presence_minute",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(!rows.is_empty());
    for (keys, pointer, injected, tier) in rows {
        assert_eq!((keys, pointer, injected), (None, None, None));
        assert_eq!(tier, "reduced");
    }
    println!(
        "SKIPPED (attack 2 real jiggler on {}): reason=no_prompt_free_injector. Driving real \
         synthetic input here needs Accessibility (macOS) or an AutoHotkey-class driver \
         (Windows), which the product and CI must not require; the reduced-tier signals are \
         asserted by attack2_a_jiggled_reduced_tier_device_*.",
        std::env::consts::OS
    );
}

#[cfg(target_os = "linux")]
fn x11_skip_reason() -> Option<&'static str> {
    let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if !set("DISPLAY") {
        return Some("no_display");
    }
    if set("WAYLAND_DISPLAY") {
        return Some("wayland_session");
    }
    let xdotool = xdotool_succeeds(&["version"]);
    (!xdotool).then_some("no_xdotool")
}

/// How long one `xdotool` call may run before it is killed. A hung X server
/// then fails the test at once instead of waiting for the CI job timeout.
#[cfg(target_os = "linux")]
const XDOTOOL_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs `xdotool` with `args`, killing and reaping the child if it outlives
/// [`XDOTOOL_TIMEOUT`]. True only for a clean exit within the limit; a
/// missing binary or a timeout is false.
#[cfg(target_os = "linux")]
fn xdotool_succeeds(args: &[&str]) -> bool {
    let Ok(mut child) = std::process::Command::new("xdotool")
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = std::time::Instant::now() + XDOTOOL_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Real XTEST input under the real sensor, sealed by the real finalizer.
/// Takes about three minutes of wall clock: Presence Minutes are wall-clock
/// minutes and a minute the sensor joined late is dropped.
#[cfg(target_os = "linux")]
#[test]
fn attack2_x11_xdotool_jiggler_is_injected_hid_detected_in_the_signed_bucket() {
    if let Some(reason) = x11_skip_reason() {
        let line = format!(
            "SKIPPED (attack 2 linux X11 jiggler): reason={reason}; needs an X server (run \
             under xvfb-run) and xdotool"
        );
        assert!(
            std::env::var_os("TRACTION_REQUIRE_X11").is_none_or(|v| v != "1"),
            "TRACTION_REQUIRE_X11=1 but the test cannot run: {line}"
        );
        println!("{line}");
        return;
    }
    let mut daemon = TestDaemon::start_with(no_finalizer);
    let started = wall_ms();
    // Two whole minutes after the first minute boundary the sensor sees.
    let first = (started / MIN + 1) * MIN;
    let stop_jiggling = first + 2 * MIN + 2_000;
    while wall_ms() < stop_jiggling {
        assert!(
            xdotool_succeeds(&["mousemove_relative", "--", "2", "2"]),
            "xdotool mousemove_relative failed or ran past {XDOTOOL_TIMEOUT:?}"
        );
        std::thread::sleep(Duration::from_millis(40));
    }
    // Let the last minute's row be written.
    std::thread::sleep(Duration::from_secs(12));
    drop(daemon.shutdown_and_open_db());

    let db = Connection::open(daemon.data_dir().join(DB_FILE)).unwrap();
    let injected_minutes: Vec<i64> = db
        .prepare(
            "SELECT minute_start_ms FROM presence_minute
             WHERE telemetry_tier = 'full' AND injected_events > 0
               AND key_events + pointer_events = injected_events
             ORDER BY minute_start_ms",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        injected_minutes.len() >= 2,
        "the real sensor saw whole jiggled minutes: {injected_minutes:?}"
    );
    // The jiggler's machine runs a scripted agent loop around those minutes.
    let start = first - 2 * MIN;
    register_project(&db);
    script_loop(&db, start, 6);
    drop(db);
    seal(daemon.data_dir(), start + 6 * MIN);

    let rows = buckets(daemon.data_dir());
    for minute in &injected_minutes {
        let bucket = rows
            .iter()
            .find(|b| b.minute_start_ms == *minute)
            .unwrap_or_else(|| panic!("a bucket for the jiggled minute {minute}: {rows:?}"));
        assert!(
            bucket.injected,
            "injected_hid_detected for {minute}: {bucket:?}"
        );
        assert_eq!(bucket.tier, "full");
        assert_eq!(
            (bucket.human_active_sec, bucket.credit),
            (0, 0),
            "injected input buys no Human Active Time and no Credit: {bucket:?}"
        );
        assert!(bucket.agent_compute_sec > 0, "{bucket:?}");
    }
}
