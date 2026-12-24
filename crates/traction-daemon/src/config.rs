//! Daemon configuration. The binary uses [`DaemonConfig::default_for_user`];
//! tests build one with [`DaemonConfig::new`] on a temp data folder and port `0`.

#[cfg(unix)]
use std::ffi::OsStr;
use std::fmt;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

/// The production Local Ingestion Bus port (`docs/protocol.md` section 1).
pub const DEFAULT_HTTP_PORT: u16 = 41937;
/// How often the writer commits a batch when it is not full.
pub const DEFAULT_COMMIT_INTERVAL: Duration = Duration::from_secs(5);
/// The writer commits early once a batch holds this many events.
pub const DEFAULT_MAX_BATCH: usize = 256;
/// Events the bus may queue for the writer before it answers "busy".
pub const DEFAULT_WRITER_QUEUE_CAPACITY: usize = 1024;
/// The `git` program the Project Router runs (looked up on `PATH`).
pub const DEFAULT_GIT_PROGRAM: &str = "git";
/// The global ignore file inside the data folder: one folder per line
/// (absolute or `~/`), `#` comments. Events in a listed folder are dropped.
pub const GLOBAL_IGNORE_FILE: &str = "ignored-folders";
/// How long the file watcher holds each observed mutation before deciding
/// it (`docs/protocol.md` section 2): a delivery-lag buffer, so late
/// log-tailed events can still claim the edit. Not an attribution window.
pub const LOG_TAIL_HOLD: Duration = Duration::from_secs(5);
/// The single short fallback attribution window (`docs/protocol.md`
/// section 2): a log-tailed session that has never reported a turn boundary
/// claims a `FILE_MUTATION` stamped within this long after one of its events.
pub const LOG_TAIL_TRAILING_WINDOW: Duration = Duration::from_secs(30);
/// File-system notification latency grace (`docs/protocol.md` section 2):
/// a hook window, or a log-tailed turn window, still claims a
/// `FILE_MUTATION` first observed up to this long after the event that
/// closed it (`TOOL_POST` / `TOOL_FAIL` / turn end), because the watcher
/// stamps a mutation when its notification arrives, which can be after the
/// Harness already reported the tool call done.
pub const WINDOW_CLOSE_GRACE: Duration = Duration::from_secs(1);
/// Stale-turn timeout (`docs/protocol.md` section 2): an open hook window
/// or log-tailed turn window claims a `FILE_MUTATION` stamped at `t` only if
/// its session's latest event timestamp is at least `t` minus this long. A
/// crashed, `kill -9`ed or unterminated turn or tool call then stops
/// turning the user's hand edits into Agent Compute. Any event of the
/// session counts as activity; closed windows are unaffected.
pub const STALE_TURN_TIMEOUT: Duration =
    Duration::from_millis(traction_core::TRACTION_RULES_1.stale_turn_timeout_ms);
/// Clock-skew tolerance of the hook-coverage rule (`docs/protocol.md`,
/// "Hook coverage"): hook timestamps are the daemon's receive times,
/// transcript timestamps are Claude Code's own write times, so a tailed
/// record up to this long before the start of a session's hook span (the
/// run's first hook) is treated as covered. The span's end (the run's last
/// commit) is not widened: a record stamped after it was written while the
/// daemon was down and is always emitted.
pub const HOOK_COVERAGE_SKEW: Duration = Duration::from_secs(1);
/// Files the watcher may hold per Project at once; past this, the oldest
/// held mutation of that Project is decided early (bounded memory).
pub const DEFAULT_WATCHER_PENDING_CAP: usize = 1024;
/// The bus socket's file name inside `$XDG_RUNTIME_DIR`.
#[cfg(unix)]
pub const RUNTIME_SOCKET_FILE: &str = "traction.sock";
/// The bus socket's file name inside the data folder (no `$XDG_RUNTIME_DIR`).
#[cfg(unix)]
pub const DATA_DIR_SOCKET_FILE: &str = "daemon.sock";

