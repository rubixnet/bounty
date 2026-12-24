//! Read-only installation diagnostics. Reports omit configuration values and content.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::watch;
use traction_core::TelemetryTier;

use crate::audit::Outcome;
use crate::bus::DOCTOR_PATH;
use crate::capture::{grab, settings};
use crate::config::DaemonConfig;
use crate::install::doctor::{EntryState, HarnessState, InstallChecks};
use crate::pause_client::{Reply, bus_request, parse_reply};
use crate::sync::{SERVER_TOKEN_FILE, SERVER_URL_FILE};
use crate::token::{BusToken, TOKEN_FILE};

const PROBE_TIMEOUT: Duration = Duration::from_millis(600);
const USAGE: &str = "Usage: traction doctor [--json] [--data-dir <path>] [--port <n>]";
#[cfg(unix)]
const SOCKET_USAGE: &str = " [--socket-path <path>]";
#[cfg(not(unix))]
const SOCKET_USAGE: &str = "";

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WatchState {
    Disabled,
    Unavailable,
    Waiting,
    Ready,
    ReadFailed,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SyncState {
    Unavailable,
    WaitingForPairing,
    Checking,
    Paused,
    Current,
    Pending,
    Buffered,
    Expired,
    LocalError,
    CredentialsRejected,
    ServerRejected,
}

pub(crate) struct RuntimeChecks {
    pub(crate) claude_tail: Option<watch::Receiver<WatchState>>,
    pub(crate) codex_sources: Vec<CodexSourceCheck>,
    pub(crate) opencode_poll: Option<watch::Receiver<WatchState>>,
    pub(crate) presence: Option<watch::Receiver<TelemetryTier>>,
    pub(crate) sync: Option<watch::Receiver<SyncState>>,
    pub(crate) capture: bool,
}

pub(crate) enum CodexSourceCheck {
    Live {
        watch: watch::Receiver<WatchState>,
        last_processed: Arc<AtomicI64>,
    },
    Unavailable,
    Unsafe,
    Duplicate,
}

#[derive(Clone, Deserialize, Serialize)]
struct CodexSourceReport {
    source: usize,
    watch: WatchState,
    discovery: CodexDiscovery,
    last_processed_ms: Option<i64>,
    evidence: CodexEvidence,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum CodexDiscovery {
    Discovered,
    Unsafe,
    Duplicate,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum CodexEvidence {
    Pending,
    NoEvidenceYet,
    Processed,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Snapshot {
    claude_tail: WatchState,
    codex_tail: WatchState,
    #[serde(default)]
    codex_sources: Vec<CodexSourceReport>,
    opencode_poll: WatchState,
    presence: Option<TelemetryTier>,
    sync: SyncState,
    capture: bool,
}

impl RuntimeChecks {
    pub(crate) fn snapshot(&self) -> Snapshot {
        fn tail(rx: &Option<watch::Receiver<WatchState>>) -> WatchState {
            match rx {
                None => WatchState::Disabled,
                Some(rx) => live(rx).unwrap_or(WatchState::Unavailable),
            }
        }
        fn live<T: Copy>(rx: &watch::Receiver<T>) -> Option<T> {
            rx.has_changed().ok().map(|_| *rx.borrow())
        }

        let codex_sources: Vec<_> = self
            .codex_sources
            .iter()
            .enumerate()
            .map(|(i, check)| {
                let (watch, discovery, last_processed_ms) = match check {
                    CodexSourceCheck::Live {
                        watch,
                        last_processed,
                    } => {
                        let ms = last_processed.load(Ordering::Relaxed);
                        (
                            live(watch).unwrap_or(WatchState::Unavailable),
                            CodexDiscovery::Discovered,
                            (ms > 0).then_some(ms),
                        )
                    }
                    CodexSourceCheck::Unavailable => {
                        (WatchState::Unavailable, CodexDiscovery::Discovered, None)
                    }
                    CodexSourceCheck::Unsafe => {
                        (WatchState::Unavailable, CodexDiscovery::Unsafe, None)
                    }
                    CodexSourceCheck::Duplicate => {
                        (WatchState::Disabled, CodexDiscovery::Duplicate, None)
                    }
                };
                let evidence = match (watch, last_processed_ms) {
                    (_, Some(_)) => CodexEvidence::Processed,
                    (WatchState::Ready, None) => CodexEvidence::NoEvidenceYet,
                    _ => CodexEvidence::Pending,
                };
                CodexSourceReport {
                    source: i + 1,
                    watch,
                    discovery,
                    last_processed_ms,
                    evidence,
                }
            })
            .collect();
        Snapshot {
            claude_tail: tail(&self.claude_tail),
            codex_tail: codex_sources
                .first()
                .map_or(WatchState::Disabled, |source| source.watch),
            codex_sources,
            opencode_poll: tail(&self.opencode_poll),
            presence: self.presence.as_ref().and_then(live),
            sync: self
                .sync
                .as_ref()
                .and_then(live)
                .unwrap_or(SyncState::Unavailable),
            capture: self.capture,
        }
    }
}

/// Bounded reads of regular files only. Diagnostics must not wait on a pipe
/// placed at a configuration filename or print any input or OS error.
pub(crate) fn read_file(path: &Path, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let path = match fs::canonicalize(path) {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    // A configured location or symlink can point at a Harness database.
    // Doctor reads configuration files only, including on an untrusted repo.
    if path
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "sqlite" | "sqlite-wal" | "sqlite-shm" | "db" | "db-wal" | "db-shm"
            )
        })
    {
        return Err(io::Error::other("database files are not diagnostic inputs"));
    }
    if !fs::metadata(&path)?.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(&path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::other("file exceeds the diagnostic limit"));
    }
    Ok(Some(bytes))
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Ok,
    Info,
    Error,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Info => "info",
            Self::Error => "error",
        }
    }
}

