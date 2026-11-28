//! What may start a capture, and how often (spec S2, Q4 and Q10).
//!
//! - [`read_activity`]: whether a Project is active and whether a session is
//!   paused, read from SQLite read-only (the capture thread never writes).
//! - [`EventTriggers`]: new `PROMPT_SUBMIT` (the turn's start: the human
//!   submitted a prompt, `docs/goal.md`'s `TURN_START`) and `TOOL_FAIL`
//!   events, seen by polling the event table (no new channel into the
//!   Router).
//! - [`RateFloor`]: the one shared floor under every trigger.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use traction_core::FrameTrigger;

use super::policy::Activity;
use crate::storage::DB_FILE;

fn open(data_dir: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(
        data_dir.join(DB_FILE),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_secs(2))?;
    Ok(conn)
}

fn ms(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// What the database says about the work at `now_ms`. Unreadable is
/// inactive (fail closed).
///
/// - **Active**: a `FILE_MUTATION` or Harness event for a Project within
///   `window`.
/// - **Paused**: a session that is paused right now (`/stop-track`, an open
///   `session_pause` span) either began its pause within `window` or had
///   events within `window`. Stored events stop while a session is paused,
///   so its earlier activity is what identifies it.
pub fn read_activity(data_dir: &Path, now_ms: u64, window: Duration) -> Activity {
    let since = ms(now_ms.saturating_sub(u64::try_from(window.as_millis()).unwrap_or(u64::MAX)));
    let read = || -> rusqlite::Result<Activity> {
        let conn = open(data_dir)?;
        let project_active = conn.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM traction_event
                 WHERE timestamp_ms >= ?1 AND project_id IS NOT NULL
                   AND (event_type = 'FILE_MUTATION' OR harness_id IS NOT NULL))",
            [since],
            |row| row.get(0),
        )?;
        let paused = conn.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM session_pause p
                 WHERE p.to_ms IS NULL AND (
                     p.from_ms >= ?1
                     OR EXISTS (
                         SELECT 1 FROM traction_event e
                         WHERE e.harness_id = p.harness_id AND e.session_id = p.session_id
                           AND e.timestamp_ms >= ?1)))",
            [since],
            |row| row.get(0),
        )?;
        Ok(Activity {
            project_active,
            paused,
        })
    };
    read().unwrap_or(Activity {
        project_active: false,
        paused: true,
    })
}

/// Polls for new `PROMPT_SUBMIT` (turn start) and `TOOL_FAIL` events.
#[derive(Debug)]
pub struct EventTriggers {
    cursor_ms: u64,
}

impl EventTriggers {
    /// Starts at `now_ms`: nothing stored earlier is a trigger.
    pub fn new(now_ms: u64) -> Self {
        Self { cursor_ms: now_ms }
    }

    /// The trigger of the newest fresh event since the last poll, if any.
    /// Events older than `freshness` when seen (a backfilled transcript)
    /// move the cursor but trigger nothing.
    pub fn poll(
        &mut self,
        data_dir: &Path,
        now_ms: u64,
        freshness: Duration,
    ) -> Option<FrameTrigger> {
        let fresh_after = now_ms.saturating_sub(u64::try_from(freshness.as_millis()).unwrap_or(0));
        let read = || -> rusqlite::Result<Vec<(String, i64)>> {
            let conn = open(data_dir)?;
            let mut stmt = conn.prepare(
                "SELECT event_type, timestamp_ms FROM traction_event
                 WHERE timestamp_ms > ?1 AND project_id IS NOT NULL
                   AND event_type IN ('PROMPT_SUBMIT', 'TOOL_FAIL')
                 ORDER BY timestamp_ms",
            )?;
            stmt.query_map([ms(self.cursor_ms)], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        };
        let events = read().ok()?;
        let mut trigger = None;
        for (kind, timestamp) in events {
            let timestamp = u64::try_from(timestamp).unwrap_or(0);
            self.cursor_ms = self.cursor_ms.max(timestamp);
            if timestamp >= fresh_after {
                trigger = match kind.as_str() {
                    "TOOL_FAIL" => Some(FrameTrigger::ToolFail),
                    _ => Some(FrameTrigger::TurnStart),
                };
            }
        }
        trigger
    }
}

/// One floor shared by every trigger: at most one capture attempt per `gap`.
#[derive(Debug)]
pub struct RateFloor {
    gap_ms: u64,
    last_ms: Option<u64>,
}

impl RateFloor {
    pub fn new(gap: Duration) -> Self {
        Self {
            gap_ms: u64::try_from(gap.as_millis()).unwrap_or(u64::MAX),
            last_ms: None,
        }
    }

    /// Whether an attempt at `now_ms` is allowed; if so it is recorded.
    pub fn admit(&mut self, now_ms: u64) -> bool {
        if self
            .last_ms
            .is_some_and(|last| now_ms.saturating_sub(last) < self.gap_ms)
        {
            return false;
        }
        self.last_ms = Some(now_ms);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_floor_holds_across_every_trigger() {
        let mut floor = RateFloor::new(Duration::from_secs(20));
        assert!(floor.admit(100_000), "the first attempt");
        assert!(!floor.admit(100_001), "a second trigger right after");
        assert!(!floor.admit(119_999), "still inside the gap");
        assert!(floor.admit(120_000), "exactly one gap later");
        assert!(!floor.admit(139_999));
        assert!(floor.admit(140_000));
    }

    #[test]
    fn a_refused_attempt_does_not_move_the_floor() {
        let mut floor = RateFloor::new(Duration::from_secs(20));
        assert!(floor.admit(0));
        assert!(!floor.admit(19_000));
        assert!(
            floor.admit(20_000),
            "measured from the last admitted attempt"
        );
    }
}
