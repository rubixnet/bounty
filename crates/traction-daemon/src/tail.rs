//! The Harness-agnostic log tail engine: watches a root folder, reads the
//! Harness log files under it as they grow and hands what a [`Source`]
//! maps from each line to the Router.
//!
//! - **Watch.** The root is watched recursively with OS notifications
//!   (FSEvents, inotify, `ReadDirectoryChangesW`); the thread blocks with no
//!   timeout between them, so there is no idle polling. Until the root
//!   exists, its nearest existing ancestor is watched (not recursively)
//!   until it appears. Which files under the root are logs is the
//!   [`Source`]'s rule ([`Source::is_log`]); a folder is scanned only once
//!   it is watched (see [`watched_logs`]).
//! - **Resume.** Each file is tracked by path, file identity (inode +
//!   device on Unix, volume serial + file index on Windows) and the byte
//!   offset just past its last committed line, persisted in
//!   `transcript_offset` (keyed by the Source's Harness and the path) in
//!   the same writer transaction as the events read up to it. A changed
//!   identity or a file shorter than its offset is reread from 0
//!   (deterministic event IDs absorb the repeats).
//! - **Held lines.** A Source may hold a line it cannot map yet
//!   ([`Source::holding`]): the saved offset never passes the first held
//!   line, so a restart reads it again; reading in memory carries on.
//! - **First sight.** At a Source's first-ever start (recorded once per
//!   Harness), every existing log starts at its end; any file seen later
//!   with no stored offset was created after that and starts at 0.
//! - **Vanished files.** When a Source asks for it
//!   ([`Source::FORGET_VANISHED`]), a log that disappears has its offset
//!   row dropped.
//! - **Lines.** Only complete lines (up to the last `\n`) are read. A
//!   malformed line is skipped and logged by reason code only; a line
//!   longer than [`MAX_LINE_BYTES`] is skipped without being buffered.
//! - **Hints.** A path another component reports is a hint, never trusted:
//!   it is read only when it canonicalizes to a log under the root.
//!
//! Windows opens logs with `FILE_SHARE_READ | FILE_SHARE_WRITE |
//! FILE_SHARE_DELETE`, so the Harness can keep appending, renaming or
//! deleting them while they are read. Log text never reaches a log line,
//! and paths only reach SQLite as `transcript_offset.path`.

use crate::contained as open;

use crate::clock::now_ms_i64 as now_ms;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, Metadata};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use crate::log;
use crate::paths;
use crate::router::{RouterSender, TailedItem};
use crate::storage::{OffsetKey, TailerStartRow, TailerState, TranscriptOffset};
use notify::event::EventKind;
use notify::{Config, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher, WatcherKind};
use traction_core::HarnessId;

/// Lines longer than this are skipped (never buffered whole).
pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
/// Events handed to the Router per batch (each batch commits its offset).
const MAX_BATCH_EVENTS: usize = 256;
/// Notifications queued before new ones are dropped; a drop schedules a
/// full rescan, so nothing is missed.
const MAX_QUEUED_NOTIFICATIONS: usize = 4096;
/// Hints remembered as already sent before the set is cleared.
const MAX_SENT_HINTS: usize = 4096;

/// The fixed log lines of one Source (log lines are `&'static str`).
pub struct Messages {
    /// The OS file watcher could not start.
    pub no_watcher: &'static str,
    /// The root exists but cannot be watched.
    pub root_unwatchable: &'static str,
    /// A new folder under the root cannot be watched (inotify).
    pub folder_unwatchable: &'static str,
    /// A line longer than [`MAX_LINE_BYTES`] was skipped.
    pub line_too_long: &'static str,
}

/// Where a line starts in its file, for IDs of records without their own.
#[derive(Debug, Clone, Copy)]
pub struct LineAt<'a> {
    pub identity: &'a str,
    pub offset: u64,
}