#[derive(Serialize)]
struct Finding {
    check: &'static str,
    status: Status,
    code: &'static str,
    guidance: &'static str,
}

type ResultText = (Status, &'static str, &'static str);
use Status::{Error, Info, Ok as Healthy};

impl Finding {
    fn new(check: &'static str, (status, code, guidance): ResultText) -> Self {
        Self {
            check,
            status,
            code,
            guidance,
        }
    }
}

#[derive(Serialize)]
struct Report {
    schema_version: u8,
    checks: Vec<Finding>,
    codex_sources: Vec<CodexSourceReport>,
}

impl Report {
    fn render(self, json: bool, code: u8) -> Outcome {
        let stdout = if json {
            format!(
                "{}\n",
                serde_json::to_string_pretty(&self).expect("report serializes")
            )
        } else {
            let mut text = String::new();
            for check in &self.checks {
                let _ = writeln!(
                    text,
                    "{} [{}] {} — {}",
                    check.check,
                    check.status.as_str(),
                    check.code,
                    check.guidance
                );
            }
            for source in &self.codex_sources {
                let _ = writeln!(
                    text,
                    "Codex source {} {}",
                    source.source,
                    serde_json::to_string(source).expect("source report serializes")
                );
            }
            text
        };
        Outcome { stdout, code }
    }
}

struct Invocation {
    data_dir: Option<PathBuf>,
    port: Option<u16>,
    #[cfg(unix)]
    socket_path: Option<PathBuf>,
    #[cfg(windows)]
    windows_run_key: Option<String>,
}

