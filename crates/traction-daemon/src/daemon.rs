//! Library-first daemon lifecycle: [`start`] brings every part up and returns
//! a [`DaemonHandle`]; [`DaemonHandle::shutdown`] stops accepting, flushes
//! the writer and returns once everything accepted is committed.
//!
//! Threads: one runs a single-threaded tokio runtime serving the bus, one is
//! the Project Router, one is the file watcher (plus the OS watch backend's
//! own), one is the SQLite writer. Startup order matters: data
//! folder, single-instance lock, token, device secret, database (and the
//! stored registry), listener, writer, Router, server. Nothing
//! in the data folder (token, device secret, database, later the socket) is
//! touched before the lock is held, and the lock is released only after
//! every thread has stopped. On macOS/Linux the bus socket is bound after the
//! TCP listener and removed on shutdown, before the lock is released.

use std::fmt;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use tokio::sync::oneshot;
use traction_core::HarnessId;

use crate::bus::Bus;
use crate::claude_code::tailer::{self, TailerThread};
use crate::codex;
use crate::commits::{self, CommitObserver};
use crate::config::{DaemonConfig, GLOBAL_IGNORE_FILE};
use crate::device_pause::DevicePauseStatus;
use crate::exclusions::Exclusions;
use crate::finalizer::{self, FinalizerThread};
use crate::git::Git;
use crate::http::Listeners;
use crate::lock::{InstanceLock, LockError};
use crate::opencode::poller::{self as opencode_poller, PollerThread};
use crate::presence::{self, PresenceSensor};
use crate::router::{self, DevicePauseCommand, Router, RouterSender, RouterThread};
use crate::secret::DeviceSecret;
use crate::signing_key;
#[cfg(unix)]
use crate::socket::{self, SocketError, SocketFile};
use crate::storage::Sealer;
use crate::symbol_index::SymbolIndexes;
use crate::sync::{self, SyncThread};
use crate::tail::TailThread;
use crate::token::BusToken;
use crate::watcher::{self, WatcherThread, Watches};
use crate::writer::{self, WriterThread};
use crate::{http, log, storage};

/// A running daemon. Dropping it performs the same graceful shutdown.
pub struct DaemonHandle {
    local_addr: SocketAddr,
    release_stop: tokio::sync::watch::Receiver<Option<String>>,
    data_dir: PathBuf,
    shutdown: Option<oneshot::Sender<()>>,
    server: Option<JoinHandle<()>>,
    /// The Claude transcript tailer (absent without a Claude config dir).
    tailer: Option<TailerThread>,
    /// One passive tailer per accepted Codex source.
    codex: Vec<TailThread>,
    /// The OpenCode DB poller (absent without a database path).
    opencode: Option<PollerThread>,
    watcher: Option<WatcherThread>,
    /// The Presence Sensor (device-wide; unaffected by pause).
    presence: Option<PresenceSensor>,
    /// The commit observer (stat-only watch of each worktree's reflog).
    commits: Option<CommitObserver>,
    /// The Work Bucket finalizer.
    finalizer: Option<FinalizerThread>,
    /// The Visual Proof Mode scheduler.
    capture: Option<crate::capture::scheduler::CaptureThread>,
    sync: Option<SyncThread>,
    /// The Router's queue, for the Device Pause API. Dropped first when the
    /// daemon stops, so it never holds the Router open.
    control: Option<RouterSender>,
    router: Option<RouterThread>,
    writer: Option<WriterThread>,
    #[cfg(unix)]
    socket_path: PathBuf,
    /// Removes the socket file on drop. Declared before `_lock` so the file
    /// is gone before another daemon can take the lock and bind.
    #[cfg(unix)]
    _socket: SocketFile,
    /// Dropped last (after `stop` joined every thread), so a new daemon can
    /// only start once this one has flushed.
    _lock: InstanceLock,
}

