//! The single SQLite writer: one dedicated thread owns the only read-write
//! connection and receives [`WriteOp`]s (validated event rows, Project
//! registrations, session upserts) over a bounded channel, applied in order.
//!
//! A batch is committed when it is `commit_interval` old or holds `max_batch`
//! events (registry and session writes ride along and are not counted; a
//! tailer batch counts its events and commits with its transcript offset)
//! whichever comes first. When every [`WriterSender`] has been dropped,
//! the thread drains the channel, commits and exits; [`WriterThread::join`]
//! waits for that, so a graceful shutdown loses nothing already accepted.
//!
//! A failed commit (SQLite busy past its timeout, disk full, I/O error) keeps
//! the batch and retries it `commit_interval` later. Inserts ignore a repeated
//! `event_id` (and registrations a repeated `project_id`), so a retry never
//! double-stores. While a failed batch is full, the writer stops taking
//! writes: the channel fills, the Router blocks and the bus answers `503`,
//! so memory stays bounded by `max_batch` events (each with at most one
//! session and one registration write) plus `queue_capacity`. The shutdown
//! flush retries transient lock errors and reports terminal errors.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rusqlite::Connection;

use crate::config::WriterSettings;
use crate::log;
use crate::storage::{self, Sealer, WriteOp};

/// The producer side of the channel (the Project Router). Cheap to clone.
#[derive(Clone)]
pub struct WriterSender(SyncSender<Message>);

/// What travels on the writer channel.
enum Message {
    /// Joins the batch; committed on the usual schedule.
    Op(WriteOp),
    /// Joins the batch, which is committed at once; the sender is told
    /// whether that commit succeeded.
    Committed(Vec<WriteOp>, SyncSender<bool>),
    /// Looks for an ID in the pending batch and the committed table.
    EventExists(String, SyncSender<rusqlite::Result<bool>>),
}

/// How long [`WriterSender::send_committed`] waits for the commit.
const COMMITTED_TIMEOUT: Duration = Duration::from_secs(30);

/// The writer has stopped (shutdown); the write was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriterGone;

impl WriterSender {
    /// Queues `op`, waiting while the queue is full. Called from producer
    /// threads (the Router, the sensors, the finalizer, the bus's blocking
    /// pool), never from the bus runtime itself, so waiting never blocks a
    /// bus response.
    pub fn send(&self, op: WriteOp) -> Result<(), WriterGone> {
        self.0.send(Message::Op(op)).map_err(|_| WriterGone)
    }

    /// Queues a live observation if there is room.
    pub(crate) fn try_send(&self, op: WriteOp) -> Result<bool, WriterGone> {
        match self.0.try_send(Message::Op(op)) {
            Ok(()) => Ok(true),
            Err(mpsc::TrySendError::Full(_)) => Ok(false),
            Err(mpsc::TrySendError::Disconnected(_)) => Err(WriterGone),
        }
    }

    /// Queues `op` and commits its batch at once, then waits (bounded) for
    /// that commit. `Ok(true)` once it is committed (and any file deletes
    /// it carries are done); `Ok(false)` when the commit failed or took too
    /// long (the batch is kept and retried later). Blocks: call it from a
    /// blocking thread, never from the bus runtime itself.
    pub fn send_committed(&self, op: WriteOp) -> Result<bool, WriterGone> {
        self.commit_ops(vec![op])
    }

    /// Queues writes together, then waits for the entire pending batch.
    /// An empty vector checks that all preceding writes have committed.
    pub(crate) fn commit_ops(&self, ops: Vec<WriteOp>) -> Result<bool, WriterGone> {
        let (done, wait) = mpsc::sync_channel(1);
        self.0
            .send(Message::Committed(ops, done))
            .map_err(|_| WriterGone)?;
        Ok(wait.recv_timeout(COMMITTED_TIMEOUT).unwrap_or(false))
    }

    /// Runs in order with the Router's previous event writes.
    pub(crate) fn event_exists(&self, event_id: &str) -> Option<bool> {
        let (reply, wait) = mpsc::sync_channel(1);
        self.0
            .send(Message::EventExists(event_id.to_owned(), reply))
            .ok()?;
        wait.recv_timeout(COMMITTED_TIMEOUT).ok()?.ok()
    }
}

