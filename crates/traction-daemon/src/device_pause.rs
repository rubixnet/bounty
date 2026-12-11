//! Device Pause: one device-wide span (or several, over time) during which
//! nothing is recorded: no Harness event, no `FILE_MUTATION`, no Presence
//! Minute and no Frame grab.
//!
//! The Router owns the authoritative [`DevicePause`], seeded from the
//! `device_pause` table at startup and changed only by [`DevicePause::pause`]
//! and [`DevicePause::resume`], which return the writes to queue (through
//! the single writer). After every change it publishes the spans to a
//! [`DevicePauseHandle`], the cheap shared read handle used by the Router's
//! own checks, the presence loop and the capture scheduler.
//!
//! For historical replay, [`DevicePauseHandle::is_paused_at`] compares the
//! event's (or minute's) own timestamp with the spans, like Session Pause,
//! so an event stamped before the pause but routed after it is kept and one
//! stamped inside a span is dropped even when read after Resume or after a
//! restart. Live acquisition also checks the active pause.
//!
//! A span runs from `from_ms` to its effective end: the earlier of the
//! planned end (`until_ms`, `None` = until Resume) and an early Resume
//! (`resumed_ms`). A planned end that passed is simply a closed span, with
//! no timer needed, also when the daemon was down at the time. At most one
//! row is open (no `resumed_ms`); once its planned end has passed it is
//! closed in the table by the next Pause or Resume.

use std::sync::{Arc, Mutex, MutexGuard, RwLock};

/// One `device_pause` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DevicePauseRow {
    pub from_ms: i64,
    /// The planned end; `None` pauses until Resume.
    pub until_ms: Option<i64>,
    /// An early Resume; `None` while the row is open.
    pub resumed_ms: Option<i64>,
}

impl DevicePauseRow {
    /// The span's end: `None` while it has neither a planned end nor a
    /// Resume.
    fn end_ms(&self) -> Option<i64> {
        match (self.until_ms, self.resumed_ms) {
            (Some(until), Some(resumed)) => Some(until.min(resumed)),
            (until, resumed) => until.or(resumed),
        }
    }

    fn covers(&self, ts: i64) -> bool {
        self.from_ms <= ts && self.end_ms().is_none_or(|end| ts < end)
    }

    /// Open and not yet past its planned end at `now_ms`.
    fn active_at(&self, now_ms: i64) -> bool {
        self.resumed_ms.is_none() && self.until_ms.is_none_or(|until| now_ms < until)
    }
}

/// Where the device stands, as the bus will report it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DevicePauseStatus {
    pub paused: bool,
    /// The running span's start (only while paused).
    pub from_ms: Option<i64>,
    /// The running span's planned end (only while paused; `None` = until
    /// Resume).
    pub until_ms: Option<i64>,
}

impl DevicePauseStatus {
    const TRACKING: Self = Self {
        paused: false,
        from_ms: None,
        until_ms: None,
    };
}

/// The shared read side: every span, in start order.
#[derive(Debug, Clone, Default)]
pub struct DevicePauseHandle(Arc<Shared>);

#[derive(Debug, Default)]
struct Shared {
    rows: RwLock<Vec<DevicePauseRow>>,
    capture: Mutex<()>,
    upload: Mutex<()>,
}

impl DevicePauseHandle {
    /// Whether a span covered timestamp `ts_ms`.
    pub fn is_paused_at(&self, ts_ms: i64) -> bool {
        self.rows().iter().rev().any(|row| row.covers(ts_ms))
    }

    /// Checks the active pause independently of the live sample's timestamp.
    pub(crate) fn is_active(&self, now: i64) -> bool {
        self.rows().last().is_some_and(|r| r.active_at(now))
    }

    /// A new span invalidates in-flight work even after a quick Resume.
    pub(crate) fn tracking_epoch(&self, now: i64) -> Option<usize> {
        let rows = self.rows();
        (!rows.last().is_some_and(|r| r.active_at(now))).then_some(rows.len())
    }