/// Starts the daemon described by `config`.
pub fn start(config: DaemonConfig) -> Result<DaemonHandle, StartError> {
    create_data_dir(&config.data_dir).map_err(StartError::DataDir)?;
    let lock = InstanceLock::acquire(&config.data_dir).map_err(|error| match error {
        LockError::AlreadyRunning => StartError::AlreadyRunning,
        LockError::Io(error) => StartError::Lock(error),
    })?;
    let release_pending =
        crate::install::release_upgrade::pending(&config.data_dir).map_err(StartError::Upgrade)?;
    let (release_stop, release_stop_requested) = tokio::sync::watch::channel(None);
    let token = BusToken::load_or_create(&config.data_dir).map_err(StartError::Token)?;
    let device_secret =
        DeviceSecret::load_or_create(&config.data_dir).map_err(StartError::DeviceSecret)?;
    let fresh_sidecars = [crate::local_state::WAL, crate::local_state::SHM]
        .iter()
        .all(|name| {
            config
                .data_dir
                .join(name)
                .symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        });
    let conn = storage::open(&config.data_dir).map_err(StartError::Database)?;
    let signing_key =
        signing_key::load_or_create(&config.data_dir).map_err(StartError::SigningKey)?;
    let sealer = Sealer::open(&conn, signing_key).map_err(StartError::Database)?;
    if fresh_sidecars {
        crate::local_state::record_sidecars(&config.data_dir);
    }
    // A killed child or an uncommitted record leaves a Vault file (or temp
    // file) with no Frame Record: removed before anything else runs.
    if let Err(error) = storage::remove_vault_orphans(&conn, &config.data_dir) {
        log::error("cannot clean the Vault", &error);
    }
    let registry = storage::load_registry(&conn).map_err(StartError::Database)?;
    let tailer_state =
        storage::load_tailer_state(&conn, HarnessId::ClaudeCode).map_err(StartError::Database)?;
    let codex_sources = codex::discover(&config);
    let bound_primary = storage::codex_primary_source(&conn).map_err(StartError::Database)?;
    let new_binding = if bound_primary.is_none() {
        let previous = storage::load_tailer_source(&conn, codex::LEGACY_SOURCE)
            .map_err(StartError::Database)?;
        // Older builds have absolute rollout paths but no root key. Bind
        // their latest known root, even if CODEX_HOME has since changed.
        let legacy_root = previous
            .offsets
            .iter()
            .max_by_key(|row| row.updated_ms)
            .and_then(|row| Path::new(&row.path).ancestors().nth(4))
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name == codex::SESSIONS_DIR)
            });
        let candidate = codex_sources.iter().find_map(|source| match source {
            codex::Discovered::Root(root) if root.primary => Some(root.source_key(&device_secret)),
            _ => None,
        });
        match (legacy_root, candidate) {
            (Some(root), _) => Some(codex::Root::key_for(root, &device_secret)),
            (None, Some(key))
                if storage::load_tailer_source(&conn, &key)
                    .map_err(StartError::Database)?
                    .started_ms
                    .is_none() =>
            {
                Some(key)
            }
            _ => None,
        }
    } else {
        None
    };
    let legacy_key = bound_primary.as_ref().or(new_binding.as_ref());
    let codex_sources = codex_sources
        .into_iter()
        .map(|source| {
            let state = match &source {
                codex::Discovered::Root(root) => {
                    let key = root.source_key(&device_secret);
                    let key = if Some(&key) == legacy_key {
                        codex::LEGACY_SOURCE.to_owned()
                    } else {
                        key
                    };
                    Some(storage::load_tailer_source(&conn, &key).map(|state| (key, state))?)
                }
                _ => None,
            };
            Ok((source, state))
        })
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StartError::Database)?;
    let poll_cursors = storage::load_poll_cursors(&conn).map_err(StartError::Database)?;

    // Loopback IPv4 only: never `0.0.0.0` or `::`. No fallback port.
    let listener =
        TcpListener::bind((Ipv4Addr::LOCALHOST, config.http_port)).map_err(|source| {
            if source.kind() == io::ErrorKind::AddrInUse {
                StartError::PortInUse {
                    port: config.http_port,
                }
            } else {
                StartError::Bind {
                    port: config.http_port,
                    source,
                }
            }
        })?;
    listener
        .set_nonblocking(true)
        .map_err(StartError::Runtime)?;
    let local_addr = listener.local_addr().map_err(StartError::Runtime)?;

    #[cfg(unix)]
    let (unix_listener, socket_file) = socket::bind(&config.socket_path, &lock)
        .map_err(|error| socket_start_error(error, &config.socket_path))?;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .map_err(StartError::Runtime)?;

    let (writer_sender, writer_thread) =
        writer::spawn(conn, config.writer, sealer).map_err(StartError::Runtime)?;

    if let Some(key) = new_binding
        && !writer_sender
            .send_committed(storage::WriteOp::CodexPrimarySource(key))
            .unwrap_or(false)
    {
        writer_thread.request_stop();
        stop_startup_writer(writer_sender, writer_thread, None);
        return Err(StartError::Runtime(io::Error::other(
            "cannot persist Codex source binding",
        )));
    }

    let exclusions = Exclusions::load(
        config.home_dir.as_deref(),
        &config.data_dir,
        &config.data_dir.join(GLOBAL_IGNORE_FILE),
    );
    let git = Git::with_program(&config.git_program, exclusions.home());
    let observer_git = Arc::new(Git::with_program(&config.git_program, exclusions.home()));
    let symbols = SymbolIndexes::default();
    let (watches, notifications) = Watches::new(exclusions.clone());
    watches.set_symbol_index(symbols.clone());
    let in_flight = crate::capture::scheduler::InFlight::new();
    let mut router = Router::new(
        git,
        exclusions,
        device_secret,
        writer_sender.clone(),
        registry,
    );
    router.set_attribution_timing(&config.watcher);
    let device_pause = router.device_pause_handle();
    let capture_sessions = router.capture_sessions();
    // Re-attach every stored (non-merged) Project before anything can edit
    // unobserved; later registrations attach on the Router thread before
    // they are answered.
    for project in router.projects() {
        watches.attach(project);
    }
    // Commit Observations: Git Projects (and every folder resolved in one,
    // which is how linked worktrees are found) go to the observer.
    let commit_observer = if config.commits.enabled {
        match commits::spawn(
            &traction_core::TRACTION_RULES_1,
            observer_git,
            writer_sender.clone(),
            config.commits,
            device_pause.clone(),
        ) {
            Ok(observer) => Some(observer),
            Err(error) => {
                log::error("failed to start the commit observer", &error);
                None
            }
        }
    } else {
        None
    };
    if let Some(observer) = &commit_observer {
        let watch = observer.watch_handle();
        for project in router.projects() {
            if project.kind == storage::ProjectKind::Git {
                watch.watch(&project.project_id, &project.root);
            }
        }
        let hook_watch = watch.clone();
        router.add_project_hook(Box::new(move |project| {
            if project.merged_into.is_none() && project.kind == storage::ProjectKind::Git {
                hook_watch.watch(&project.project_id, &project.root);
            }
        }));
        router.set_folder_hook(Box::new(move |project_id, folder| {
            watch.watch(project_id, folder);
        }));
    }
    let hook_watches = watches.clone();
    router.add_project_hook(Box::new(move |project| match &project.merged_into {
        Some(into) => hook_watches.merge(&project.project_id, into),
        None => hook_watches.attach(project),
    }));
    let (router_sender, router_thread) = match router::spawn(router, config.writer.queue_capacity) {
        Ok(spawned) => spawned,
        Err(error) => {
            // The Router (and its writer sender) was dropped.
            writer_thread.request_stop();
            stop_startup_writer(writer_sender, writer_thread, commit_observer);
            return Err(StartError::Runtime(error));
        }
    };
    let watcher_thread = match watcher::spawn(
        watches,
        notifications,
        router_sender.clone(),
        config.watcher,
    ) {
        Ok(thread) => thread,
        Err(error) => {
            writer_thread.request_stop();
            drop(router_sender);
            let _ = router_thread.join();
            stop_startup_writer(writer_sender, writer_thread, commit_observer);
            return Err(StartError::Runtime(error));
        }
    };
    let tailer_thread = match &config.claude_config_dir {
        None => None,
        Some(dir) => match tailer::start(dir, tailer_state, router_sender.clone(), symbols.clone())
        {
            Ok(thread) => Some(thread),
            Err(error) => {
                writer_thread.request_stop();
                drop(router_sender);
                let _ = watcher_thread.stop();
                let _ = router_thread.join();
                stop_startup_writer(writer_sender, writer_thread, commit_observer);
                return Err(StartError::Runtime(error));
            }
        },
    };

    let mut codex_threads = Vec::new();
    let mut codex_health = Vec::new();
    for (source, state) in codex_sources {
        use crate::doctor::CodexSourceCheck;
        let check = match (source, state) {
            (codex::Discovered::Root(root), Some((key, state))) => {
                match root.start(key, state, router_sender.clone(), symbols.clone()) {
                    Ok(thread) => {
                        let check = CodexSourceCheck::Live {
                            watch: thread.health.clone(),
                            last_processed: thread.last_processed.clone(),
                        };
                        codex_threads.push(thread);
                        check
                    }
                    Err(_) => CodexSourceCheck::Unavailable,
                }
            }
            (codex::Discovered::Duplicate, _) => CodexSourceCheck::Duplicate,
            _ => CodexSourceCheck::Unsafe,
        };
        codex_health.push(check);
    }

    // The poller is a fallback source: one that cannot start never stops the
    // daemon or the other sources.
    let opencode_thread = match &config.opencode_db {
        None => None,
        Some(db) => {
            match opencode_poller::start(db, poll_cursors, router_sender.clone(), symbols.clone()) {
                Ok(thread) => Some(thread),
                Err(error) => {
                    log::error("cannot start the OpenCode database poller", &error);
                    None
                }
            }
        }
    };

    let hints = tailer_thread.as_ref().map(tailer::hints);
    let (diagnostics, diagnostic_status) = tokio::sync::watch::channel(None);
    let control = router_sender.clone();
    let review = Arc::new(crate::review::Review::new(
        config.data_dir.clone(),
        writer_sender.clone(),
        config.review,
    ));
    let bus = Arc::new(
        Bus::new(token, router_sender, local_addr.port())
            .with_release_control(&config.data_dir, release_stop, release_pending.clone())
            .with_diagnostics(diagnostic_status)
            .with_transcript_hints(hints)
            .with_symbols(symbols)
            .with_review(review),
    );
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = thread::Builder::new()
        .name("traction-bus".to_owned())
        .spawn(move || {
            runtime.block_on(async move {
                match register(
                    listener,
                    #[cfg(unix)]
                    unix_listener,
                ) {
                    Ok(listeners) => http::serve(listeners, bus, shutdown_rx).await,
                    Err(error) => log::error("failed to register the bus listener", &error),
                }
            });
            // Dropping the runtime cancels leftover connection tasks, which
            // drops the last writer senders and lets the writer drain.
            drop(runtime);
        });
    let server = match server {
        Ok(server) => server,
        Err(error) => {
            // The closure (and its Router sender) was dropped; flush the
            // watcher, then let the Router, then the writer, exit.
            writer_thread.request_stop();
            drop(control);
            if let Some(tailer) = tailer_thread {
                let _ = tailer.stop();
            }
            for codex in codex_threads {
                let _ = codex.stop();
            }
            if let Some(opencode) = opencode_thread {
                let _ = opencode.stop();
            }
            let _ = watcher_thread.stop();
            let _ = router_thread.join();
            stop_startup_writer(writer_sender, writer_thread, commit_observer);
            return Err(StartError::Runtime(error));
        }
    };

    // Presence is best effort: a sensor that cannot start never stops the
    // daemon (the backend degrades its own tier instead).
    let presence = if config.presence.enabled {
        match presence::spawn(
            &traction_core::TRACTION_RULES_1,
            presence::detect(),
            writer_sender.clone(),
            config.presence.subslot,
            device_pause.clone(),
        ) {
            Ok(sensor) => Some(sensor),
            Err(error) => {
                log::error("failed to start the presence sensor", &error);
                None
            }
        }
    } else {
        None
    };

    let finalizer = if config.finalizer.enabled {
        match finalizer::spawn(
            &config.data_dir,
            writer_sender.clone(),
            config.finalizer,
            in_flight.clone(),
        ) {
            Ok(thread) => Some(thread),
            Err(error) => {
                log::error("failed to start the finalizer", &error);
                None
            }
        }
    } else {
        None
    };

    let capture = if config.capture.enabled {
        match crate::capture::scheduler::spawn(
            &config.data_dir,
            writer_sender.clone(),
            in_flight,
            config.capture.clone(),
            device_pause.clone(),
            capture_sessions,
        ) {
            Ok(thread) => Some(thread),
            Err(error) => {
                log::error("failed to start the capture scheduler", &error);
                None
            }
        }
    } else {
        None
    };

    let sync_thread = if config.sync.enabled {
        match sync::spawn(
            &config.data_dir,
            writer_sender,
            config.sync.clone(),
            device_pause,
            release_pending,
        ) {
            Ok(thread) => Some(thread),
            Err(error) => {
                log::error("failed to start the sync client", &error);
                None
            }
        }
    } else {
        None
    };

    diagnostics.send_replace(Some(crate::doctor::RuntimeChecks {
        claude_tail: tailer_thread.as_ref().map(|thread| thread.health.clone()),
        codex_sources: codex_health,
        opencode_poll: opencode_thread.as_ref().map(|thread| thread.health.clone()),
        presence: presence.as_ref().map(|sensor| sensor.tier.clone()),
        sync: sync_thread.as_ref().map(|thread| thread.health.clone()),
        capture: capture.is_some(),
    }));

    Ok(DaemonHandle {
        local_addr,
        release_stop: release_stop_requested,
        data_dir: config.data_dir,
        shutdown: Some(shutdown_tx),
        server: Some(server),
        tailer: tailer_thread,
        codex: codex_threads,
        opencode: opencode_thread,
        watcher: Some(watcher_thread),
        presence,
        commits: commit_observer,
        finalizer,
        capture,
        sync: sync_thread,
        control: Some(control),
        router: Some(router_thread),
        writer: Some(writer_thread),
        #[cfg(unix)]
        socket_path: config.socket_path,
        #[cfg(unix)]
        _socket: socket_file,
        _lock: lock,
    })
}

