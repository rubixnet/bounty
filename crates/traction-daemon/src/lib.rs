//! The Traction daemon library: Local Ingestion Bus, single-instance lock and
//! SQLite WAL persistence. The binary in `main.rs` is a thin wrapper.
//!
//! Public surface (the integration-test seam): [`DaemonConfig`], [`start`]
//! and [`DaemonHandle`]. Everything else is internal.

mod attribution;
mod audit;
mod bus;
mod capture;
mod claude_code;
mod clock;
mod codex;
mod commits;
mod config;
mod contained;
mod content_metrics;
mod coverage;
mod daemon;
mod device_pause;
mod doctor;
mod event_id;
mod exclusions;
mod finalizer;
mod fsutil;
mod git;
mod http;
mod ingest;
mod install;
mod local_state;
mod lock;
mod log;
mod login;
mod opencode;
#[cfg(windows)]
mod owner_only;
mod paths;
mod pause;
mod pause_client;
mod presence;
mod provenance;
mod review;
mod router;
mod secret;
mod signing_key;
#[cfg(unix)]
mod socket;
mod storage;
mod submit;
mod symbol_index;
mod sync;
mod t3;
mod tail;
mod token;
mod watcher;
mod writer;

#[doc(hidden)]
pub use audit::{
    Container, ExportError, ExportSummary, Outcome, export_bundle, export_bundle_bytes,
    queue_redaction, redact_frames, run_export, run_verify,
};
pub use bus::{EVENT_PATH, MAX_BODY_BYTES, PAUSE_PATH, PROJECT_PATH, RESUME_PATH};
#[doc(hidden)]
pub use capture::child::{
    ChildArgs, ChildReport, dhash_hex, run as run_capture_frame, store as store_frame,
};
#[doc(hidden)]
pub use capture::engine::{Attempt, Engine, Readings};
#[doc(hidden)]
pub use capture::grab::Bgra;
#[doc(hidden)]
pub use capture::grab::Focus;
#[doc(hidden)]
pub use capture::grab::focus as current_focus;
#[doc(hidden)]
pub use capture::grab::snapshot as current_focus_snapshot;
#[doc(hidden)]
pub use capture::grab::{main_display, permission_granted as screen_capture_granted};
#[doc(hidden)]
pub use capture::nonce::{CAPTURE_NONCE_FILE, StoredNonce, store as store_capture_nonce};
#[doc(hidden)]
pub use capture::permission::{
    Status as VisualProofStatus, Unsupported, compose as compose_status,
};
#[doc(hidden)]
pub use capture::policy::{
    Activity, Decision, DenyReason, FocusSnapshot, PRIVATE_WINDOW_PATTERNS, TitleRead, decide,
    title_has_env_file, title_is_private_window,
};
#[doc(hidden)]
pub use capture::retention::{
    PENDING_DIR, PINS_FILE, PendingSubmission, pin as pin_project, pinned as pinned_projects,
    run_vault, unpin as unpin_project,
};
#[doc(hidden)]
pub use capture::runner::run_child as run_capture_child;
#[doc(hidden)]
pub use capture::schedule::{Schedule, Slot};
pub use capture::scheduler::CaptureSettings;
#[doc(hidden)]
pub use capture::settings::run as run_visual_proof;
pub use capture::settings::{
    VISUAL_PROOF_FILE, disable as disable_visual_proof, enable as enable_visual_proof,
};
#[doc(hidden)]
pub use capture::triggers::{EventTriggers, RateFloor, read_activity};
pub use capture::vault::{VAULT_DIR, VAULT_KEY_FILE};
#[doc(hidden)]
pub use capture::vault::{VaultKey, frame_path, read_frame, write_frame};
pub use capture::{
    CAPTURE_ACTIVE_WINDOW, CAPTURE_CHILD_TIMEOUT, CAPTURE_MIN_GAP, CAPTURE_NONCE_MAX_AGE,
    DEFAULT_VAULT_MAX_BYTES, DEFAULT_WEBP_QUALITY, DHASH_SKIP_DISTANCE, RETENTION_INTERVAL,
    TRIGGER_FRESHNESS, VAULT_RETENTION,
};
pub use claude_code::config_dir::{CLAUDE_CONFIG_DIR_ENV, claude_config_dir};
pub use claude_code::hook::{HOOK_PATH as CLAUDE_CODE_HOOK_PATH, MAX_HOOK_BODY_BYTES};
pub use claude_code::pause::{Command as PauseCommand, PauseAction, RESUME_TRACK, STOP_TRACK};
pub use commits::CommitSettings;
pub use config::{
    ConfigError, DEFAULT_COMMIT_INTERVAL, DEFAULT_GIT_PROGRAM, DEFAULT_HTTP_PORT,
    DEFAULT_MAX_BATCH, DEFAULT_WATCHER_PENDING_CAP, DEFAULT_WRITER_QUEUE_CAPACITY, DaemonConfig,
    GLOBAL_IGNORE_FILE, HOOK_COVERAGE_SKEW, LOG_TAIL_HOLD, LOG_TAIL_TRAILING_WINDOW,
    STALE_TURN_TIMEOUT, WINDOW_CLOSE_GRACE, WatcherSettings, WriterSettings,
};
#[cfg(unix)]
pub use config::{DATA_DIR_SOCKET_FILE, RUNTIME_SOCKET_FILE, default_socket_path};
pub use daemon::{DaemonHandle, ShutdownError, StartError, start};
pub use device_pause::DevicePauseStatus;
#[doc(hidden)]
pub use doctor::run as run_doctor;
pub use exclusions::{DEPENDENCY_FOLDERS, PROJECT_MARKER_EXTENSION, PROJECT_MARKERS};
pub use finalizer::FinalizerSettings;
#[doc(hidden)]
pub use finalizer::finalize_settled;
pub use ingest::run as run_ingest;
pub use install::autostart::{AutostartInstall, AutostartReport};
pub use install::claude_code::{ClaudeCodeInstall, InstallError, InstallReport};
pub use install::opencode::{OpenCodeInstall, OpenCodeInstallReport};
#[cfg(target_os = "macos")]
pub use install::unix_release::homebrew::{
    install as install_homebrew, uninstall as uninstall_homebrew, upgrade as upgrade_homebrew,
};
#[cfg(target_os = "linux")]
pub use install::unix_release::run as install_linux_release;
#[cfg(target_os = "macos")]
#[doc(hidden)]
pub use install::unix_release::run as install_macos_release;
#[cfg(windows)]
pub use install::windows_release::run as install_windows_release;
pub use install::{BACKUP_SUFFIX, MIN_ON_FAILURE_VERSION, VERSION_TIMEOUT, Version};
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[doc(hidden)]
pub use install::{run_purge, run_uninstall};
pub use lock::LOCK_FILE;
pub use login::{LoginOptions, login, run_login};
pub use opencode::plugin::{MAX_PLUGIN_BODY_BYTES, PLUGIN_PATH as OPENCODE_PLUGIN_PATH};
#[doc(hidden)]
pub use pause_client::{PauseCommand as PauseCliCommand, UNREACHABLE_EXIT, run_pause};
pub use presence::{DEFAULT_SUBSLOT, PresenceSettings};
pub use review::{
    COOKIE_NAME as REVIEW_COOKIE_NAME, REVIEW_CODE_PATH, REVIEW_CODE_TTL, REVIEW_SESSION_TTL,
    ReviewSettings, SUBMIT_PATH,
};
pub use router::RESOLUTION_TTL;
pub use secret::DEVICE_SECRET_FILE;
pub use signing_key::{SIGNING_KEY_FILE, SIGNING_PUB_FILE};
pub use storage::{DB_FILE, PROJECT_EVENT_VIEW};
#[doc(hidden)]
pub use storage::{FrameRecordWrite, record_frame};
#[doc(hidden)]
pub use storage::{VerifyDatabaseError, verify_database, verify_database_with};
pub use submit::{run_submit, submit_project};
pub use sync::{
    BACKOFF_BASE, BACKOFF_MAX, MAX_LINKS_PER_REQUEST, MAX_RETRY_AFTER, OFFLINE_BUFFERED_AFTER,
    REQUEST_TIMEOUT, SERVER_KEY_ID_FILE, SERVER_TOKEN_FILE, SERVER_URL_FILE, SYNC_INTERVAL,
    SyncSettings, backoff_delay, sync_mode_for, wait_after_failure,
};
pub use token::TOKEN_FILE;