    pub(crate) fn with_tracking_epoch<T>(
        &self,
        epoch: usize,
        now: i64,
        accept: impl FnOnce() -> T,
    ) -> Option<T> {
        let rows = self.rows();
        (rows.len() == epoch && !rows.last().is_some_and(|r| r.active_at(now))).then(accept)
    }

    pub(crate) fn capture_guard(&self) -> MutexGuard<'_, ()> {
        self.0.capture.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn upload_guard(&self) -> MutexGuard<'_, ()> {
        self.0.upload.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Called after publishing Pause, so workers entering after this
    /// barrier can only see the paused generation.
    pub(crate) fn await_quiescence(&self) {
        drop(self.capture_guard());
        drop(self.upload_guard());
    }

    /// Whether any span overlaps `[start_ms, end_ms)`: a Presence Minute
    /// that straddles a boundary is dropped, once the Router has published
    /// the span. A minute completed in the few milliseconds between the
    /// Pause request and that publication can still be stored (a race, not
    /// a guarantee).
    pub fn overlaps(&self, start_ms: i64, end_ms: i64) -> bool {
        self.rows()
            .iter()
            .rev()
            .any(|row| row.from_ms < end_ms && row.end_ms().is_none_or(|end| start_ms < end))
    }

    fn rows(&self) -> std::sync::RwLockReadGuard<'_, Vec<DevicePauseRow>> {
        // A poisoned lock still holds a consistent vector (it is replaced
        // whole): keep reading, so a panic elsewhere never un-pauses.
        self.0.rows.read().unwrap_or_else(|e| e.into_inner())
    }

    fn publish(&self, rows: &[DevicePauseRow]) {
        *self.0.rows.write().unwrap_or_else(|e| e.into_inner()) = rows.to_vec();
    }
}

/// What a command changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub status: DevicePauseStatus,
    /// Rows to upsert through the writer, in order.
    pub writes: Vec<DevicePauseRow>,
    /// A new span began: open windows and timers must close at its start.
    pub entered: bool,
}

#[derive(Debug)]
pub struct DevicePause {
    /// Every stored row, oldest first; only the last can be open.
    rows: Vec<DevicePauseRow>,
    handle: DevicePauseHandle,
}

impl DevicePause {
    /// Seeded with every stored row.
    pub fn new(mut rows: Vec<DevicePauseRow>) -> Self {
        rows.sort_by_key(|row| row.from_ms);
        let handle = DevicePauseHandle::default();
        handle.publish(&rows);
        Self { rows, handle }
    }

    pub fn handle(&self) -> DevicePauseHandle {
        self.handle.clone()
    }

    /// The running span at `now_ms`, if any.
    pub fn status(&self, now_ms: i64) -> DevicePauseStatus {
        match self.rows.last().filter(|row| row.active_at(now_ms)) {
            Some(row) => DevicePauseStatus {
                paused: true,
                from_ms: Some(row.from_ms),
                until_ms: row.until_ms,
            },
            None => DevicePauseStatus::TRACKING,
        }
    }

    /// Pauses at `now_ms` for `length_ms` (`None` = until Resume). The end
    /// is the committed start plus the length, so a start bumped off the
    /// previous span's key still gets the whole length. Repeating it while
    /// paused replaces the planned end (`now_ms + length_ms`) and keeps the
    /// span's start. A length that is not positive changes nothing.
    pub fn pause(&mut self, now_ms: i64, length_ms: Option<i64>) -> Applied {
        if length_ms.is_some_and(|length| length <= 0) {
            return self.nothing(now_ms);
        }
        let mut writes = Vec::new();
        let mut entered = false;
        if let Some(row) = self.rows.last_mut().filter(|row| row.active_at(now_ms)) {
            // A clock that stepped back never ends the span before it began.
            row.until_ms =
                length_ms.map(|length| now_ms.saturating_add(length).max(row.from_ms + 1));
            writes.push(*row);
        } else {
            writes.extend(self.close_expired());
            // A clock that stepped back, or a pause in the very millisecond
            // the previous one began, never reuses its start (the key).
            let from_ms = self
                .rows
                .last()
                .map_or(now_ms, |r| now_ms.max(r.from_ms + 1));
            let row = DevicePauseRow {
                from_ms,
                until_ms: length_ms.map(|length| from_ms.saturating_add(length)),
                resumed_ms: None,
            };
            self.rows.push(row);
            writes.push(row);
            entered = true;
        }
        self.handle.publish(&self.rows);
        Applied {
            status: self.status(now_ms),
            writes,
            entered,
        }
    }