/// Every other producer has stopped (or failed to start). Release the
/// remaining senders before joining the writer on a startup error.
fn stop_startup_writer(
    sender: writer::WriterSender,
    writer: WriterThread,
    observer: Option<CommitObserver>,
) {
    drop(sender);
    if let Some(observer) = observer {
        let _ = observer.stop();
    }
    let _ = writer.join();
}

/// The [`StartError`] for a failed bind of the bus socket at `path`.
#[cfg(unix)]
fn socket_start_error(error: SocketError, path: &Path) -> StartError {
    let path = path.to_path_buf();
    match error {
        SocketError::InUse => StartError::SocketInUse { path },
        SocketError::NotASocket => StartError::Socket {
            path,
            source: io::Error::new(
                io::ErrorKind::AlreadyExists,
                "the path exists and is not a socket",
            ),
        },
        SocketError::Io(source) => StartError::Socket { path, source },
    }
}

/// Hands the bound std listeners to the tokio runtime (inside it).
fn register(
    tcp: TcpListener,
    #[cfg(unix)] unix: std::os::unix::net::UnixListener,
) -> io::Result<Listeners> {
    Ok(Listeners {
        tcp: tokio::net::TcpListener::from_std(tcp)?,
        #[cfg(unix)]
        unix: tokio::net::UnixListener::from_std(unix)?,
    })
}