/// One Harness's log format, plugged into the engine.
pub trait Source: Send + 'static {
    /// Per-file mapper state (fresh when a file is read from 0).
    type File: Default + Send;

    /// The Harness this Source's offsets and first start are keyed by.
    const HARNESS: HarnessId;
    /// The engine thread's name.
    const THREAD: &'static str;
    const MESSAGES: Messages;
    /// Whether a log that disappears has its offset row dropped.
    const FORGET_VANISHED: bool = false;
    /// The deepest a log lies below the root (path components, the file
    /// name included). Folders are scanned no deeper.
    const MAX_DEPTH: usize;
    /// A Codex root must be watchable before reading, and can disappear
    /// independently of the other sources.
    const STRICT_ROOT: bool = false;

    fn enroll(&mut self, _started_ms: i64) {}

    fn scan_folder(&self, _relative: &Path) -> bool {
        true
    }

    /// Whether `relative` (a path below the root) names a log.
    fn is_log(&self, relative: &Path) -> bool;

    /// Whether a file first read from a non-zero offset (first sight
    /// mid-file, or a restart) needs its first line ([`Source::first_line`]).
    fn wants_first_line(&self, _file: &Self::File) -> bool {
        false
    }

    /// The file's first line, read once on demand without moving the
    /// offset.
    fn first_line(&mut self, _file: &mut Self::File, _line: &[u8]) {}

    /// Maps one complete line (without its `\n`), pushing what it yields.
    /// `Err` is a fixed reason message; the line is skipped.
    fn map_line(
        &mut self,
        file: &mut Self::File,
        line: &[u8],
        at: LineAt<'_>,
        out: &mut Vec<TailedItem>,
    ) -> Result<(), &'static str>;

    /// Whether the file's state holds a line not yet mapped: while it
    /// does, the saved offset stays before the first held line.
    fn holding(&self, _file: &Self::File) -> bool {
        false
    }
}

enum Message {
    Changed(Vec<PathBuf>),
    /// A reported log path, not yet validated.
    Hint(PathBuf),
    Stop,
}

/// An engine thread. [`TailThread::stop`] joins it.
pub struct TailThread {
    tx: Sender<Message>,
    handle: JoinHandle<()>,
    pub(crate) health: tokio::sync::watch::Receiver<crate::doctor::WatchState>,
    pub(crate) last_processed: Arc<std::sync::atomic::AtomicI64>,
}

/// Where other components send paths they saw reported. Cheap to clone;
/// never blocks.
#[derive(Clone)]
pub struct Hints {
    tx: Sender<Message>,
    sent: Arc<Mutex<HashSet<PathBuf>>>,
    accepts: fn(&Path) -> bool,
}

impl Hints {
    /// Queues `path` for the engine to validate, once per distinct path.
    pub fn hint(&self, path: PathBuf) {
        if !path.is_absolute() || !(self.accepts)(&path) {
            return;
        }
        let Ok(mut sent) = self.sent.lock() else {
            return;
        };
        if sent.len() >= MAX_SENT_HINTS {
            sent.clear();
        }
        if sent.insert(path.clone()) {
            let _ = self.tx.send(Message::Hint(path));
        }
    }
}

impl TailThread {
    /// A handle for reported log paths; `accepts` is a cheap pre-check
    /// (the engine validates every hint against the root).
    pub fn hints(&self, accepts: fn(&Path) -> bool) -> Hints {
        Hints {
            tx: self.tx.clone(),
            sent: Arc::new(Mutex::new(HashSet::new())),
            accepts,
        }
    }

    pub fn stop(self) -> thread::Result<()> {
        let _ = self.tx.send(Message::Stop);
        self.handle.join()
    }
}

/// One log's read position.
struct FileState<F> {
    identity: String,
    /// Just past the last line read (in memory).
    offset: u64,
    /// The start of the first held line, while the Source holds one.
    held_from: Option<u64>,
    /// The Source's mapper state.
    mapper: F,
}

impl<F: Default> FileState<F> {
    fn new(identity: String, offset: u64) -> Self {
        Self {
            identity,
            offset,
            held_from: None,
            mapper: F::default(),
        }
    }

    /// The offset safe to persist.
    fn committed(&self) -> u64 {
        self.held_from.unwrap_or(self.offset)
    }
}

/// Starts the engine for `source` on `root`. Before returning it starts
/// the watch and, on the Source's first-ever start, pins every existing
/// log at its end, so anything appended after `start` returns is read.
/// Reading (including catching up on stored files) happens on the engine
/// thread.
pub fn start<S: Source>(
    source: S,
    root: &Path,
    state: TailerState,
    router: RouterSender,
) -> io::Result<TailThread> {
    start_source(source, root, state, router, S::HARNESS.as_str().to_owned())
}

