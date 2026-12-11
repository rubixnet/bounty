//! The capture thread. Each tick (1 s while Visual Proof Mode is on) it
//! reads the clock, the stored Capture Nonce, new `TURN_START` / `TOOL_FAIL`
//! events, the Project activity and the focused window, hands them to the
//! [`Engine`] (all policy lives there and in [`super::policy`]) and runs one
//! `capture-frame` child for an allowed attempt. It also runs the daily
//! Vault retention pass, whether or not visual proof is on.
//!
//! The scheduler marks the window of each child it runs as in flight
//! ([`InFlight`]); the finalizer does not seal that window until the child
//! has reported or been killed.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use traction_core::{FrameRecord, TRACTION_RULES_1};

use super::child::{ChildArgs, ChildReport};
use super::engine::{Attempt, Engine, Readings};
use super::nonce::StoredNonce;
use super::schedule::{Schedule, Slot};
use super::settings::VisualProof;
use super::triggers::{EventTriggers, RateFloor, read_activity};
use super::{
    CAPTURE_ACTIVE_WINDOW, CAPTURE_CHILD_TIMEOUT, CAPTURE_MIN_GAP, CAPTURE_NONCE_MAX_AGE,
    DEFAULT_VAULT_MAX_BYTES, RETENTION_INTERVAL, TRIGGER_FRESHNESS, VAULT_RETENTION, grab,
    retention, runner,
};
use crate::clock::{now_ms, now_ms_i64};
use crate::device_pause::DevicePauseHandle;
use crate::log;
use crate::pause::CaptureSessions;
use crate::storage::{FrameRecordWrite, WriteOp};
use crate::writer::{CommitReceipt, WriterSender};

/// The window start of the capture child now running, if any.
#[derive(Debug, Clone)]
pub struct InFlight(Arc<AtomicU64>);

const NONE_IN_FLIGHT: u64 = u64::MAX;

impl InFlight {
    pub fn new() -> Self {
        Self(Arc::new(AtomicU64::new(NONE_IN_FLIGHT)))
    }

    /// The in-flight child's window start.
    pub fn window(&self) -> Option<u64> {
        let w = self.0.load(Ordering::SeqCst);
        (w != NONE_IN_FLIGHT).then_some(w)
    }

    fn set(&self, window: Option<u64>) {
        self.0
            .store(window.unwrap_or(NONE_IN_FLIGHT), Ordering::SeqCst);
    }

    /// Whether a batch ending at `through_ms` may be sealed now.
    pub fn allows_sealing_through(&self, through_ms: u64) -> bool {
        self.window().is_none_or(|w| through_ms <= w)
    }
}

impl Default for InFlight {
    fn default() -> Self {
        Self::new()
    }
}

/// Scheduler tuning. Production uses the defaults; tests shorten them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CaptureSettings {
    pub enabled: bool,
    /// The `traction-daemon` binary run as `capture-frame`. `None` uses
    /// this process's own executable.
    pub program: Option<PathBuf>,
    /// Test-only fixed interval instead of the nonce / local-jitter schedule
    /// (and no wait for the first window boundary).
    pub interval_override: Option<Duration>,
    pub active_window: Duration,
    pub child_timeout: Duration,
    /// The shared floor between capture attempts (`CAPTURE_MIN_GAP`).
    pub min_gap: Duration,
    /// How long after issue the last Capture Nonce still seeds the schedule.
    pub nonce_max_age: Duration,
    /// Frame pixels older than this expire (`VAULT_RETENTION`).
    pub vault_retention: Duration,
    /// The Vault size cap in bytes, enforced oldest-first.
    pub vault_max_bytes: u64,
    /// How often the retention pass runs.
    pub retention_interval: Duration,
}

impl Default for CaptureSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            program: None,
            interval_override: None,
            active_window: CAPTURE_ACTIVE_WINDOW,
            child_timeout: CAPTURE_CHILD_TIMEOUT,
            min_gap: CAPTURE_MIN_GAP,
            nonce_max_age: CAPTURE_NONCE_MAX_AGE,
            vault_retention: VAULT_RETENTION,
            vault_max_bytes: DEFAULT_VAULT_MAX_BYTES,
            retention_interval: RETENTION_INTERVAL,
        }
    }
}

pub struct CaptureThread {
    stop: Sender<()>,
    handle: JoinHandle<()>,
}

impl CaptureThread {
    pub fn stop(self) -> thread::Result<()> {
        let _ = self.stop.send(());
        self.handle.join()
    }
}