impl DaemonHandle {
    /// The bound loopback HTTP address (useful when the port was `0`).
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// The bound Local Ingestion Bus Unix socket (macOS/Linux only).
    #[cfg(unix)]
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// How many Git worktrees the commit observer has a baseline for; a
    /// commit made in a worktree before then is never observed. Zero when
    /// the observer is disabled.
    pub fn commit_baselined_worktrees(&self) -> usize {
        self.commits
            .as_ref()
            .map_or(0, CommitObserver::baselined_worktrees)
    }

    /// Subscribe before registering a test worktree. Each notification comes
    /// after processing the HEAD change and queueing any Commit Observation.
    #[doc(hidden)]
    pub fn commit_head_updates(&self) -> Option<std::sync::mpsc::Receiver<String>> {
        self.commits.as_ref().map(CommitObserver::head_updates)
    }

    /// Starts a Device Pause at `from_ms` (now), lasting `length_ms`
    /// (`None` = until Resume). Repeating it while paused replaces the
    /// planned end. Blocks until the Router has applied and committed it;
    /// `None` when the Router is busy or gone. The bus routes (ticket 03)
    /// send the same command through the Router's queue.
    ///
    /// Blocks (`blocking_recv`): never call it from inside a Tokio runtime.
    /// The bus path (ticket 03) uses `RouterSender::try_device_pause`
    /// asynchronously instead.
    pub fn device_pause(&self, from_ms: i64, length_ms: Option<i64>) -> Option<DevicePauseStatus> {
        self.device_pause_command(DevicePauseCommand::Pause { from_ms, length_ms })
    }