pub(crate) fn start_source<S: Source>(
    source: S,
    root: &Path,
    state: TailerState,
    router: RouterSender,
    source_key: String,
) -> io::Result<TailThread> {
    let (tx, rx) = mpsc::channel();
    let last_processed = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let queued = Arc::new(AtomicUsize::new(0));
    let overflowed = Arc::new(AtomicBool::new(false));
    let backend = start_backend::<S>(tx.clone(), Arc::clone(&queued), Arc::clone(&overflowed));
    let (health_tx, health) = tokio::sync::watch::channel(crate::doctor::WatchState::Unavailable);
    let mut worker = Worker {
        source,
        source_key,
        root_identity: None,
        last_processed: last_processed.clone(),
        root: std::path::absolute(root)?,
        backend,
        root_watched: false,
        ancestor_watched: None,
        router,
        files: HashMap::new(),
        queued,
        overflowed,
        malformed: 0,
        router_gone: false,
        health: health_tx,
    };
    worker.watch();
    for stored in state.offsets {
        let Ok(offset) = u64::try_from(stored.offset) else {
            continue;
        };
        worker
            .files
            .insert(stored.path, FileState::new(stored.file_identity, offset));
    }
    if state.started_ms.is_none() {
        worker.pin_existing_at_end();
    }
    let handle = thread::Builder::new()
        .name(S::THREAD.to_owned())
        .spawn(move || worker.run(&rx))?;
    Ok(TailThread {
        tx,
        handle,
        health,
        last_processed,
    })
}

fn start_backend<S: Source>(
    tx: Sender<Message>,
    queued: Arc<AtomicUsize>,
    overflowed: Arc<AtomicBool>,
) -> Option<RecommendedWatcher> {
    let handler = move |result: notify::Result<notify::Event>| {
        // Backend errors carry paths; they are never logged.
        let paths = match result {
            Ok(event) if matches!(event.kind, EventKind::Access(_)) => return,
            Ok(event) => event.paths,
            Err(_) => {
                overflowed.store(true, Ordering::Release);
                Vec::new()
            }
        };
        if queued.fetch_add(1, Ordering::AcqRel) >= MAX_QUEUED_NOTIFICATIONS {
            queued.fetch_sub(1, Ordering::AcqRel);
            overflowed.store(true, Ordering::Release);
            return;
        }
        if tx.send(Message::Changed(paths)).is_err() {
            queued.fetch_sub(1, Ordering::AcqRel);
        }
    };
    let config = Config::default()
        .with_follow_symlinks(false)
        .with_event_kinds(
            EventKindMask::CREATE
                | EventKindMask::REMOVE
                | EventKindMask::MODIFY_DATA
                | EventKindMask::MODIFY_NAME,
        );
    match RecommendedWatcher::new(handler, config) {
        Ok(backend) => Some(backend),
        Err(_) => {
            log::warn(S::MESSAGES.no_watcher);
            None
        }
    }
}

struct Worker<S: Source> {
    source: S,
    source_key: String,
    root_identity: Option<String>,
    last_processed: Arc<std::sync::atomic::AtomicI64>,
    /// Canonical root folder.
    root: PathBuf,
    backend: Option<RecommendedWatcher>,
    root_watched: bool,
    /// The existing ancestor watched while the root does not exist.
    ancestor_watched: Option<PathBuf>,
    router: RouterSender,
    /// Read positions by log path.
    files: HashMap<String, FileState<S::File>>,
    queued: Arc<AtomicUsize>,
    overflowed: Arc<AtomicBool>,
    malformed: u64,
    router_gone: bool,
    health: tokio::sync::watch::Sender<crate::doctor::WatchState>,
}

impl<S: Source> Worker<S> {
    fn run(mut self, rx: &Receiver<Message>) {
        self.forget_missing();
        self.rescan();
        // Blocks with no timeout: no idle polling.
        while let Ok(message) = rx.recv() {
            let changed = match message {
                Message::Changed(changed) => changed,
                Message::Hint(path) => {
                    if let Some(target) = self.hint_target(&path) {
                        self.read(&target);
                    }
                    if self.router_gone {
                        break;
                    }
                    continue;
                }
                Message::Stop => break,
            };
            self.queued.fetch_sub(1, Ordering::AcqRel);
            if self.overflowed.swap(false, Ordering::AcqRel) {
                self.watch();
                self.forget_missing();
                self.rescan();
            } else {
                for path in changed {
                    self.changed(&path);
                }
            }
            if self.router_gone {
                break;
            }
        }
    }