pub(crate) fn spawn(
    data_dir: &Path,
    writer: WriterSender,
    in_flight: InFlight,
    settings: CaptureSettings,
    device_pause: DevicePauseHandle,
    sessions: CaptureSessions,
) -> std::io::Result<CaptureThread> {
    let program = match &settings.program {
        Some(program) => program.clone(),
        None => std::env::current_exe()?,
    };
    let data_dir = data_dir.to_path_buf();
    let (stop, rx) = mpsc::channel();
    let handle = thread::Builder::new()
        .name("traction-capture".to_owned())
        .spawn(move || {
            let schedule = match settings.interval_override {
                Some(fixed) => {
                    Schedule::fixed(u64::try_from(fixed.as_millis()).unwrap_or(u64::MAX).max(1))
                }
                None => Schedule::new(),
            };
            let mut engine = Engine::new(schedule, RateFloor::new(settings.min_gap));
            let mut events = EventTriggers::new(now_ms());
            let mut prev_dhash: Option<u64> = None;
            let mut last_retention: Option<u64> = None;
            let retention_every =
                u64::try_from(settings.retention_interval.as_millis()).unwrap_or(u64::MAX);
            loop {
                let now = now_ms();
                if last_retention.is_none_or(|last| now.saturating_sub(last) >= retention_every) {
                    last_retention = Some(now);
                    let expired = retention::run(
                        &data_dir,
                        &writer,
                        now,
                        settings.vault_retention,
                        settings.vault_max_bytes,
                    );
                    if expired > 0 {
                        log::warn_counted("vault retention expired Frame pixels", expired as u64);
                    }
                }
                let proof = VisualProof::load(&data_dir);
                // Off, unsupported here or not permitted by the OS: no
                // children. Everything restarts when it is usable again.
                // A Device Pause takes no screenshot at all, and what happened
                // during it (a trigger, an active Project) is forgotten, so
                // nothing is grabbed on Resume for the paused time.
                let device_epoch = device_pause.tracking_epoch(now_ms_i64());
                let session_epoch = sessions.epoch();
                let epochs = device_epoch.zip(session_epoch);
                let paused = epochs.is_none();
                let usable = grab_allowed(
                    proof.enabled,
                    paused,
                    grab::support().is_ok(),
                    grab::permission_granted,
                );
                if !usable {
                    engine.reset();
                    events = EventTriggers::new(now);
                    if !wait(&rx, Duration::from_secs(5)) {
                        return;
                    }
                    continue;
                }
                let nonce = StoredNonce::load(&data_dir)
                    .filter(|n| n.usable_at(now, settings.nonce_max_age));
                let activity = read_activity(&data_dir, now, settings.active_window);
                let readings = Readings {
                    now_ms: now,
                    nonce: nonce.as_ref(),
                    event: events.poll(&data_dir, now, TRIGGER_FRESHNESS),
                    activity,
                    snapshot: if activity.project_active {
                        grab::snapshot()
                    } else {
                        None
                    },
                };
                if let Some(attempt) = engine.step_with_slot(readings, &mut csprng, |slot| {
                    claim_slot(&data_dir, &writer, slot)
                }) && let Some((device_epoch, session_epoch)) = epochs
                {
                    let permit = CapturePermit {
                        data_dir: &data_dir,
                        proof,
                        device: &device_pause,
                        device_epoch,
                        sessions: &sessions,
                        session_epoch,
                    };
                    in_flight.set(Some(window_of(now_ms())));
                    let pending = {
                        // Pause waits until the child has been reaped and
                        // its staging directory removed. Writer commits
                        // happen outside this barrier.
                        let _capture = device_pause.capture_guard();
                        capture_once(
                            &program,
                            &data_dir,
                            settings.child_timeout,
                            &attempt,
                            prev_dhash,
                            proof.webp_quality,
                            || permit.current() && grab::permission_granted(),
                        )
                        .and_then(|(stage, written)| {
                            permit.accept(|| {
                                grab::permission_granted()
                                    .then(|| {
                                        queue_frame(
                                            &data_dir,
                                            stage.path(),
                                            &writer,
                                            &written,
                                            &attempt,
                                        )
                                    })
                                    .flatten()
                            })
                        })
                    };
                    if let Some(hash) = pending.and_then(PendingFrame::recorded_hash) {
                        prev_dhash = Some(hash);
                    }
                    in_flight.set(None);
                }
                let to_slot = engine
                    .next_due_ms()
                    .map_or(u64::MAX, |slot| slot.saturating_sub(now_ms()));
                let pause =
                    Duration::from_millis(to_slot.min(1_000)).max(Duration::from_millis(10));
                if !wait(&rx, pause) {
                    return;
                }
            }
        })?;
    Ok(CaptureThread { stop, handle })
}

/// Whether this tick may look at the screen. Visual proof must be on, the
/// OS must support and permit grabs, and no Device Pause may be running.
/// The permission check is only asked once the cheaper answers allow it,
/// and never during a pause.
fn grab_allowed(
    enabled: bool,
    device_paused: bool,
    supported: bool,
    permitted: impl FnOnce() -> bool,
) -> bool {
    enabled && !device_paused && supported && permitted()
}