/// A Frame must enter the writer queue while its capture permission is
/// held. The scheduler waits for the actual commit after releasing it.
pub(crate) struct CommitReceipt(Receiver<bool>);

impl CommitReceipt {
    pub(crate) fn committed(self) -> bool {
        self.0.recv_timeout(COMMITTED_TIMEOUT).unwrap_or(false)
    }
}

impl WriterSender {
    pub(crate) fn try_enqueue_frame(
        &self,
        frame: Box<storage::FrameRecordWrite>,
    ) -> Option<CommitReceipt> {
        let (done, wait) = mpsc::sync_channel(1);
        self.0
            .try_send(Message::Committed(vec![WriteOp::Frame(frame)], done))
            .ok()?;
        Some(CommitReceipt(wait))
    }
}

pub struct WriterThread {
    handle: JoinHandle<rusqlite::Result<()>>,
    stopping: Arc<AtomicBool>,
}

impl WriterThread {
    /// Tells a writer stuck retrying a full, failed batch to give up, so a
    /// producer blocked in [`WriterSender::send`] is released at shutdown.
    pub fn request_stop(&self) {
        self.stopping.store(true, Ordering::Release);
        self.handle.thread().unpark();
    }

    /// Waits until the final batch is committed. Call it after every sender
    /// is gone; it also wakes a writer that is waiting to retry a full batch.
    pub fn join(self) -> Result<(), WriterError> {
        self.request_stop();
        self.handle
            .join()
            .map_err(|_| WriterError::Panicked)?
            .map_err(WriterError::Flush)
    }
}

#[derive(Debug)]
pub enum WriterError {
    Panicked,
    Flush(rusqlite::Error),
}

pub fn spawn(
    conn: Connection,
    settings: WriterSettings,
    sealer: Sealer,
) -> io::Result<(WriterSender, WriterThread)> {
    let (sender, receiver) = mpsc::sync_channel(settings.queue_capacity.max(1));
    let stopping = Arc::new(AtomicBool::new(false));
    let writer = Writer {
        conn,
        sealer,
        receiver,
        commit_interval: settings.commit_interval,
        max_batch: settings.max_batch.max(1),
        stopping: Arc::clone(&stopping),
        batch: Vec::new(),
        batch_events: 0,
        deadline: None,
    };
    let handle = thread::Builder::new()
        .name("traction-sqlite-writer".to_owned())
        .spawn(move || writer.run())?;
    Ok((WriterSender(sender), WriterThread { handle, stopping }))
}

struct Writer {
    conn: Connection,
    /// The only holder of the Device Signing Key.
    sealer: Sealer,
    receiver: Receiver<Message>,
    commit_interval: Duration,
    max_batch: usize,
    stopping: Arc<AtomicBool>,
    batch: Vec<WriteOp>,
    /// How many of `batch` are events (the `max_batch` count).
    batch_events: usize,
    /// When the pending batch is committed (or a failed one retried).
    deadline: Option<Instant>,
}

impl Writer {
    fn run(mut self) -> rusqlite::Result<()> {
        loop {
            if self.batch_events >= self.max_batch {
                // Only a failed batch stays full: wait for its retry without
                // taking rows, so the bus sees a full queue.
                if self.stopping.load(Ordering::Acquire) {
                    // Recover before draining further producers. A terminal
                    // error drops the receiver and releases blocked senders.
                    self.flush_for_shutdown()?;
                    continue;
                }
                if let Some(at) = self.deadline {
                    thread::park_timeout(at.saturating_duration_since(Instant::now()));
                }
                if self.deadline.is_some_and(|at| Instant::now() >= at) {
                    self.commit();
                }
                continue;
            }
            let received = match self.deadline {
                None => self
                    .receiver
                    .recv()
                    .map_err(|_| RecvTimeoutError::Disconnected),
                Some(at) => self
                    .receiver
                    .recv_timeout(at.saturating_duration_since(Instant::now())),
            };
            match received {
                Ok(Message::Op(op)) => {
                    self.push(op);
                    if self.batch_events >= self.max_batch {
                        self.commit();
                    }
                }
                Ok(Message::Committed(ops, done)) => {
                    for op in ops {
                        self.push(op);
                    }
                    self.commit();
                    let _ = done.try_send(self.batch.is_empty());
                }
                Ok(Message::EventExists(event_id, reply)) => {
                    let _ =
                        reply.try_send(storage::event_exists(&self.conn, &self.batch, &event_id));
                }
                Err(RecvTimeoutError::Timeout) => self.commit(),
                Err(RecvTimeoutError::Disconnected) => return self.finish(),
            }
        }
    }