    /// Ends the running span at `at_ms`. A no-op when not paused.
    pub fn resume(&mut self, at_ms: i64) -> Applied {
        let mut writes = Vec::new();
        if let Some(row) = self.rows.last_mut().filter(|row| row.active_at(at_ms)) {
            // A clock step backwards never ends a span before it began.
            row.resumed_ms = Some(at_ms.max(row.from_ms));
            writes.push(*row);
        } else {
            writes.extend(self.close_expired());
        }
        self.handle.publish(&self.rows);
        Applied {
            status: self.status(at_ms),
            writes,
            entered: false,
        }
    }

    fn nothing(&self, now_ms: i64) -> Applied {
        Applied {
            status: self.status(now_ms),
            writes: Vec::new(),
            entered: false,
        }
    }

    /// Closes the last row when it is open but its planned end passed, so
    /// the table keeps at most one open row.
    fn close_expired(&mut self) -> Option<DevicePauseRow> {
        let row = self.rows.last_mut()?;
        if row.resumed_ms.is_some() {
            return None;
        }
        row.resumed_ms = Some(row.until_ms?);
        Some(*row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paused(pause: &DevicePause, ts: i64) -> bool {
        pause.handle().is_paused_at(ts)
    }

    #[test]
    fn a_pause_covers_its_span_by_timestamp_and_an_open_one_never_ends() {
        let mut pause = DevicePause::new(Vec::new());
        let applied = pause.pause(100, None);
        assert!(applied.entered && applied.status.paused);
        assert!(!paused(&pause, 99) && paused(&pause, 100) && paused(&pause, i64::MAX - 1));
        let applied = pause.resume(200);
        assert!(!applied.status.paused && !applied.entered);
        assert!(paused(&pause, 199) && !paused(&pause, 200));
    }

    #[test]
    fn a_regressed_clock_keeps_live_work_paused() {
        let mut pause = DevicePause::new(Vec::new());
        let handle = pause.handle();
        pause.pause(100, None);
        assert!(handle.is_active(80));
        assert_eq!(handle.tracking_epoch(80), None);
        assert!(!handle.is_paused_at(80));
    }

    #[test]
    fn a_planned_end_closes_the_span_with_no_timer_and_an_early_resume_wins() {
        let mut pause = DevicePause::new(Vec::new());
        pause.pause(100, Some(400));
        assert!(pause.status(499).paused && !pause.status(500).paused);
        assert!(paused(&pause, 499) && !paused(&pause, 500));
        pause.resume(300);
        assert!(!pause.status(300).paused);
        assert!(paused(&pause, 299) && !paused(&pause, 300) && !paused(&pause, 400));
    }

    #[test]
    fn repeating_pause_replaces_the_planned_end_and_keeps_the_start() {
        let mut pause = DevicePause::new(Vec::new());
        pause.pause(100, Some(400));
        let applied = pause.pause(200, Some(700));
        assert!(!applied.entered);
        assert_eq!(applied.status.from_ms, Some(100));
        assert_eq!(applied.status.until_ms, Some(900));
        assert_eq!(applied.writes.len(), 1);
        assert!(paused(&pause, 800));
        // Until Resume, then back to a planned end.
        assert_eq!(pause.pause(300, None).status.until_ms, None);
        assert!(paused(&pause, 1_000_000));
    }

    #[test]
    fn a_pause_in_the_same_millisecond_as_the_last_starts_a_new_span() {
        let mut pause = DevicePause::new(Vec::new());
        pause.pause(100, None);
        pause.resume(100);
        let applied = pause.pause(100, None);
        assert!(applied.entered);
        assert_eq!(applied.writes[0].from_ms, 101);
    }

    #[test]
    fn a_same_millisecond_re_pause_keeps_the_whole_length_after_the_bumped_start() {
        const LENGTH: i64 = 1_800_000;
        let mut pause = DevicePause::new(Vec::new());
        pause.pause(100, None);
        pause.resume(100);
        let applied = pause.pause(100, Some(LENGTH));
        assert!(applied.entered);
        let row = applied.writes[0];
        assert_eq!(row.from_ms, 101);
        assert_eq!(row.until_ms, Some(row.from_ms + LENGTH));
        assert_eq!(applied.status.until_ms, Some(101 + LENGTH));
    }

    fn assert_rows_valid(pause: &DevicePause, applied: &Applied) {
        for row in applied.writes.iter().chain(&pause.rows) {
            assert!(row.until_ms.is_none_or(|u| u >= row.from_ms), "{row:?}");
            assert!(row.resumed_ms.is_none_or(|r| r >= row.from_ms), "{row:?}");
        }
    }

    #[test]
    fn a_clock_stepped_back_never_writes_an_end_before_the_start() {
        // Replacing the planned end of an active span.
        let mut pause = DevicePause::new(Vec::new());
        pause.pause(1_000, None);
        let applied = pause.pause(500, Some(100));
        assert!(!applied.entered);
        assert_rows_valid(&pause, &applied);
        assert_eq!(applied.writes[0].from_ms, 1_000);
        // Resume with a backwards clock.
        let applied = pause.resume(100);
        assert_rows_valid(&pause, &applied);
        // A new span after a stepped-back clock, whose start is bumped.
        let mut pause = DevicePause::new(Vec::new());
        pause.pause(1_000, None);
        pause.resume(1_500);
        let applied = pause.pause(900, Some(300));
        assert!(applied.entered);
        assert_rows_valid(&pause, &applied);
    }

    #[test]
    fn resume_when_not_paused_is_a_no_op() {
        let mut pause = DevicePause::new(Vec::new());
        let applied = pause.resume(50);
        assert!(applied.writes.is_empty() && !applied.status.paused);
        pause.pause(100, None);
        pause.resume(200);
        let applied = pause.resume(300);
        assert!(applied.writes.is_empty() && !applied.status.paused);
    }

    #[test]
    fn a_planned_end_not_after_now_changes_nothing() {
        let mut pause = DevicePause::new(Vec::new());
        let applied = pause.pause(100, Some(0));
        assert!(!applied.status.paused && applied.writes.is_empty() && !applied.entered);
        assert!(!paused(&pause, 100));
    }

    #[test]
    fn an_expired_open_row_is_closed_by_the_next_pause_so_one_row_stays_open() {
        let stored = DevicePauseRow {
            from_ms: 100,
            until_ms: Some(200),
            resumed_ms: None,
        };
        let mut pause = DevicePause::new(vec![stored]);
        // Expired while the daemon was down: closed, not paused.
        assert!(!pause.status(300).paused);
        assert!(paused(&pause, 150) && !paused(&pause, 200));
        let applied = pause.pause(300, None);
        assert!(applied.entered);
        assert_eq!(applied.writes.len(), 2);
        assert_eq!(applied.writes[0].resumed_ms, Some(200));
        assert_eq!(applied.writes[1].resumed_ms, None);
        // Both spans still answer by timestamp.
        assert!(paused(&pause, 150) && !paused(&pause, 250) && paused(&pause, 300));
    }

    #[test]
    fn a_straddling_minute_is_dropped_and_touching_ones_are_kept() {
        let mut pause = DevicePause::new(Vec::new());
        pause.pause(1_000, Some(1_000));
        let handle = pause.handle();
        assert!(!handle.overlaps(640, 1_000));
        assert!(handle.overlaps(640, 1_001));
        assert!(handle.overlaps(1_500, 1_860));
        assert!(handle.overlaps(1_900, 2_260));
        assert!(!handle.overlaps(2_000, 2_360));
    }
}