    /// Watches the root recursively once it exists, else its nearest
    /// existing ancestor (not recursively) for the next folder down to
    /// appear.
    ///
    /// Moving the watch down a level re-checks at once: a deeper folder
    /// created before the new watch was in place (`mkdir -p` in one go)
    /// sends no event to it, so without the re-check the engine would wait
    /// on an ancestor forever.
    fn watch(&mut self) {
        use crate::doctor::WatchState;
        self.update_watch();
        self.health.send_replace(if self.root_watched {
            WatchState::Ready
        } else if self.ancestor_watched.is_some() {
            WatchState::Waiting
        } else {
            WatchState::Unavailable
        });
    }

    fn update_watch(&mut self) {
        if self.root_watched && !S::STRICT_ROOT {
            return;
        }
        let Some(backend) = self.backend.as_mut() else {
            return;
        };
        if S::STRICT_ROOT {
            let identity = open::directory(&self.root, Path::new(""))
                .and_then(|dir| open::file_identity(&dir, &dir.metadata()?))
                .ok();
            if self.root_watched && self.root_identity == identity {
                return;
            }
            if self.root_watched {
                let _ = backend.unwatch(&self.root);
                self.root_watched = false;
            }
            self.root_identity = identity;
        }
        loop {
            if open::directory(&self.root, Path::new("")).is_ok() {
                if S::STRICT_ROOT {
                    // Observe deletion/replacement of the root itself, even
                    // on backends that watch via a handle inside the root.
                    let parent = self.root.parent().expect("sessions has a parent");
                    if self.ancestor_watched.as_deref() != Some(parent)
                        && backend.watch(parent, RecursiveMode::NonRecursive).is_ok()
                        && let Some(old) = self.ancestor_watched.replace(parent.to_path_buf())
                    {
                        let _ = backend.unwatch(&old);
                    }
                } else if let Some(ancestor) = self.ancestor_watched.take() {
                    let _ = backend.unwatch(&ancestor);
                }
                if backend.watch(&self.root, RecursiveMode::Recursive).is_ok() {
                    self.root_watched = true;
                } else {
                    log::warn(S::MESSAGES.root_unwatchable);
                }
                return;
            }
            let Some(ancestor) = self
                .root
                .ancestors()
                .skip(1)
                .find(|dir| open::directory(dir, Path::new("")).is_ok())
            else {
                return;
            };
            if self.ancestor_watched.as_deref() == Some(ancestor) {
                return;
            }
            if let Some(previous) = self.ancestor_watched.take() {
                let _ = backend.unwatch(&previous);
            }
            if backend
                .watch(ancestor, RecursiveMode::NonRecursive)
                .is_err()
            {
                return;
            }
            self.ancestor_watched = Some(ancestor.to_path_buf());
        }
    }

    /// Every log currently on disk.
    fn logs(&mut self) -> Vec<PathBuf> {
        if S::STRICT_ROOT && !self.root_watched {
            return Vec::new();
        }
        let root = self.root.clone();
        let mut found = Vec::new();
        self.scan_folder(&root, 0, &mut found);
        found
    }

    /// Collects the logs in `folder` (`depth` components below the root)
    /// and, down to [`Source::MAX_DEPTH`], its subfolders. A subfolder is
    /// listed only once it is watched (see [`watched_logs`]).
    fn scan_folder(&mut self, folder: &Path, depth: usize, found: &mut Vec<PathBuf>) {
        let Ok(relative) = folder.strip_prefix(&self.root) else {
            return;
        };
        if !self.source.scan_folder(relative) || open::directory(&self.root, relative).is_err() {
            return;
        }
        let entries = if depth == 0 {
            list(folder)
        } else {
            watched_logs::<_, S>(self.backend.as_mut(), folder)
        };
        for (path, is_dir) in entries {
            if is_dir {
                if depth + 2 <= S::MAX_DEPTH {
                    self.scan_folder(&path, depth + 1, found);
                }
            } else if self.is_log(&path) {
                found.push(path);
            }
        }
    }

    fn is_log(&self, path: &Path) -> bool {
        path.strip_prefix(&self.root)
            .is_ok_and(|rest| self.source.is_log(rest))
    }