    /// Ends the Device Pause at `at_ms` (now); a no-op when not paused.
    ///
    /// Blocks (`blocking_recv`): never call it from inside a Tokio runtime.
    /// The bus path (ticket 03) uses `RouterSender::try_device_pause`
    /// asynchronously instead.
    pub fn device_resume(&self, at_ms: i64) -> Option<DevicePauseStatus> {
        self.device_pause_command(DevicePauseCommand::Resume { at_ms })
    }

    /// Whether the device is paused at `now_ms`, and until when.
    ///
    /// Blocks (`blocking_recv`): never call it from inside a Tokio runtime.
    /// The bus path (ticket 03) uses `RouterSender::try_device_pause`
    /// asynchronously instead.
    pub fn device_pause_status(&self, now_ms: i64) -> Option<DevicePauseStatus> {
        self.device_pause_command(DevicePauseCommand::Status { now_ms })
    }

    fn device_pause_command(&self, command: DevicePauseCommand) -> Option<DevicePauseStatus> {
        let answer = self.control.as_ref()?.try_device_pause(command).ok()?;
        answer.blocking_recv().ok()?.ok()
    }

    #[doc(hidden)]
    pub async fn release_stop_requested(&mut self) -> String {
        if let Ok(permit) = self.release_stop.wait_for(Option::is_some).await {
            return permit.as_ref().expect("checked permit").clone();
        }
        std::future::pending().await
    }