/// Everything `start` needs. Fields are public so tests can adjust them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DaemonConfig {
    /// Holds `daemon.token` and `traction.db`. Default `~/.traction`.
    pub data_dir: PathBuf,
    /// Loopback HTTP port. `0` picks an ephemeral port (tests only).
    pub http_port: u16,
    /// SQLite writer tuning.
    pub writer: WriterSettings,
    /// The user's home folder: never a Project Root, the base of
    /// `home_relative_path`, and where OS/cache exclusions stop applying.
    /// Default: the OS home. Tests inject a temp folder.
    pub home_dir: Option<PathBuf>,
    /// The `git` binary the hardened wrapper runs. Default
    /// [`DEFAULT_GIT_PROGRAM`] from `PATH`; tests name a missing program to
    /// stand for "no `git` on `PATH`".
    pub git_program: PathBuf,
    /// File watcher tuning.
    pub watcher: WatcherSettings,
    /// Presence sensor tuning.
    pub presence: crate::presence::PresenceSettings,
    /// Commit observer tuning.
    pub commits: crate::commits::CommitSettings,
    /// Finalizer tuning.
    pub finalizer: crate::finalizer::FinalizerSettings,
    /// Server sync client tuning. It does nothing until `traction login`
    /// has written `server.url` and `server.token` (or both are injected).
    pub sync: crate::sync::SyncSettings,
    /// Visual Proof Mode scheduler tuning (it captures nothing until
    /// `traction-daemon visual-proof enable`).
    pub capture: crate::capture::scheduler::CaptureSettings,
    /// Review & Redact page sessions (`/submit`).
    pub review: crate::review::ReviewSettings,
    /// Claude Code's config folder, whose `projects/` the transcript tailer
    /// watches. Default: [`crate::claude_code::config_dir::claude_config_dir`]
    /// (the installer's rule). `None` turns the tailer off. Tests point it at a
    /// folder under their fake home.
    pub claude_config_dir: Option<PathBuf>,
    /// Codex's home folder, whose `sessions/` the rollout tailer watches.
    /// Default: [`crate::codex::codex_home`] (`$CODEX_HOME`, else
    /// `~/.codex`). `None` turns the tailer off. Tests point it at a folder
    /// under their fake home.
    pub codex_home: Option<PathBuf>,
    /// Explicit additional Codex homes. See `docs/releases.md` for persistent
    /// profile configuration and the platform path-list environment override.
    pub codex_extra_homes: Vec<PathBuf>,
    pub(crate) codex_config_unreadable: bool,
    /// OpenCode's database, which the read-only poller watches and reads
    /// while OpenCode runs. Default: [`crate::opencode::db_path`]
    /// (`$OPENCODE_DB`, else `<$XDG_DATA_HOME or ~/.local/share>/opencode/
    /// opencode.db`; `:memory:` is off). `None` turns the poller off. Tests
    /// point it at a temp database, or at `None`.
    pub opencode_db: Option<PathBuf>,
    /// The Local Ingestion Bus Unix socket (macOS/Linux only). Default from
    /// [`default_socket_path`].
    #[cfg(unix)]
    pub socket_path: PathBuf,
}

impl DaemonConfig {
    /// Production defaults on the given data folder.
    pub fn new(data_dir: PathBuf) -> Self {
        let home = std::env::home_dir().filter(|home| home.is_absolute());
        let (codex, codex_config_unreadable) = match crate::codex::read_config(&data_dir) {
            Ok(value) => (value, false),
            Err(_) => (Default::default(), true),
        };
        Self {
            #[cfg(unix)]
            socket_path: default_socket_path(
                std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
                &data_dir,
            ),
            data_dir,
            http_port: DEFAULT_HTTP_PORT,
            writer: WriterSettings::default(),
            claude_config_dir: crate::claude_code::config_dir::claude_config_dir(),
            codex_home: crate::codex::codex_home(codex.primary),
            codex_extra_homes: crate::codex::extra_homes(codex.extra),
            codex_config_unreadable,
            opencode_db: crate::opencode::db_path(),
            home_dir: home,
            git_program: PathBuf::from(DEFAULT_GIT_PROGRAM),
            watcher: WatcherSettings::default(),
            presence: crate::presence::PresenceSettings::default(),
            commits: crate::commits::CommitSettings::default(),
            finalizer: crate::finalizer::FinalizerSettings::default(),
            sync: crate::sync::SyncSettings::default(),
            capture: crate::capture::scheduler::CaptureSettings::default(),
            review: crate::review::ReviewSettings::default(),
        }
    }