    fn open_log(&self, path: &Path) -> io::Result<(File, Metadata, String)> {
        #[cfg(unix)]
        if S::STRICT_ROOT {
            use std::os::unix::fs::MetadataExt;
            let meta = path.symlink_metadata()?;
            if !meta.is_file() || meta.nlink() != 1 {
                return Err(io::Error::other("not a regular, singly linked log"));
            }
        }
        let opened = open(&self.root, path)?;
        if S::STRICT_ROOT && !open::single_link(&opened.0)? {
            return Err(io::Error::other("log has multiple filesystem links"));
        }
        Ok(opened)
    }

    /// First-ever start: every existing log starts at its end, and that
    /// start is recorded with those offsets.
    fn pin_existing_at_end(&mut self) {
        let started_ms = now_ms();
        self.source.enroll(started_ms);
        let mut offsets = Vec::new();
        for path in self.logs() {
            let Some(key) = path_key(&path) else { continue };
            if self.files.contains_key(&key) {
                continue;
            }
            let Ok((_, meta, identity)) = self.open_log(&path) else {
                continue;
            };
            offsets.push(offset_row(&self.source_key, &key, &identity, meta.len()));
            self.files.insert(key, FileState::new(identity, meta.len()));
        }
        let start = TailerStartRow {
            source_key: self.source_key.clone(),
            started_ms,
            offsets,
        };
        if self.router.send_tailer_start(start).is_err() {
            self.router_gone = true;
        }
    }

    /// Reads every log on disk from its position.
    fn rescan(&mut self) {
        for path in self.logs() {
            self.read(&path);
            if self.router_gone {
                return;
            }
        }
    }

    /// Drops the state (and, for a Source that asks, the stored row) of
    /// every tracked log no longer on disk.
    fn forget_missing(&mut self) {
        if !S::FORGET_VANISHED || (S::STRICT_ROOT && !self.root_watched) {
            return;
        }
        let gone: Vec<String> = self
            .files
            .keys()
            .filter(|key| {
                let path = Path::new(key);
                path.starts_with(&self.root)
                    && path
                        .symlink_metadata()
                        .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
            })
            .cloned()
            .collect();
        for key in gone {
            self.forget(&key);
        }
    }

    fn forget(&mut self, key: &str) {
        if !S::FORGET_VANISHED || self.files.remove(key).is_none() {
            return;
        }
        let row = OffsetKey {
            source_key: self.source_key.clone(),
            path: key.to_owned(),
        };
        if self.router.send_forget_offset(row).is_err() {
            self.router_gone = true;
        }
    }