    fn push(&mut self, op: WriteOp) {
        if self.batch.is_empty() {
            self.deadline = Some(Instant::now() + self.commit_interval);
        }
        self.batch_events += op.event_count();
        self.batch.push(op);
    }

    /// Commits the batch. On failure keeps it and schedules a retry.
    fn commit(&mut self) {
        if self.batch.is_empty() {
            self.deadline = None;
            return;
        }
        match storage::apply_batch_with(&mut self.conn, &self.batch, &mut self.sealer) {
            Ok(()) => {
                self.batch.clear();
                self.batch_events = 0;
                self.deadline = None;
            }
            Err(error) => {
                log::error("failed to commit a batch of writes, will retry", &error);
                self.deadline = Some(Instant::now() + self.commit_interval);
            }
        }
    }

    /// Flushes an accepted batch. Retry only transient SQLite contention,
    /// within a fixed budget with a short SQLite busy timeout.
    fn flush_for_shutdown(&mut self) -> rusqlite::Result<()> {
        if self.batch.is_empty() {
            return Ok(());
        }
        self.conn.busy_timeout(Duration::from_millis(250))?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match storage::apply_batch_with(&mut self.conn, &self.batch, &mut self.sealer) {
                Ok(()) => {
                    self.batch.clear();
                    self.batch_events = 0;
                    self.deadline = None;
                    return Ok(());
                }
                Err(error)
                    if Instant::now() < deadline
                        && matches!(
                            error.sqlite_error_code(),
                            Some(
                                rusqlite::ErrorCode::DatabaseBusy
                                    | rusqlite::ErrorCode::DatabaseLocked
                            )
                        ) =>
                {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Every sender is gone, so all queued operations can now be flushed.
    fn finish(mut self) -> rusqlite::Result<()> {
        let mut waiting = Vec::new();
        for message in self.receiver.try_iter() {
            match message {
                Message::Op(op) => self.batch.push(op),
                Message::Committed(ops, done) => {
                    self.batch.extend(ops);
                    waiting.push(done);
                }
                Message::EventExists(_, _) => {} // The Router has disconnected.
            }
        }
        let result = self.flush_for_shutdown();
        for done in waiting {
            let _ = done.try_send(result.is_ok());
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::vault::frame_path;
    use crate::storage::FrameRecordWrite;
    use traction_core::{FrameRecord, FrameTrigger, frame_id};

    /// One recorded Frame with a Vault file on disk; returns its id.
    fn recorded_frame(dir: &std::path::Path, captured_at_ms: u64) -> String {
        let id = frame_id(captured_at_ms, 0).unwrap();
        std::fs::create_dir_all(dir.join("vault")).unwrap();
        std::fs::write(frame_path(dir, &id), b"sealed pixels").unwrap();
        let record = FrameRecord {
            frame_id: id.clone(),
            frame_hash: "ab".repeat(32),
            captured_at_ms,
            trigger: FrameTrigger::ToolFail,
            scheduled_at_ms: None,
            nonce_id: None,
        };
        assert!(
            storage::record_frame(
                dir,
                FrameRecordWrite {
                    record,
                    width: 1280,
                    height: 720,
                    vault_file: frame_path(dir, &id),
                },
            )
            .unwrap()
        );
        id
    }

    fn pixels_state(conn: &Connection, id: &str) -> String {
        conn.query_row(
            "SELECT pixels_state FROM frame WHERE frame_id = ?1",
            [id],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn shutdown_retries_a_contended_commit() {
        let dir = tempfile::tempdir().unwrap();
        let db = storage::open(dir.path()).unwrap();
        let lock = storage::open(dir.path()).unwrap();
        let key =
            traction_core::DeviceSigningKey::from_seed(zeroize::Zeroizing::new([5; 32])).unwrap();
        let sealer = Sealer::open(&db, key).unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (sender, worker) = spawn(db, WriterSettings::default(), sealer).unwrap();
        sender
            .send(WriteOp::DevicePause(crate::device_pause::DevicePauseRow {
                from_ms: 100,
                until_ms: None,
                resumed_ms: None,
            }))
            .unwrap();
        drop(sender);
        std::thread::scope(|scope| {
            let flushing = scope.spawn(move || worker.join());
            std::thread::sleep(Duration::from_millis(400));
            assert!(!flushing.is_finished());
            lock.execute_batch("COMMIT").unwrap();
            flushing.join().unwrap().unwrap();
        });
        assert_eq!(
            lock.query_row("SELECT from_ms FROM device_pause", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            100
        );
    }

    #[test]
    fn a_terminal_shutdown_flush_error_is_returned() {
        let dir = tempfile::tempdir().unwrap();
        let db = storage::open(dir.path()).unwrap();
        let key =
            traction_core::DeviceSigningKey::from_seed(zeroize::Zeroizing::new([5; 32])).unwrap();
        let sealer = Sealer::open(&db, key).unwrap();
        let (sender, worker) = spawn(db, WriterSettings::default(), sealer).unwrap();
        sender
            .send(WriteOp::DevicePause(crate::device_pause::DevicePauseRow {
                from_ms: 100,
                until_ms: Some(99),
                resumed_ms: None,
            }))
            .unwrap();
        drop(sender);
        assert!(matches!(worker.join(), Err(WriterError::Flush(_))));
    }

    #[test]
    fn a_running_daemons_redaction_goes_through_the_single_writer() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let conn = storage::open(dir).unwrap();
        let redacted = recorded_frame(dir, 1_800_000_010_000);
        let kept = recorded_frame(dir, 1_800_000_030_000);
        let key =
            traction_core::DeviceSigningKey::from_seed(zeroize::Zeroizing::new([5u8; 32])).unwrap();
        let sealer = Sealer::open(&conn, key).unwrap();
        let (sender, thread) = spawn(conn, WriterSettings::default(), sealer).unwrap();
        crate::audit::queue_redaction(&sender, dir, std::slice::from_ref(&redacted), 7).unwrap();
        drop(sender);
        thread.join().unwrap();

        let conn = storage::open(dir).unwrap();
        assert!(!frame_path(dir, &redacted).exists(), "deleted for good");
        assert_eq!(pixels_state(&conn, &redacted), "redacted");
        let at: i64 = conn
            .query_row(
                "SELECT redacted_at_ms FROM frame_redaction WHERE frame_id = ?1",
                [&redacted],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(at, 7);
        assert!(frame_path(dir, &kept).exists(), "only the named Frame");
        assert_eq!(pixels_state(&conn, &kept), "present");

        // A file whose delete failed after its state committed is removed by
        // the startup sweep; a present Frame's file is kept.
        std::fs::write(frame_path(dir, &redacted), b"left behind").unwrap();
        assert_eq!(storage::remove_vault_orphans(&conn, dir).unwrap(), 1);
        assert!(!frame_path(dir, &redacted).exists());
        assert!(frame_path(dir, &kept).exists());
    }

    #[test]
    fn a_committed_send_is_applied_before_it_returns() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let conn = storage::open(dir).unwrap();
        let redacted = recorded_frame(dir, 1_800_000_010_000);
        let key =
            traction_core::DeviceSigningKey::from_seed(zeroize::Zeroizing::new([5u8; 32])).unwrap();
        let sealer = Sealer::open(&conn, key).unwrap();
        let settings = WriterSettings {
            commit_interval: Duration::from_secs(3600),
            ..WriterSettings::default()
        };
        let (sender, thread) = spawn(conn, settings, sealer).unwrap();
        let op = storage::WriteOp::RedactFrames(storage::RedactFrames {
            files: vec![(redacted.clone(), frame_path(dir, &redacted))],
            redacted_at_ms: 9,
        });
        assert_eq!(sender.send_committed(op), Ok(true));
        // Committed and deleted while the writer still runs.
        assert!(!frame_path(dir, &redacted).exists());
        let conn = storage::open(dir).unwrap();
        assert_eq!(pixels_state(&conn, &redacted), "redacted");
        drop(sender);
        thread.join().unwrap();
    }
}