/// Sleeps up to `pause`; `false` when the thread must stop.
fn wait(rx: &mpsc::Receiver<()>, pause: Duration) -> bool {
    matches!(rx.recv_timeout(pause), Err(RecvTimeoutError::Timeout))
}

/// 32 CSPRNG bytes for local jitter. With no randomness, all zeros: the
/// shortest interval, never a guess at a secret.
fn csprng() -> [u8; 32] {
    let mut r = [0u8; 32];
    if getrandom::fill(&mut r).is_err() {
        r = [0u8; 32];
    }
    r
}

fn window_of(ms: u64) -> u64 {
    let width = TRACTION_RULES_1.activity_rollup_ms;
    ms / width * width
}

struct CapturePermit<'a> {
    data_dir: &'a Path,
    proof: VisualProof,
    device: &'a DevicePauseHandle,
    device_epoch: usize,
    sessions: &'a CaptureSessions,
    session_epoch: u64,
}

impl CapturePermit<'_> {
    fn current(&self) -> bool {
        VisualProof::load(self.data_dir) == self.proof
            && self.device.tracking_epoch(now_ms_i64()) == Some(self.device_epoch)
            && self.sessions.epoch() == Some(self.session_epoch)
    }

    fn accept<T>(&self, queue: impl FnOnce() -> Option<T>) -> Option<T> {
        let _lock = super::settings::permission_lock(self.data_dir).ok()?;
        if VisualProof::load(self.data_dir) != self.proof {
            return None;
        }
        self.device
            .with_tracking_epoch(self.device_epoch, now_ms_i64(), || {
                self.sessions.with_epoch(self.session_epoch, queue)
            })??
    }
}

/// Only the single scheduler claims slots. Persist before applying policy
/// so even an inactive, failed or interrupted slot is spent after restart.
fn claim_slot(data_dir: &Path, writer: &WriterSender, slot: &Slot) -> bool {
    let Some(id) = &slot.nonce_id else {
        return true;
    };
    let Ok(last_ms) = i64::try_from(slot.t_ms) else {
        return false;
    };
    let spent = crate::storage::open_read_only(data_dir).and_then(|conn| {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM capture_slot WHERE nonce_id = ?1 AND last_ms >= ?2)",
            rusqlite::params![id, last_ms],
            |r| r.get::<_, bool>(0),
        )
    });
    matches!(spent, Ok(false))
        && writer
            .send_committed(WriteOp::CaptureSlot {
                nonce_id: id.clone(),
                last_ms,
            })
            .unwrap_or(false)
}

fn capture_once(
    program: &Path,
    data_dir: &Path,
    timeout: Duration,
    attempt: &Attempt,
    prev_dhash: Option<u64>,
    quality: f32,
    allowed: impl Fn() -> bool,
) -> Option<(tempfile::TempDir, ChildReport)> {
    let stage = tempfile::Builder::new()
        .prefix(runner::STAGE_PREFIX)
        .tempdir_in(super::vault::vault_dir(data_dir))
        .ok()?;
    let args = ChildArgs {
        data_dir: data_dir.to_path_buf(),
        display: attempt.focus.display.clone(),
        prev_dhash,
        trigger: attempt.trigger,
        scheduled_at_ms: attempt.slot.as_ref().map(|s| s.t_ms),
        nonce_id: attempt.slot.as_ref().and_then(|s| s.nonce_id.clone()),
        expect_focus: attempt.focus.token.clone(),
        quality,
    };
    let report = runner::run(program, &args, timeout, Some(stage.path()), allowed)?;
    matches!(report, ChildReport::Written { .. }).then_some((stage, report))
}

// Called under the permission and pause locks. Dropping the staging
// directory discards even a file written just before the child was killed.
fn queue_frame(
    data_dir: &Path,
    stage: &Path,
    writer: &WriterSender,
    report: &ChildReport,
    attempt: &Attempt,
) -> Option<PendingFrame> {
    let ChildReport::Written {
        frame_id,
        frame_hash,
        captured_at_ms,
        width,
        height,
        dhash,
    } = report
    else {
        return None;
    };
    let record = FrameRecord {
        frame_id: frame_id.clone(),
        frame_hash: frame_hash.clone(),
        captured_at_ms: *captured_at_ms,
        trigger: attempt.trigger,
        scheduled_at_ms: attempt.slot.as_ref().map(|s| s.t_ms),
        nonce_id: attempt.slot.as_ref().and_then(|s| s.nonce_id.clone()),
    };
    record.validate().ok()?;
    let path = super::vault::frame_path(data_dir, frame_id);
    let hash = u64::from_str_radix(dhash, 16).ok()?;
    // Redacted records can outlive their files across a clock correction.
    let known: bool = crate::storage::open_read_only(data_dir)
        .ok()?
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM frame WHERE frame_id = ?1)",
            [frame_id],
            |r| r.get(0),
        )
        .ok()?;
    if known {
        return None;
    }
    let staged =
        tempfile::TempPath::try_from_path(super::vault::frame_path(stage, frame_id)).ok()?;
    staged.persist_noclobber(&path).ok()?;
    let receipt = writer.try_enqueue_frame(Box::new(FrameRecordWrite {
        record,
        width: *width,
        height: *height,
        vault_file: path.clone(),
    }));
    match receipt {
        Some(receipt) => Some(PendingFrame {
            receipt,
            path,
            hash,
        }),
        None => {
            let _ = std::fs::remove_file(path);
            None
        }
    }
}