    #[doc(hidden)]
    pub fn shutdown_for_release(mut self, permit: &str) -> Result<(), String> {
        self.stop().map_err(|error| error.to_string())?;
        crate::fsutil::write_owner_only(
            &self.data_dir,
            &crate::install::release_upgrade::stop_receipt(std::process::id()),
            permit.as_bytes(),
        )
        .map_err(|error| format!("cannot confirm the daemon flushed: {error}"))
    }

    /// Stops accepting requests, commits every accepted Traction Event and
    /// waits for all daemon threads to finish.
    pub fn shutdown(mut self) -> Result<(), ShutdownError> {
        self.stop()
    }

    fn stop(&mut self) -> Result<(), ShutdownError> {
        self.control.take();
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        // Wake a writer retrying a full failed batch before joining any of
        // the producers that may be blocked behind it.
        if let Some(writer) = &self.writer {
            writer.request_stop();
        }
        let server = self.server.take().map(JoinHandle::join);
        // Every batch the tailer handed over is already queued to the Router.
        let tailer = self.tailer.take().map(TailerThread::stop);
        let mut codex_panicked = false;
        for thread in self.codex.drain(..) {
            codex_panicked |= thread.stop().is_err();
        }
        let opencode = self.opencode.take().map(PollerThread::stop);
        // Held mutations are decided and handed to the Router while it (and
        // the writer) still run.
        let watcher = self.watcher.take().map(WatcherThread::stop);
        // Drops the sensor's writer sender before the writer drains.
        if let Some(Err(_)) = self.presence.take().map(PresenceSensor::stop) {
            log::warn("the presence sensor thread panicked");
        }
        if let Some(Err(_)) = self.sync.take().map(SyncThread::stop) {
            log::warn("the sync client thread panicked");
        }
        // Before the finalizer: a running child finishes (or is killed)
        // and its Frame reaches the writer first.
        if let Some(Err(_)) = self
            .capture
            .take()
            .map(crate::capture::scheduler::CaptureThread::stop)
        {
            log::warn("the capture scheduler thread panicked");
        }
        if let Some(Err(_)) = self.finalizer.take().map(FinalizerThread::stop) {
            log::warn("the finalizer thread panicked");
        }
        if let Some(Err(_)) = self.commits.take().map(CommitObserver::stop) {
            log::warn("the commit observer thread panicked");
        }
        let router = self.router.take().map(RouterThread::join);
        let writer = self.writer.take().map(WriterThread::join);
        if matches!(server, Some(Err(_))) {
            return Err(ShutdownError::ServerPanicked);
        }
        if matches!(tailer, Some(Err(_))) || codex_panicked || matches!(opencode, Some(Err(_))) {
            return Err(ShutdownError::TailerPanicked);
        }
        if matches!(watcher, Some(Err(_))) {
            return Err(ShutdownError::WatcherPanicked);
        }
        if matches!(router, Some(Err(_))) {
            return Err(ShutdownError::RouterPanicked);
        }
        match writer {
            Some(Err(writer::WriterError::Panicked)) => return Err(ShutdownError::WriterPanicked),
            Some(Err(writer::WriterError::Flush(error))) => {
                return Err(ShutdownError::WriterFlush(error));
            }
            _ => {}
        }
        Ok(())
    }
}

