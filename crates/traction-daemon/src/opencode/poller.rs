//! The OpenCode DB poller thread: the fallback source for turns the plugin
//! did not report (plugin not installed, failed to load, OpenCode started
//! before the daemon, daemon restarted).
//!
//! - **Idle means idle.** The thread blocks with no timeout on a file
//!   watcher's notifications; it checks and queries only after one, and a
//!   notification is only about `opencode.db`, `opencode.db-wal` or
//!   `opencode.db-shm`. No notification: no process scan, no query, no timer.
//! - **Only while OpenCode runs.** A wake first scans the process table once
//!   (see [`liveness`]); without a live OpenCode process nothing is queried.
//!   The answer holds for one [`MIN_QUERY_GAP`].
//! - **Rate.** Queries are at least [`MIN_QUERY_GAP`] apart: a wake during the
//!   cooldown schedules one trailing query (not a timer that repeats), so a
//!   burst of writes costs one query and the last write is always read.
//! - **Until the folder exists.** The watch sits on the database's folder or,
//!   until that exists, its nearest existing ancestor (moved down as folders
//!   appear).
//! - **Read-only.** Each query opens the database `mode=ro` with
//!   `PRAGMA query_only = ON` and a short busy timeout, reads in one
//!   transaction and closes (see [`db`]). Nothing else of OpenCode is opened.
//! - **Resume.** Each table set's cursor goes to the Router with the events
//!   read up to it and is committed in the same writer transaction; stored
//!   cursors are loaded at start.
//! - **Failure.** A failed or panicking query is logged by reason code and
//!   skipped; it never stops the daemon or another source.

use std::collections::HashMap;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, mpsc::Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::event::EventKind;
use notify::{Config, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use rusqlite::{Connection, OpenFlags};

use super::db::{self, Mapped, Plan, Reason, Set};
use super::liveness;
#[cfg(target_os = "macos")]
use super::vnode_watch;
use crate::clock::now_ms_i64 as now_ms;
use crate::log;
use crate::paths;
use crate::router::{RouterSender, TailedItem};
use crate::storage::PollCursor;
use crate::symbol_index::SymbolIndexes;

/// The least time between two queries (and between two process scans).
pub const MIN_QUERY_GAP: Duration = Duration::from_secs(2);
/// How long a query waits for a lock before giving up for this round.
const BUSY_TIMEOUT: Duration = Duration::from_millis(250);
/// Events handed to the Router per message.
const MAX_BATCH_EVENTS: usize = 256;
/// The files whose change wakes the poller.
const WATCHED_NAMES: [&str; 3] = ["opencode.db", "opencode.db-wal", "opencode.db-shm"];

enum Message {
    Wake,
    Stop,
}

/// The poller thread. [`PollerThread::stop`] joins it.
pub struct PollerThread {
    tx: Sender<Message>,
    handle: JoinHandle<()>,
}

impl PollerThread {
    pub fn stop(self) -> thread::Result<()> {
        let _ = self.tx.send(Message::Stop);
        self.handle.join()
    }
}

/// Starts the poller on `db_path`, resuming from `cursors`. The watch is in
/// place before this returns; everything else happens on the thread.
pub fn start(
    db_path: &Path,
    cursors: Vec<PollCursor>,
    router: RouterSender,
    symbols: SymbolIndexes,
) -> io::Result<PollerThread> {
    let (tx, rx) = mpsc::channel();
    let woke = Arc::new(AtomicBool::new(false));
    let ancestor_mode = Arc::new(AtomicBool::new(false));
    let backend = start_backend(tx.clone(), Arc::clone(&woke), Arc::clone(&ancestor_mode));
    let db = lexical_db_path(db_path);
    // macOS: FSEvents does not report in-place writes to the open WAL, so
    // the two files are also watched through kqueue (see `vnode_watch`).
    #[cfg(target_os = "macos")]
    let vnodes = {
        let (wake_tx, wake_flag) = (tx.clone(), Arc::clone(&woke));
        let files = vec![db.clone(), wal_path(&db)];
        match vnode_watch::VnodeWatch::start(&files, move || {
            if !wake_flag.swap(true, Ordering::AcqRel) {
                let _ = wake_tx.send(Message::Wake);
            }
        }) {
            Ok(watch) => Some(watch),
            Err(_) => {
                log::warn(
                    "cannot watch the OpenCode WAL for writes; the database may be read late",
                );
                None
            }
        }
    };
    let mut worker = Worker {
        db,
        #[cfg(target_os = "macos")]
        vnodes,
        backend,
        watched: None,
        woke,
        ancestor_mode,
        router,
        symbols,
        start_ms: now_ms(),
        plans: cursors
            .into_iter()
            .filter_map(|c| {
                Some((
                    Set::from_key(&c.table_set)?,
                    // A stored cursor reads back to its lookback.
                    Plan {
                        cursor: c.cursor_ms,
                        floor: i64::MIN,
                    },
                ))
            })
            .collect(),
        seen: HashMap::new(),
        last_query: None,
        last_scan: None,
        trailing: None,
        skipped: 0,
        router_gone: false,
    };
    worker.watch();
    let handle = thread::Builder::new()
        .name("traction-opencode-poller".to_owned())
        .spawn(move || worker.run(&rx))?;
    Ok(PollerThread { tx, handle })
}

/// The database path with its folder canonicalized when it exists, so the
/// watcher's paths and ours agree (`/var` vs `/private/var`).
fn lexical_db_path(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) if folder.is_dir() => {
            paths::canonical_or_lexical(folder).join(name)
        }
        _ => path.to_path_buf(),
    }
}