    fn changed(&mut self, path: &Path) {
        if !self.root_watched || (S::STRICT_ROOT && self.root.starts_with(path)) {
            let previous = self.root_identity.clone();
            let was_watched = self.root_watched;
            self.watch();
            if self.root_watched && (!was_watched || previous != self.root_identity) {
                self.rescan();
            }
            return;
        }
        let Some(spelled) = self.under_root(path) else {
            return;
        };
        let Ok(relative) = spelled.strip_prefix(&self.root) else {
            return;
        };
        let depth = relative.components().count();
        if depth == 0 || depth > S::MAX_DEPTH {
            return;
        }
        if depth < S::MAX_DEPTH && open::directory(&self.root, relative).is_ok() {
            // A new folder: its logs may predate its watch.
            let mut found = Vec::new();
            self.scan_folder(&spelled, depth, &mut found);
            for log in found {
                self.read(&log);
            }
        } else if self.is_log(&spelled) {
            match fs::symlink_metadata(&spelled) {
                Ok(meta) if meta.is_file() => self.read(&spelled),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    if let Some(key) = path_key(&spelled) {
                        self.forget(&key);
                    }
                }
                _ => {}
            }
        }
    }

    /// Normalize an alternate spelling of the configured root only.
    fn under_root(&self, path: &Path) -> Option<PathBuf> {
        for prefix in path.ancestors() {
            if prefix == self.root || paths::same(prefix, &self.root) {
                return Some(self.root.join(path.strip_prefix(prefix).ok()?));
            }
        }
        None
    }

    fn hint_target(&self, path: &Path) -> Option<PathBuf> {
        hint_target(&self.root, path, |rest| self.source.is_log(rest))
    }

    /// Reads `path` from its position to the last complete line, handing
    /// the mapped items to the Router in batches, each with its offset.
    fn read(&mut self, path: &Path) {
        let Some(key) = path_key(path) else { return };
        let Ok((file, meta, identity)) = self.open_log(path) else {
            return;
        };
        let len = meta.len();
        let mut state = self
            .files
            .remove(&key)
            .unwrap_or_else(|| FileState::new(identity.clone(), 0));
        let mut dirty = false;
        if state.identity != identity || len < state.offset {
            state = FileState::new(identity, 0);
            dirty = true;
        }
        if len > state.offset || dirty {
            if state.offset > 0 && self.source.wants_first_line(&state.mapper) {
                self.prime(path, &mut state);
            }
            self.read_lines(&key, file, len, &mut state, dirty);
        }
        self.files.insert(key, state);
    }

    /// Hands the Source the file's first line (read through a second
    /// handle, so the reading position is untouched).
    fn prime(&mut self, path: &Path, state: &mut FileState<S::File>) {
        let Ok((file, _, identity)) = self.open_log(path) else {
            return;
        };
        if identity != state.identity {
            return;
        }
        let mut reader = BufReader::with_capacity(64 * 1024, file.take(MAX_LINE_BYTES as u64 + 1));
        let mut line = Vec::new();
        if reader.read_until(b'\n', &mut line).is_ok() && line.last() == Some(&b'\n') {
            line.pop();
            self.source.first_line(&mut state.mapper, &line);
        }
    }

    fn read_lines(
        &mut self,
        key: &str,
        mut file: File,
        len: u64,
        state: &mut FileState<S::File>,
        dirty: bool,
    ) {
        if file.seek(SeekFrom::Start(state.offset)).is_err() {
            return;
        }
        let mut reader = BufReader::with_capacity(64 * 1024, file.take(len - state.offset));
        let mut pending: Vec<TailedItem> = Vec::new();
        let mut line: Vec<u8> = Vec::new();
        let mut skipping = false;
        let mut line_start = state.offset;
        let mut position = state.offset;
        let mut flushed = !dirty;
        loop {
            let buffer = match reader.fill_buf() {
                Ok([]) | Err(_) => break,
                Ok(buffer) => buffer,
            };
            let (chunk, complete) = match buffer.iter().position(|&b| b == b'\n') {
                Some(at) => (&buffer[..at], true),
                None => (buffer, false),
            };
            if !skipping {
                if line.len() + chunk.len() > MAX_LINE_BYTES {
                    skipping = true;
                    line = Vec::new();
                } else {
                    line.extend_from_slice(chunk);
                }
            }
            let used = chunk.len() + usize::from(complete);
            reader.consume(used);
            position += used as u64;
            if !complete {
                continue;
            }
            if skipping {
                self.skipped(S::MESSAGES.line_too_long);
            } else if !line.iter().all(u8::is_ascii_whitespace) {
                let at = LineAt {
                    identity: &state.identity,
                    offset: line_start,
                };
                if let Err(reason) =
                    self.source
                        .map_line(&mut state.mapper, &line, at, &mut pending)
                {
                    self.skipped(reason);
                }
            }
            if self.source.holding(&state.mapper) {
                state.held_from.get_or_insert(line_start);
            } else {
                state.held_from = None;
            }
            line.clear();
            skipping = false;
            line_start = position;
            state.offset = position;
            flushed = false;
            if pending.len() >= MAX_BATCH_EVENTS {
                self.flush(key, &state.identity, state.committed(), &mut pending);
                flushed = true;
            }
        }
        if !flushed {
            self.flush(key, &state.identity, state.committed(), &mut pending);
        }
    }

    fn skipped(&mut self, message: &'static str) {
        self.malformed += 1;
        log::warn_counted(message, self.malformed);
    }

    fn flush(&mut self, key: &str, identity: &str, offset: u64, pending: &mut Vec<TailedItem>) {
        let items = std::mem::take(pending);
        let mapped = !items.is_empty();
        if self
            .router
            .send_tailed(items, offset_row(&self.source_key, key, identity, offset))
            .is_err()
        {
            self.router_gone = true;
        } else if mapped {
            self.last_processed.store(now_ms(), Ordering::Relaxed);
        }
    }
}