impl Invocation {
    fn parse(args: &[OsString]) -> Option<Self> {
        let mut invocation = Self {
            data_dir: None,
            port: None,
            #[cfg(unix)]
            socket_path: None,
            #[cfg(windows)]
            windows_run_key: None,
        };
        let mut args = args.iter();
        let mut json = false;
        while let Some(arg) = args.next() {
            match arg.to_str()? {
                "--json" if !json => json = true,
                "--data-dir" if invocation.data_dir.is_none() => {
                    invocation.data_dir = Some(path_arg(args.next()?)?)
                }
                "--port" if invocation.port.is_none() => {
                    invocation.port = Some(
                        args.next()?
                            .to_str()?
                            .parse::<u16>()
                            .ok()
                            .filter(|&port| port != 0)?,
                    )
                }
                #[cfg(unix)]
                "--socket-path" if invocation.socket_path.is_none() => {
                    invocation.socket_path = Some(path_arg(args.next()?)?)
                }
                #[cfg(windows)]
                "--windows-run-key" if invocation.windows_run_key.is_none() => {
                    invocation.windows_run_key = Some(
                        path_arg(args.next()?)?
                            .into_os_string()
                            .into_string()
                            .ok()?,
                    );
                }
                _ => return None,
            }
        }
        Some(invocation)
    }
}

fn path_arg(value: &OsStr) -> Option<PathBuf> {
    (!value.is_empty() && !value.to_string_lossy().starts_with("--")).then(|| PathBuf::from(value))
}

pub fn run(args: impl Iterator<Item = OsString>) -> Outcome {
    let args: Vec<_> = args.collect();
    if args == [OsStr::new("--help")] {
        return Outcome {
            stdout: format!("{USAGE}{SOCKET_USAGE}\n"),
            code: 0,
        };
    }
    let json = args.iter().any(|arg| arg == "--json");
    let mut report = Report {
        schema_version: 1,
        checks: Vec::new(),
        codex_sources: Vec::new(),
    };
    let Some(invocation) = Invocation::parse(&args) else {
        let usage = "Run 'traction doctor --help' for usage.";
        report
            .checks
            .push(Finding::new("invocation", (Error, "bad_invocation", usage)));
        return report.render(json, 2);
    };
    let mut config = match invocation.data_dir {
        Some(dir) => DaemonConfig::new(dir),
        None => match DaemonConfig::default_for_user() {
            Ok(config) => config,
            Err(_) => {
                report.checks.push(Finding::new(
                    "profile",
                    (
                        Error,
                        "profile_unavailable",
                        "Set a user home or pass --data-dir.",
                    ),
                ));
                return report.render(json, 1);
            }
        },
    };
    if let Some(port) = invocation.port {
        config.http_port = port;
    }
    #[cfg(unix)]
    if let Some(socket) = invocation.socket_path {
        config.socket_path = socket;
    }

    let bus = probe(&config);
    report.checks.push(Finding::new("daemon_bus", bus.http));
    #[cfg(unix)]
    report.checks.push(Finding::new("unix_bus", bus.socket));
    let runtime = bus.runtime;

    report.codex_sources = match runtime.as_ref() {
        Some(snapshot) => snapshot.codex_sources.clone(),
        None => crate::codex::discover(&config)
            .iter()
            .enumerate()
            .map(|(i, source)| {
                let (watch, discovery) = match source {
                    crate::codex::Discovered::Root(_) => {
                        (WatchState::Unavailable, CodexDiscovery::Discovered)
                    }
                    crate::codex::Discovered::Unsafe => {
                        (WatchState::Unavailable, CodexDiscovery::Unsafe)
                    }
                    crate::codex::Discovered::Duplicate => {
                        (WatchState::Disabled, CodexDiscovery::Duplicate)
                    }
                };
                CodexSourceReport {
                    source: i + 1,
                    watch,
                    discovery,
                    last_processed_ms: None,
                    evidence: CodexEvidence::Pending,
                }
            })
            .collect(),
    };
    if config.codex_config_unreadable {
        report.checks.push(Finding::new(
            "codex_config",
            (
                Error,
                "codex_config_unreadable",
                "Check the profile's codex-homes.json format and permissions.",
            ),
        ));
    }
    let install = InstallChecks::read(
        &config,
        #[cfg(windows)]
        invocation.windows_run_key.as_deref(),
    );
    report.checks.extend([
        Finding::new("auto_start", login(install.daemon, false)),
        Finding::new("tray_helper", login(install.tray, true)),
        Finding::new("claude_hooks", harness(install.claude, true)),
        Finding::new("opencode_plugin", harness(install.opencode, false)),
        Finding::new(
            "codex_tailer",
            tail(runtime.as_ref().map(|s| s.codex_tail), install.codex),
        ),
        Finding::new(
            "claude_fallback",
            tail(
                runtime.as_ref().map(|s| s.claude_tail),
                install.claude.expected(),
            ),
        ),
        Finding::new(
            "opencode_fallback",
            if config.opencode_db.is_none() {
                (
                    Info,
                    "tailer_disabled",
                    "The OpenCode fallback is disabled for this configuration.",
                )
            } else {
                tail(
                    runtime.as_ref().map(|s| s.opencode_poll),
                    install.opencode.expected() || install.opencode_db,
                )
            },
        ),
        Finding::new("telemetry", telemetry(runtime.as_ref())),
    ]);
    let (visual, capability) = capture(&config.data_dir, runtime.as_ref());
    report.checks.extend([
        Finding::new("visual_proof", visual),
        Finding::new("capture_capability", capability),
    ]);

    let (paired, pairing) = pairing(&config.data_dir);
    report.checks.push(Finding::new("pairing", pairing));
    report.checks.push(Finding::new(
        "sync",
        sync(paired, runtime.as_ref().map(|s| s.sync)),
    ));
    if install.receipt_unreadable {
        report.checks.push(Finding::new(
            "install_receipt",
            (
                Error,
                "receipt_unreadable",
                "Repair the installation using its original install method.",
            ),
        ));
    }

    let code = u8::from(
        report
            .checks
            .iter()
            .any(|check| matches!(check.status, Error)),
    );
    report.render(json, code)
}