fn start_backend(
    tx: Sender<Message>,
    woke: Arc<AtomicBool>,
    ancestor_mode: Arc<AtomicBool>,
) -> Option<RecommendedWatcher> {
    let handler = move |result: notify::Result<notify::Event>| {
        // Backend errors carry paths; they are never logged. An error
        // might hide a change, so it wakes like one.
        let relevant = match &result {
            Ok(event) => {
                !matches!(event.kind, EventKind::Access(_))
                    && (ancestor_mode.load(Ordering::Acquire)
                        || event.paths.iter().any(|p| is_watched_name(p)))
            }
            Err(_) => true,
        };
        // One pending wake at most: the queue stays bounded.
        if relevant && !woke.swap(true, Ordering::AcqRel) {
            let _ = tx.send(Message::Wake);
        }
    };
    let config = Config::default().with_event_kinds(
        EventKindMask::CREATE
            | EventKindMask::REMOVE
            | EventKindMask::MODIFY_DATA
            | EventKindMask::MODIFY_NAME,
    );
    match RecommendedWatcher::new(handler, config) {
        Ok(backend) => Some(backend),
        Err(_) => {
            log::warn("the OS file watcher could not start; the OpenCode database is not polled");
            None
        }
    }
}

/// `<db>-wal`.
#[cfg(target_os = "macos")]
fn wal_path(db: &Path) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push("-wal");
    PathBuf::from(name)
}

fn is_watched_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| WATCHED_NAMES.contains(&name))
}

struct Worker {
    /// The database file.
    db: PathBuf,
    backend: Option<RecommendedWatcher>,
    #[cfg(target_os = "macos")]
    vnodes: Option<vnode_watch::VnodeWatch>,
    /// The folder the watch is on (the database's, or an ancestor's).
    watched: Option<PathBuf>,
    woke: Arc<AtomicBool>,
    /// Whether the watch is on an ancestor (any change wakes then).
    ancestor_mode: Arc<AtomicBool>,
    router: RouterSender,
    symbols: SymbolIndexes,
    /// When the poller started: the first cursor of a set in a database
    /// that did not exist yet.
    start_ms: i64,
    plans: HashMap<Set, Plan>,
    /// Ids already handed over from rows within the lookback of each set's
    /// cursor (which the next query reads again), with their row time.
    seen: HashMap<Set, HashMap<String, i64>>,
    last_query: Option<Instant>,
    /// The last process scan and its answer.
    last_scan: Option<(Instant, bool)>,
    /// When the one trailing run happens, and whether it first scans for an
    /// OpenCode process again (a wake answered from a fresh "not running").
    trailing: Option<(Instant, bool)>,
    skipped: u64,
    router_gone: bool,
}