/// A reported path is a hint only if it names a regular log under the
/// configured root without passing through a symbolic link.
pub fn hint_target(root: &Path, path: &Path, is_log: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let root = std::path::absolute(root).ok()?;
    let path = std::path::absolute(path).ok()?;
    let mut relative = PathBuf::new();
    for part in path.strip_prefix(&root).ok()?.components() {
        match part {
            Component::Normal(name) => relative.push(name),
            Component::ParentDir if !relative.as_os_str().is_empty() => {
                // Resolve only real directories: a link followed by ".."
                // need not point at its lexical parent.
                open::directory(&root, &relative).ok()?;
                relative.pop();
            }
            _ => return None,
        }
    }
    if !is_log(&relative) {
        return None;
    }
    let path = root.join(relative);
    open(&root, &path).ok()?;
    Some(path)
}

/// The entries of one folder, listed only once the folder is watched, so
/// that each is either listed here or notified later.
///
/// `notify`'s recursive inotify watch reports a new folder before it watches
/// it. An explicit `watch` is answered by the same `notify` thread, after the
/// watches it still owes, so it returns with the folder watched. Other
/// backends cover new folders natively, and FSEvents would restart its
/// stream (losing notifications) on every `watch`.
fn watched_logs<W: Watcher, S: Source>(
    backend: Option<&mut W>,
    folder: &Path,
) -> Vec<(PathBuf, bool)> {
    if let Some(backend) = backend
        && W::kind() == WatcherKind::Inotify
        && backend.watch(folder, RecursiveMode::NonRecursive).is_err()
    {
        log::warn(S::MESSAGES.folder_unwatchable);
    }
    list(folder)
}

/// The regular files and folders directly in `folder` (`true` for a
/// folder). Symlinks are neither.
fn list(folder: &Path) -> Vec<(PathBuf, bool)> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let kind = entry.file_type().ok()?;
            (kind.is_dir() || kind.is_file()).then(|| (entry.path(), kind.is_dir()))
        })
        .collect()
}

/// Whether `path`'s extension is `ext` (case-folded where the OS folds).
pub fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .is_some_and(|found| paths::name_matches(&found.to_string_lossy(), ext))
}

/// The stored key of a log path (UTF-8 only).
fn path_key(path: &Path) -> Option<String> {
    path.to_str().map(str::to_owned)
}

fn offset_row(source_key: &str, key: &str, identity: &str, offset: u64) -> TranscriptOffset {
    TranscriptOffset {
        source_key: source_key.to_owned(),
        path: key.to_owned(),
        file_identity: identity.to_owned(),
        offset: i64::try_from(offset).unwrap_or(i64::MAX),
        updated_ms: now_ms(),
    }
}