    /// Production defaults with the data folder at `~/.traction`.
    pub fn default_for_user() -> Result<Self, ConfigError> {
        let home = std::env::home_dir()
            .filter(|home| home.is_absolute())
            .ok_or(ConfigError::NoHomeDir)?;
        Ok(Self::new(home.join(".traction")))
    }
}

/// SQLite writer tuning. Fields are public so tests can adjust them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct WriterSettings {
    /// A non-empty batch is committed at least this often.
    pub commit_interval: Duration,
    /// A batch this large is committed immediately.
    pub max_batch: usize,
    /// Bounded writer channel capacity.
    pub queue_capacity: usize,
}

impl Default for WriterSettings {
    fn default() -> Self {
        Self {
            commit_interval: DEFAULT_COMMIT_INTERVAL,
            max_batch: DEFAULT_MAX_BATCH,
            queue_capacity: DEFAULT_WRITER_QUEUE_CAPACITY,
        }
    }
}

/// File watcher tuning. Production always uses the defaults; the fields are
/// public only so tests can shorten the hold, the trailing window or the
/// stale-turn timeout, or shrink the cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct WatcherSettings {
    /// Test-only override of [`LOG_TAIL_HOLD`].
    pub hold: Duration,
    /// Test-only override of [`LOG_TAIL_TRAILING_WINDOW`].
    pub trailing_window: Duration,
    /// Test-only override of [`STALE_TURN_TIMEOUT`].
    pub stale_turn_timeout: Duration,
    /// Held files per Project before the oldest is decided early.
    pub pending_cap: usize,
}

impl Default for WatcherSettings {
    fn default() -> Self {
        Self {
            hold: LOG_TAIL_HOLD,
            trailing_window: LOG_TAIL_TRAILING_WINDOW,
            stale_turn_timeout: STALE_TURN_TIMEOUT,
            pending_cap: DEFAULT_WATCHER_PENDING_CAP,
        }
    }
}

/// The default bus socket: `$XDG_RUNTIME_DIR/traction.sock`, else
/// `<data dir>/daemon.sock`. Takes the variable's value instead of reading the
/// environment, so it is testable. An empty or relative value counts as
/// unset, as the XDG Base Directory spec requires.
#[cfg(unix)]
pub fn default_socket_path(xdg_runtime_dir: Option<&OsStr>, data_dir: &Path) -> PathBuf {
    match xdg_runtime_dir.map(Path::new) {
        Some(runtime_dir) if runtime_dir.is_absolute() => runtime_dir.join(RUNTIME_SOCKET_FILE),
        _ => data_dir.join(DATA_DIR_SOCKET_FILE),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigError {
    /// The user's home folder could not be determined.
    NoHomeDir,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoHomeDir => f.write_str("cannot determine the user's home folder"),
        }
    }
}

impl std::error::Error for ConfigError {}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_socket_lives_in_xdg_runtime_dir_when_it_is_set() {
        let path = default_socket_path(
            Some(OsStr::new("/run/user/1000")),
            Path::new("/home/u/.traction"),
        );
        assert_eq!(path, Path::new("/run/user/1000/traction.sock"));
    }

    #[test]
    fn the_socket_falls_back_to_the_data_folder_without_xdg_runtime_dir() {
        let path = default_socket_path(None, Path::new("/home/u/.traction"));
        assert_eq!(path, Path::new("/home/u/.traction/daemon.sock"));
    }

    #[test]
    fn an_empty_or_relative_xdg_runtime_dir_is_ignored() {
        for value in ["", "run/user/1000"] {
            let path = default_socket_path(Some(OsStr::new(value)), Path::new("/data"));
            assert_eq!(
                path,
                Path::new("/data/daemon.sock"),
                "XDG_RUNTIME_DIR={value:?}"
            );
        }
    }
}