impl Worker {
    fn run(mut self, rx: &Receiver<Message>) {
        // Every set already in the database gets its first cursor now, so
        // what OpenCode writes from here on is never mistaken for history,
        // however late the first query comes. One read, nothing mapped.
        self.seed();
        loop {
            let message = match self.trailing {
                // Blocks with no timeout unless a trailing run is due.
                None => rx.recv().ok(),
                Some((at, rescan)) => {
                    match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                        Ok(message) => Some(message),
                        Err(RecvTimeoutError::Timeout) => {
                            self.trailing = None;
                            if !rescan || self.opencode_alive() {
                                self.query_after_gap();
                            }
                            if self.router_gone {
                                break;
                            }
                            continue;
                        }
                        Err(RecvTimeoutError::Disconnected) => None,
                    }
                }
            };
            match message {
                Some(Message::Wake) => {
                    self.woke.store(false, Ordering::Release);
                    self.wake();
                    if self.router_gone {
                        break;
                    }
                }
                Some(Message::Stop) | None => break,
            }
        }
    }

    /// Watches the database's folder once it exists, else its nearest
    /// existing ancestor, moving down as folders appear.
    fn watch(&mut self) {
        let Some(backend) = self.backend.as_mut() else {
            return;
        };
        let Some(folder) = self.db.parent() else {
            return;
        };
        loop {
            let target = if folder.is_dir() {
                Some(folder)
            } else {
                folder.ancestors().find(|dir| dir.is_dir())
            };
            let Some(target) = target else {
                return;
            };
            if self.watched.as_deref() == Some(target) {
                return;
            }
            if let Some(previous) = self.watched.take() {
                let _ = backend.unwatch(&previous);
            }
            if backend.watch(target, RecursiveMode::NonRecursive).is_err() {
                log::warn("cannot watch the OpenCode database folder; it is not polled");
                return;
            }
            self.watched = Some(target.to_path_buf());
            let at_folder = target == folder;
            self.ancestor_mode.store(!at_folder, Ordering::Release);
            if at_folder {
                return;
            }
            // Moved to an ancestor: a deeper folder created in the
            // meantime sends no event, so look again.
        }
    }

    /// A notification arrived.
    fn wake(&mut self) {
        // A WAL created or replaced since the last wake needs a new watch.
        #[cfg(target_os = "macos")]
        if let Some(vnodes) = self.vnodes.as_mut() {
            vnodes.rearm();
        }
        let was_ancestor = self.watched.as_deref() != self.db.parent();
        self.watch();
        if was_ancestor && self.watched.as_deref() != self.db.parent() {
            // Still waiting for the folder: nothing to read yet.
            return;
        }
        if !self.db.is_file() || self.trailing.is_some() {
            // A trailing run is already due.
            return;
        }
        if !self.opencode_alive() {
            return;
        }
        self.query_after_gap();
    }

    /// Queries now, or (inside the gap since the last query) schedules the
    /// one trailing query.
    fn query_after_gap(&mut self) {
        let now = Instant::now();
        match self.last_query {
            Some(last) if now < last + MIN_QUERY_GAP => {
                self.trailing = Some((last + MIN_QUERY_GAP, false));
            }
            _ => self.query_guarded(),
        }
    }

    /// One process scan per [`MIN_QUERY_GAP`] at most. A wake answered from a
    /// still-fresh "not running" schedules one rescan when the answer
    /// expires, so an OpenCode that started just after the scan is found
    /// without waiting for another write.
    fn opencode_alive(&mut self) -> bool {
        let now = Instant::now();
        if let Some((at, alive)) = self.last_scan
            && now < at + MIN_QUERY_GAP
        {
            if !alive && self.trailing.is_none() {
                self.trailing = Some((at + MIN_QUERY_GAP, true));
            }
            return alive;
        }
        let alive = liveness::opencode_running();
        self.last_scan = Some((now, alive));
        alive
    }

    /// The start-up seed (see [`db::Pass::Seed`]).
    fn seed(&mut self) {
        if !self.db.is_file() {
            return;
        }
        self.run_pass(db::Pass::Seed);
    }

    fn query_guarded(&mut self) {
        self.last_query = Some(Instant::now());
        if !self.db.is_file() {
            return;
        }
        if catch_unwind(AssertUnwindSafe(|| self.query())).is_err() {
            log::warn("the OpenCode poller failed (reason: panic)");
        }
    }

    fn skip(&mut self, reason: Reason) {
        self.skipped += 1;
        log::warn_counted(
            match reason {
                "master_query_failed" => {
                    "OpenCode poller: skipped a read (reason: master_query_failed)"
                }
                "set_query_failed" => {
                    "OpenCode poller: skipped a table set (reason: set_query_failed)"
                }
                "no_call_id" => "OpenCode poller: skipped a row (reason: no_call_id)",
                "bad_timestamp" => "OpenCode poller: skipped a row (reason: bad_timestamp)",
                _ => "OpenCode poller: skipped a row (reason: invalid_row)",
            },
            self.skipped,
        );
    }

    fn query(&mut self) {
        self.run_pass(db::Pass::Read);
    }

    /// Opens the database read-only, reads every table set (see
    /// [`db::read`]) and hands the result to the Router.
    fn run_pass(&mut self, pass: db::Pass) {
        let conn = match open_read_only(&self.db) {
            Ok(conn) => conn,
            Err(_) => {
                self.skip("master_query_failed");
                return;
            }
        };
        let mut reasons: Vec<Reason> = Vec::new();
        let ctx = db::Context {
            pass,
            now_ms: now_ms(),
            start_ms: self.start_ms,
            seeded_any: !self.plans.is_empty(),
        };
        let reads = db::read(&conn, &self.plans, &ctx, &self.symbols, &mut |reason| {
            reasons.push(reason);
        });
        // Closed before anything is handed on.
        drop(conn);
        for reason in reasons {
            self.skip(reason);
        }
        let Ok(reads) = reads else {
            self.skip("master_query_failed");
            return;
        };
        for read in reads {
            if !self.hand_over(read) {
                self.router_gone = true;
                return;
            }
        }
    }

    /// Sends one set's new events and cursor. `false` when the Router is
    /// gone.
    fn hand_over(&mut self, read: db::SetRead) -> bool {
        let previous = self.plans.get(&read.set).map(|plan| plan.cursor);
        let mut seen = self.seen.remove(&read.set).unwrap_or_default();
        // Rows inside the lookback are read again; what was already handed
        // over never reaches the Router twice.
        let fresh: Vec<Mapped> = read
            .events
            .into_iter()
            .filter(|mapped| !seen.contains_key(&mapped.event.event_id))
            .collect();
        let moved = previous != Some(read.cursor_ms);
        for mapped in &fresh {
            seen.insert(mapped.event.event_id.clone(), mapped.row_ms);
        }
        let horizon = read.cursor_ms.saturating_sub(db::LOOKBACK_MS);
        seen.retain(|_, row_ms| *row_ms >= horizon);
        if !read.first_sight && fresh.is_empty() && !moved {
            self.seen.insert(read.set, seen);
            return true;
        }
        let key = read.set.as_str().to_owned();
        let mut events = fresh
            .into_iter()
            .map(|m| TailedItem::Event(Box::new(m.event)));
        loop {
            let chunk: Vec<TailedItem> = events.by_ref().take(MAX_BATCH_EVENTS).collect();
            let last = chunk.len() < MAX_BATCH_EVENTS;
            // Only the last chunk moves the cursor; an earlier one repeats
            // the stored value (a replay after a crash is absorbed by ids).
            let cursor_ms = if last {
                read.cursor_ms
            } else {
                previous.unwrap_or(read.cursor_ms)
            };
            let cursor = PollCursor {
                table_set: key.clone(),
                cursor_ms,
            };
            if self.router.send_polled(chunk, cursor).is_err() {
                return false;
            }
            if last {
                break;
            }
        }
        self.plans.insert(
            read.set,
            Plan {
                cursor: read.cursor_ms,
                floor: read.floor_ms,
            },
        );
        self.seen.insert(read.set, seen);
        true
    }
}