type BusResult = (ResultText, Option<Snapshot>);

struct BusChecks {
    http: ResultText,
    #[cfg(unix)]
    socket: ResultText,
    runtime: Option<Snapshot>,
}

impl BusChecks {
    fn unchecked(http: ResultText) -> Self {
        Self {
            http,
            #[cfg(unix)]
            socket: (
                Info,
                "socket_unchecked",
                "Resolve the daemon bus issue and retry doctor.",
            ),
            runtime: None,
        }
    }
}

fn probe(config: &DaemonConfig) -> BusChecks {
    let token = match read_file(&config.data_dir.join(TOKEN_FILE), 1024) {
        Ok(Some(bytes)) if BusToken::parse(&bytes).is_some() => bytes,
        result => {
            let finding = if matches!(result, Ok(None)) {
                (
                    Error,
                    "daemon_token_missing",
                    "Start the daemon for this Traction profile.",
                )
            } else {
                (
                    Error,
                    "daemon_token_invalid",
                    "Check the daemon token and its permissions, then restart the daemon.",
                )
            };
            return BusChecks::unchecked(finding);
        }
    };
    let request = bus_request(
        "GET",
        DOCTOR_PATH,
        config.http_port,
        std::str::from_utf8(token.trim_ascii()).expect("validated ASCII token"),
        "",
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let Ok(runtime) = runtime else {
        let finding = (
            Error,
            "bus_unavailable",
            "Retry doctor from the Traction installation.",
        );
        return BusChecks::unchecked(finding);
    };
    let (http, status) = runtime.block_on(check_bus(
        async {
            tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, config.http_port)).await
        },
        &request,
    ));
    #[cfg(unix)]
    let (socket, socket_status) = runtime.block_on(check_bus(
        async { tokio::net::UnixStream::connect(&config.socket_path).await },
        &request,
    ));
    BusChecks {
        http,
        #[cfg(unix)]
        socket,
        runtime: {
            #[cfg(unix)]
            let status = status.or(socket_status);
            status
        },
    }
}

async fn check_bus<S>(connect: impl Future<Output = io::Result<S>>, request: &str) -> BusResult
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let result = tokio::time::timeout(PROBE_TIMEOUT, async {
        exchange(connect.await?, request).await
    });
    reply(result.await.ok().and_then(Result::ok))
}