impl Drop for DaemonHandle {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn create_data_dir(path: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

#[derive(Debug)]
pub enum StartError {
    DataDir(io::Error),
    /// Another daemon already holds the single-instance lock on this data
    /// folder. Distinct so the binary can exit with a one-line message.
    AlreadyRunning,
    /// The single-instance lock could not be created or checked.
    Lock(io::Error),
    Upgrade(io::Error),
    Token(io::Error),
    /// `device.secret` could not be read or created, or is malformed (it is
    /// never replaced, since that would change every `dir:` Project ID).
    DeviceSecret(io::Error),
    /// `signing.key` could not be read or created, or is malformed (it is
    /// never replaced: a new key would silently fork the chain's trust).
    SigningKey(io::Error),
    Database(rusqlite::Error),
    /// The configured port is taken. The daemon never falls back to another.
    PortInUse {
        port: u16,
    },
    Bind {
        port: u16,
        source: io::Error,
    },
    /// A live daemon already serves the configured socket path.
    #[cfg(unix)]
    SocketInUse {
        path: PathBuf,
    },
    /// The bus socket could not be created (or the path is not a socket).
    #[cfg(unix)]
    Socket {
        path: PathBuf,
        source: io::Error,
    },
    Runtime(io::Error),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DataDir(e) => write!(f, "cannot create the data folder: {e}"),
            Self::AlreadyRunning => {
                f.write_str("another Traction daemon is already running for this data folder")
            }
            Self::Upgrade(e) => write!(f, "{e}"),
            Self::Lock(e) => write!(f, "cannot take the single-instance lock: {e}"),
            Self::Token(e) => write!(f, "cannot read or create daemon.token: {e}"),
            Self::DeviceSecret(e) => write!(f, "cannot read or create device.secret: {e}"),
            Self::SigningKey(e) => write!(f, "cannot read or create signing.key: {e}"),
            Self::Database(e) => write!(f, "cannot open the database: {e}"),
            Self::PortInUse { port } => write!(
                f,
                "port {port} on 127.0.0.1 is already in use by another program; \
                 free it or configure another port (no automatic fallback)"
            ),
            Self::Bind { port, source } => {
                write!(f, "cannot listen on 127.0.0.1:{port}: {source}")
            }
            #[cfg(unix)]
            Self::SocketInUse { path } => write!(
                f,
                "another Traction daemon is already serving the socket {}",
                path.display()
            ),
            #[cfg(unix)]
            Self::Socket { path, source } => {
                write!(f, "cannot create the socket {}: {source}", path.display())
            }
            Self::Runtime(e) => write!(f, "cannot start the daemon runtime: {e}"),
        }
    }
}

impl std::error::Error for StartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::DataDir(e)
            | Self::Upgrade(e)
            | Self::Lock(e)
            | Self::Token(e)
            | Self::DeviceSecret(e)
            | Self::SigningKey(e)
            | Self::Runtime(e) => Some(e),
            Self::AlreadyRunning | Self::PortInUse { .. } => None,
            Self::Bind { source, .. } => Some(source),
            #[cfg(unix)]
            Self::SocketInUse { .. } => None,
            #[cfg(unix)]
            Self::Socket { source, .. } => Some(source),
            Self::Database(e) => Some(e),
        }
    }
}

#[derive(Debug)]
pub enum ShutdownError {
    ServerPanicked,
    TailerPanicked,
    WatcherPanicked,
    RouterPanicked,
    WriterPanicked,
    WriterFlush(rusqlite::Error),
}

impl fmt::Display for ShutdownError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ServerPanicked => f.write_str("the bus thread panicked"),
            Self::TailerPanicked => f.write_str("a Harness log tailer thread panicked"),
            Self::WatcherPanicked => f.write_str("the file watcher thread panicked"),
            Self::RouterPanicked => f.write_str("the Project Router thread panicked"),
            Self::WriterPanicked => f.write_str("the SQLite writer thread panicked"),
            Self::WriterFlush(error) => write!(
                f,
                "the SQLite writer could not flush accepted writes: {error}"
            ),
        }
    }
}

impl std::error::Error for ShutdownError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::WriterFlush(error) => Some(error),
            _ => None,
        }
    }
}