/// Opens `path` `mode=ro` (never creating, never writing) with
/// `query_only` on and a short busy timeout.
fn open_read_only(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(
        sqlite_uri(path),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.pragma_update(None, "query_only", "ON")?;
    Ok(conn)
}

/// `file:<path>?mode=ro` with the path percent-encoded.
fn sqlite_uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut uri = String::from("file:");
    // A Windows drive path needs a leading slash after `file:`.
    if text.as_bytes().get(1) == Some(&b':') {
        uri.push('/');
    }
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => {
                uri.push(char::from(byte));
            }
            other => uri.push_str(&format!("%{other:02X}")),
        }
    }
    uri.push_str("?mode=ro");
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_uri_is_read_only_and_encodes_special_characters() {
        assert_eq!(
            sqlite_uri(Path::new("/home/u/my db#1/opencode.db")),
            "file:/home/u/my%20db%231/opencode.db?mode=ro"
        );
        assert_eq!(
            sqlite_uri(Path::new("C:\\Users\\u\\opencode.db")),
            "file:/C:/Users/u/opencode.db?mode=ro"
        );
    }

    #[test]
    fn only_the_database_files_wake_the_poller() {
        for good in ["/d/opencode.db", "/d/opencode.db-wal", "/d/opencode.db-shm"] {
            assert!(is_watched_name(Path::new(good)), "{good}");
        }
        for bad in ["/d/auth.json", "/d/log/2026.log", "/d/opencode.db.bak"] {
            assert!(!is_watched_name(Path::new(bad)), "{bad}");
        }
    }
}