async fn exchange(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    request: &str,
) -> io::Result<Reply> {
    stream.write_all(request.as_bytes()).await?;
    let mut raw = Vec::new();
    stream.take(8192).read_to_end(&mut raw).await?;
    parse_reply(&raw).ok_or_else(|| io::Error::other("invalid bus reply"))
}

fn reply(reply: Option<Reply>) -> BusResult {
    match reply {
        Some(Reply { status: 200, body }) => match serde_json::from_slice(&body) {
            Ok(status) => (
                (
                    Healthy,
                    "bus_authenticated",
                    "The daemon answered the authenticated health check.",
                ),
                Some(status),
            ),
            Err(_) => (
                (
                    Error,
                    "bus_invalid_reply",
                    "Check that this profile is running the packaged Traction daemon.",
                ),
                None,
            ),
        },
        Some(Reply { status: 401, .. }) => (
            (
                Error,
                "bus_token_rejected",
                "Check that the daemon and this command use the same Traction profile and token.",
            ),
            None,
        ),
        Some(Reply { status: 404, .. }) => (
            (
                Error,
                "bus_doctor_unsupported",
                "Restart or upgrade the daemon so it matches this Traction command.",
            ),
            None,
        ),
        Some(Reply { status: 503, .. }) => (
            (
                Error,
                "bus_not_ready",
                "Wait for daemon startup to finish and retry doctor.",
            ),
            None,
        ),
        _ => (
            (
                Error,
                "bus_unreachable",
                "Start the daemon and check the configured local listener.",
            ),
            None,
        ),
    }
}

fn login(state: EntryState, tray: bool) -> ResultText {
    match (state, tray) {
        (EntryState::Ready, false) => (
            Healthy,
            "login_enabled",
            "The daemon is configured to start at login.",
        ),
        (EntryState::Ready, true) => (
            Healthy,
            "tray_running",
            "The configured Tray Helper is running.",
        ),
        (EntryState::AtNextLogin, true) => (
            Info,
            "tray_waiting_for_login",
            "The Tray Helper is configured for the next graphical login.",
        ),
        (EntryState::Stopped, true) => (
            Error,
            "tray_stopped",
            "Start the configured Tray Helper or sign out and back in.",
        ),
        (EntryState::Optional, true) => (
            Info,
            "tray_not_configured",
            "The optional Tray Helper is not configured.",
        ),
        (EntryState::Missing, true) => (
            Error,
            "tray_entry_missing",
            "Restore the Tray Helper and its login entry with the original installer.",
        ),
        (EntryState::Missing, false) => (
            Error,
            "login_entry_missing",
            "Restore the daemon login entry with the original installer.",
        ),
        (EntryState::Disabled, _) => (
            Error,
            "login_entry_disabled",
            "Enable the Traction login entry for your user.",
        ),
        (EntryState::Conflict, _) => (
            Error,
            "login_entry_conflict",
            "Inspect the conflicting Traction login entry before repairing it.",
        ),
        _ => (
            Error,
            "login_entry_unreadable",
            "Check that your Traction login entries can be read.",
        ),
    }
}

fn harness(state: HarnessState, claude: bool) -> ResultText {
    match (state, claude) {
        (HarnessState::Ready, true) => (
            Healthy,
            "claude_hooks_ready",
            "The required Claude Code HTTP hooks are configured.",
        ),
        (HarnessState::Ready, false) => (
            Healthy,
            "opencode_plugin_ready",
            "The Traction plugin is configured for OpenCode.",
        ),
        (HarnessState::Absent, _) => (
            Info,
            "optional_harness_absent",
            "No configuration is needed for this optional Harness.",
        ),
        (HarnessState::Missing, true) => (
            Error,
            "claude_hook_missing",
            "Run 'traction install claude-code' to restore the required hooks.",
        ),
        (HarnessState::Missing, false) => (
            Error,
            "opencode_plugin_missing",
            "Run 'traction install opencode' to restore the plugin.",
        ),
        (HarnessState::Invalid, true) => (
            Error,
            "claude_hook_invalid",
            "Check the Claude Code hook settings and rerun 'traction install claude-code'.",
        ),
        (HarnessState::Invalid, false) => (
            Error,
            "opencode_plugin_invalid",
            "Check the Traction plugin and its OpenCode registration.",
        ),
        (HarnessState::Conflict, _) => (
            Error,
            "harness_registration_conflict",
            "Remove duplicate Traction registrations from the Harness configuration.",
        ),
        (HarnessState::TokenMismatch, _) => (
            Error,
            "harness_token_mismatch",
            "Restart your terminal and Harness so they use the current Traction token.",
        ),
    }
}