/// Opens a log for reading without blocking its writer, with its metadata
/// and identity. Fails for anything that is not a regular file.
fn open(root: &Path, path: &Path) -> io::Result<(File, Metadata, String)> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "log outside Harness root"))?;
    let file = open::log(root, relative)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a file"));
    }
    let identity = open::file_identity(&file, &meta)?;
    Ok((file, meta, identity))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Source whose logs are any `*.jsonl` one folder down.
    struct Probe;

    impl Source for Probe {
        type File = ();
        const HARNESS: HarnessId = HarnessId::ClaudeCode;
        const THREAD: &'static str = "probe";
        const MESSAGES: Messages = Messages {
            no_watcher: "probe",
            root_unwatchable: "probe",
            folder_unwatchable: "probe",
            line_too_long: "probe",
        };
        const MAX_DEPTH: usize = 2;
        fn is_log(&self, _: &Path) -> bool {
            true
        }
        fn map_line(
            &mut self,
            _: &mut (),
            _: &[u8],
            _: LineAt<'_>,
            _: &mut Vec<TailedItem>,
        ) -> Result<(), &'static str> {
            Ok(())
        }
    }

    fn file(path: &Path) {
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(path, b"{}\n").expect("file");
    }

    /// A watcher backend of a given kind whose watch on a new folder is not
    /// yet in place when the folder is reported. A writer creates the log
    /// before it is: no notification will ever mention the file.
    struct LateWatch<const INOTIFY: bool> {
        log: PathBuf,
        watched: Vec<(PathBuf, RecursiveMode)>,
    }

    impl<const INOTIFY: bool> LateWatch<INOTIFY> {
        fn on(log: PathBuf) -> Self {
            Self {
                log,
                watched: Vec::new(),
            }
        }

        fn writer_runs(&self) {
            fs::write(&self.log, b"{}\n").expect("log");
        }
    }

    impl<const INOTIFY: bool> Watcher for LateWatch<INOTIFY> {
        fn new<F: notify::EventHandler>(_: F, _: Config) -> notify::Result<Self> {
            unimplemented!("built with `on`")
        }

        /// Returns once the watch is in place; the writer got in first.
        fn watch(&mut self, path: &Path, mode: RecursiveMode) -> notify::Result<()> {
            self.writer_runs();
            self.watched.push((path.to_path_buf(), mode));
            Ok(())
        }

        fn unwatch(&mut self, _: &Path) -> notify::Result<()> {
            Ok(())
        }

        fn kind() -> notify::WatcherKind {
            if INOTIFY {
                notify::WatcherKind::Inotify
            } else {
                notify::WatcherKind::Fsevent
            }
        }
    }

    #[test]
    fn a_log_written_before_a_new_folders_watch_is_in_place_is_still_found() {
        let dir = tempfile::tempdir().expect("temp");
        let slug = dir.path().join("-code-app");
        fs::create_dir(&slug).expect("slug");
        let log = slug.join("abc.jsonl");
        let mut backend = LateWatch::<true>::on(log.clone());

        // The folder is reported while still empty, and the engine scans it.
        let found = watched_logs::<_, Probe>(Some(&mut backend), &slug);
        // An engine that did not wait for the watch scanned before this.
        backend.writer_runs();

        assert_eq!(found, vec![(log, false)]);
        assert_eq!(backend.watched, vec![(slug, RecursiveMode::NonRecursive)]);
    }

    /// The same race against the real inotify backend: its thread is held
    /// inside the new folder's notification, so it cannot yet have watched
    /// the folder.
    #[cfg(target_os = "linux")]
    #[test]
    fn real_inotify_is_watching_a_new_folder_before_it_is_scanned() {
        use std::time::Duration;

        let dir = tempfile::tempdir().expect("temp");
        let root = paths::canonicalize(dir.path()).expect("canonical");
        let slug = root.join("-code-app");
        let log = slug.join("abc.jsonl");

        let (reported_tx, reported) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let held = slug.clone();
        let mut first = true;
        let mut backend = RecommendedWatcher::new(
            move |result: notify::Result<notify::Event>| {
                if first && result.is_ok_and(|event| event.paths.contains(&held)) {
                    first = false;
                    let _ = reported_tx.send(());
                    let _ = released.recv();
                }
            },
            Config::default(),
        )
        .expect("watcher");
        backend
            .watch(&root, RecursiveMode::Recursive)
            .expect("watch root");

        fs::create_dir(&slug).expect("slug");
        reported
            .recv_timeout(Duration::from_secs(30))
            .expect("the new folder is reported");
        let (scanned_tx, scanned) = mpsc::channel();
        let scan = thread::spawn(move || {
            let found = watched_logs::<_, Probe>(Some(&mut backend), &slug);
            let _ = scanned_tx.send(found);
        });
        // A scan that waits for the watch cannot finish while the backend is
        // held; one that does not gets this long to list the empty folder.
        let early = scanned.recv_timeout(Duration::from_millis(500));
        fs::write(&log, b"{}\n").expect("log");
        drop(release);

        let found = early.unwrap_or_else(|_| {
            scanned
                .recv_timeout(Duration::from_secs(30))
                .expect("the scan finishes")
        });
        scan.join().expect("scan thread");
        assert_eq!(found, vec![(log, false)]);
    }

    /// FSEvents restarts its whole stream on every `watch`, losing what
    /// happens meanwhile; it and `ReadDirectoryChangesW` cover new
    /// subfolders natively.
    #[test]
    fn backends_that_cover_new_folders_natively_get_no_extra_watch() {
        let dir = tempfile::tempdir().expect("temp");
        let log = dir.path().join("abc.jsonl");
        file(&log);
        let mut backend = LateWatch::<false>::on(log.clone());

        let found = watched_logs::<_, Probe>(Some(&mut backend), dir.path());

        assert_eq!(found, vec![(log, false)]);
        assert!(backend.watched.is_empty());
    }
}