struct PendingFrame {
    receipt: CommitReceipt,
    path: PathBuf,
    hash: u64,
}

impl PendingFrame {
    fn recorded_hash(self) -> Option<u64> {
        // A sealed-window rejection removes its file even on a successful batch.
        (self.receipt.committed() && self.path.is_file()).then_some(self.hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spent_nonce_slot_stays_spent_after_reopening_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let claim = |at, nonce: &str| {
            let conn = crate::storage::open(dir.path()).unwrap();
            let key = traction_core::DeviceSigningKey::from_seed(zeroize::Zeroizing::new([3; 32]))
                .unwrap();
            let sealer = crate::storage::Sealer::open(&conn, key).unwrap();
            let (writer, thread) = crate::writer::spawn(conn, Default::default(), sealer).unwrap();
            let ok = claim_slot(
                dir.path(),
                &writer,
                &Slot {
                    t_ms: at,
                    nonce_id: Some(nonce.into()),
                },
            );
            drop(writer);
            thread.join().unwrap();
            ok
        };
        assert!(claim(120_000, "first"));
        assert!(!claim(120_000, "first"));
        assert!(claim(190_000, "first"));
        assert!(claim(240_000, "second"));
        assert!(!claim(120_000, "first"));
    }

    #[test]
    fn a_completed_capture_cannot_publish_after_any_permission_was_revoked() {
        let dir = tempfile::tempdir().unwrap();
        let mut device = crate::device_pause::DevicePause::new(Vec::new());
        let mut sessions = crate::pause::Pauses::default();
        let session_gate = sessions.capture.clone();
        let handle = device.handle();
        super::super::settings::enable(dir.path()).unwrap();
        for kind in ["proof", "device", "session"] {
            let permit = CapturePermit {
                data_dir: dir.path(),
                proof: VisualProof::load(dir.path()),
                device: &handle,
                device_epoch: handle.tracking_epoch(now_ms_i64()).unwrap(),
                sessions: &session_gate,
                session_epoch: session_gate.epoch().unwrap(),
            };
            assert_eq!(permit.accept(|| Some(true)), Some(true));
            match kind {
                "proof" => {
                    super::super::settings::disable(dir.path()).unwrap();
                    super::super::settings::enable(dir.path()).unwrap();
                }
                "device" => {
                    device.pause(now_ms_i64(), None);
                    device.resume(now_ms_i64());
                }
                _ => {
                    use crate::claude_code::pause::PauseAction;
                    sessions.apply(
                        PauseAction::Stop,
                        traction_core::HarnessId::ClaudeCode,
                        "s",
                        1,
                    );
                    sessions.apply(
                        PauseAction::Resume,
                        traction_core::HarnessId::ClaudeCode,
                        "s",
                        2,
                    );
                }
            }
            assert!(!permit.current());
            assert_eq!(permit.accept(|| Some(true)), None, "{kind}");
        }
    }

    #[test]
    fn a_device_pause_forbids_every_grab_and_skips_the_permission_check() {
        use std::cell::Cell;
        let asked = Cell::new(0);
        let permitted = || {
            asked.set(asked.get() + 1);
            true
        };
        assert!(!grab_allowed(true, true, true, permitted));
        assert_eq!(asked.get(), 0, "a paused tick never asks the OS");
        assert!(grab_allowed(true, false, true, permitted));
        assert_eq!(asked.get(), 1);
        assert!(!grab_allowed(false, false, true, permitted));
        assert!(!grab_allowed(true, false, false, permitted));
        assert!(!grab_allowed(true, false, true, || false));
    }

    #[test]
    fn the_in_flight_window_holds_back_sealing_it() {
        let f = InFlight::new();
        assert!(f.allows_sealing_through(u64::MAX - 1));
        f.set(Some(240_000));
        assert!(f.allows_sealing_through(240_000));
        assert!(!f.allows_sealing_through(360_000));
        f.set(None);
        assert!(f.allows_sealing_through(360_000));
    }
}