fn tail(state: Option<WatchState>, expected: bool) -> ResultText {
    if !expected {
        return (
            Info,
            "optional_tailer_idle",
            "The optional Harness has no local activity source to check.",
        );
    }
    match state {
        Some(WatchState::Ready) => (
            Healthy,
            "tailer_ready",
            "The daemon is watching the Harness source.",
        ),
        Some(WatchState::Waiting) => (
            Info,
            "tailer_waiting",
            "The daemon is waiting for the Harness to create its local source.",
        ),
        Some(WatchState::ReadFailed) => (
            Error,
            "tailer_read_failed",
            "Check the Harness data permissions and version, then restart the daemon.",
        ),
        Some(WatchState::Disabled | WatchState::Unavailable) => (
            Error,
            "tailer_unavailable",
            "Check the Harness location and permissions, then restart the daemon.",
        ),
        None => (
            Info,
            "tailer_unchecked",
            "Start the daemon to check its Harness workers.",
        ),
    }
}

fn telemetry(runtime: Option<&Snapshot>) -> ResultText {
    match runtime.map(|s| s.presence) {
        Some(Some(TelemetryTier::Full)) => (
            Healthy,
            "telemetry_full",
            "Full presence telemetry is available.",
        ),
        Some(Some(TelemetryTier::Reduced)) => (
            Info,
            "telemetry_reduced",
            "This desktop supports reduced presence telemetry.",
        ),
        Some(Some(TelemetryTier::IdleOnly)) => (
            Info,
            "telemetry_idle_only",
            "This desktop provides idle-only presence telemetry.",
        ),
        Some(Some(TelemetryTier::None)) => (
            Info,
            "telemetry_none",
            "This session provides no desktop presence telemetry. Harness tracking remains available.",
        ),
        Some(None) => (
            Error,
            "telemetry_worker_unavailable",
            "Restart the daemon to restore the presence worker.",
        ),
        None => (
            Info,
            "telemetry_unchecked",
            "Start the daemon to check its presence telemetry.",
        ),
    }
}

fn capture(data_dir: &Path, runtime: Option<&Snapshot>) -> (ResultText, ResultText) {
    let visual =
        read_file(&data_dir.join(settings::VISUAL_PROOF_FILE), 16 * 1024).and_then(|bytes| {
            bytes
                .map(|bytes| {
                    settings::VisualProof::parse(&bytes)
                        .ok_or_else(|| io::Error::other("invalid visual proof settings"))
                })
                .transpose()
        });
    let (enabled, finding) = match visual {
        Ok(Some(settings)) if settings.enabled => (
            true,
            (Healthy, "visual_proof_on", "Visual Proof Mode is enabled."),
        ),
        Ok(_) => (
            false,
            (Info, "visual_proof_off", "Visual Proof Mode is off."),
        ),
        Err(_) => (
            false,
            (
                Error,
                "visual_proof_settings_invalid",
                "Check the Visual Proof Mode settings.",
            ),
        ),
    };
    let capability = match grab::support() {
        Err(crate::capture::permission::Unsupported::Wayland) => (
            Info,
            "capture_x11_unavailable",
            "Visual Proof Mode requires a native X11 session on Linux.",
        ),
        Err(crate::capture::permission::Unsupported::MacosVersion) => (
            Info,
            "capture_macos_unsupported",
            "Visual Proof Mode requires macOS 14 or later.",
        ),
        Ok(()) if !enabled => (
            Info,
            "capture_opt_in",
            "Use 'traction visual-proof enable' if you want to check capture permission and enable Visual Proof Mode.",
        ),
        Ok(()) if !grab::permission_granted() => (
            Error,
            "capture_permission_missing",
            "Review Screen Recording permission in system settings or turn off Visual Proof Mode.",
        ),
        Ok(()) if runtime.is_some_and(|s| !s.capture) => (
            Error,
            "capture_worker_unavailable",
            "Restart the daemon to restore the capture worker.",
        ),
        Ok(()) => (
            Healthy,
            "capture_supported",
            "Screen capture is supported and permission is available.",
        ),
    };
    (finding, capability)
}

fn pairing(data: &Path) -> (bool, ResultText) {
    let token = read_file(&data.join(SERVER_TOKEN_FILE), 16 * 1024);
    let url = read_file(&data.join(SERVER_URL_FILE), 16 * 1024);
    match (token, url) {
        (Ok(None), Ok(None)) => (
            false,
            (
                Info,
                "device_unpaired",
                "Tracking works locally. Use 'traction login --server <url>' to pair when ready.",
            ),
        ),
        (Ok(Some(token)), Ok(Some(url)))
            if !token.trim_ascii().is_empty()
                && std::str::from_utf8(&url)
                    .ok()
                    .and_then(|url| url.trim().parse::<hyper::Uri>().ok())
                    .is_some_and(|uri| {
                        matches!(uri.scheme_str(), Some("http" | "https")) && uri.host().is_some()
                    }) =>
        {
            (
                true,
                (
                    Healthy,
                    "device_paired",
                    "Local Pairing credentials are present.",
                ),
            )
        }
        _ => (
            false,
            (
                Error,
                "pairing_incomplete",
                "Rerun 'traction login --server <url>' when online to restore Pairing.",
            ),
        ),
    }
}

fn sync(paired: bool, state: Option<SyncState>) -> ResultText {
    if !paired {
        return (
            Info,
            "sync_waiting_for_pairing",
            "Work stays local until this device is paired.",
        );
    }
    match state {
        Some(SyncState::Current) => (
            Healthy,
            "sync_current",
            "The last local sync pass found no sealed work waiting to upload.",
        ),
        Some(SyncState::Pending) => (Info, "sync_pending", "Sealed work is queued for upload."),
        Some(SyncState::Buffered) => (
            Info,
            "sync_buffered",
            "Sealed work is buffered locally. The daemon will retry when the server is reachable.",
        ),
        Some(SyncState::Paused) => (
            Info,
            "sync_paused",
            "Sync is paused with tracking. Use 'traction resume' when you are ready.",
        ),
        Some(SyncState::Checking | SyncState::WaitingForPairing) => (
            Info,
            "sync_waiting",
            "The next scheduled sync pass will check the local queue.",
        ),
        Some(SyncState::Expired) => (
            Error,
            "sync_history_expired",
            "Some sealed work was older than the server accepts. Keep it locally and sync newer work when online.",
        ),
        Some(SyncState::CredentialsRejected) => (
            Error,
            "sync_credentials_rejected",
            "Rerun 'traction login --server <url>' when online to refresh Pairing.",
        ),
        Some(SyncState::ServerRejected) => (
            Error,
            "sync_server_rejected",
            "Check the paired server or share this report with its operator.",
        ),
        Some(SyncState::LocalError) => (
            Error,
            "sync_local_error",
            "Check the local Traction data permissions and restart the daemon.",
        ),
        Some(SyncState::Unavailable) => (
            Error,
            "sync_unavailable",
            "Restart the daemon to restore the sync worker.",
        ),
        None => (
            Info,
            "sync_unchecked",
            "Start the daemon to check the local sync queue.",
        ),
    }
}
