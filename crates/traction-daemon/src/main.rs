//! `traction` (also shipped as `traction-daemon`): the daemon and its CLI.
//!
//! Starts the daemon (by default on `~/.traction` and port 41937), prints
//! `traction-daemon: listening on <addr>` to stderr, then waits for
//! `SIGINT`/`SIGTERM` (Unix) or Ctrl+C, Ctrl+Break or console close
//! (Windows) and runs the graceful shutdown, which flushes every accepted
//! Traction Event before exit. Any start error (e.g. "already running" or a
//! taken port) is one stderr line and a non-zero exit.
//!
//! Options (mainly so tests stay hermetic): `--data-dir <path>`,
//! `--port <n>` (`0` = ephemeral) and, on macOS/Linux, `--socket-path <path>`
//! (default `$XDG_RUNTIME_DIR/traction.sock`, else `<data dir>/daemon.sock`).
//!
//! Subcommands:
//! - `--version` prints the packaged version without starting the daemon.
//! - `doctor [--json]` reports local installation health without making changes.
//! - `ingest` submits one schema-v1 event on stdin through the authenticated bus.
//! - `uninstall [--dry-run] [--purge-local [--purge-exports]] [--data-dir <path>] [--port <n>]` removes the
//!   per-user installation. Local data and exports are kept by default.
//! - `pause [30m|2h]`, `resume` and `pause-status` (each with the usual
//!   `--data-dir`, `--port` and, on macOS/Linux, `--socket-path`) drive the
//!   running daemon's Device Pause over its bus (Unix socket first, else
//!   loopback HTTP) and print one line. A pause with no duration lasts until
//!   `resume`. Exit 0 = done, 1 = refused or bad usage, 3 = no daemon
//!   answering.
//! - `export-bundle --project <project_id> --out <file> [--data-dir <path>]`
//!   writes that Project's frame-less Audit Bundle (read-only; safe while the
//!   daemon runs).
//! - `submit --project <project_id> [--data-dir <path>]` exports that Project's
//!   bundle and sends it to the paired server (presigned upload, then
//!   `complete`); the server verifies and triages it.
//! - `submit --review --project <project_id> [--no-browser] [--port <n>]
//!   [--data-dir <path>]` opens the running daemon's Review & Redact page
//!   (a one-time loopback link; `--no-browser` prints it): look at every
//!   Frame, redact any for good, export and submit.
//! - `verify <bundle> [--trusted-key <hex>]... [--expect-tip <key_id>:<seq>:<hash>]`
//!   or `verify --data-dir <path> ...` checks a bundle or the local database
//!   offline. Exit 0 = verified (one chain), 2 = verified with more than one
//!   chain (key discontinuity), 1 = failed or unreadable.
//! - `visual-proof enable|disable|status [--data-dir <path>]` turns Visual
//!   Proof Mode (scheduled, encrypted screen Frames sealed into the chain)
//!   on or off, or prints `on`/`off`. Off by default.
//! - `vault pin|unpin|pins [<project_id>]` protects a Project's Frames from retention.
//! - `capture-frame ...` is internal: the child the daemon runs for one Frame
//!   (it prints one JSON status line).
//! - `login --server <url> [--data-dir <path>] [--no-browser]` pairs this
//!   device with the server (opens the approval page, then stores the device
//!   token in `<data dir>/server.token`, owner-only).
//! - `install claude-code [--settings <path>] [--claude-program <path>]
//!   [--port <n>] [--profile <path>]...` merges Traction's hooks into Claude
//!   Code's `settings.json` (default `$CLAUDE_CONFIG_DIR/settings.json`, else
//!   `~/.claude/settings.json`), writes the `/stop-track` and `/resume-track`
//!   command files next to it, adds the `TRACTION_TOKEN` block to each shell
//!   profile (default: the existing zsh, bash, fish and PowerShell ones; any
//!   `--profile` replaces that list), prints a summary to stdout and exits.
//!   On Windows it also sets `TRACTION_TOKEN` under `HKCU\Environment`
//!   (the test-only `--windows-env-key <subkey>` redirects that to a scratch
//!   key; it is deliberately left out of the usage text).
//! - `install opencode [--config-dir <dir>] [--opencode-program <path>]
//!   [--port <n>] [--profile <path>]...` writes `plugins/traction.ts` and the
//!   V1 `command/stop-track.md` / `command/resume-track.md` files into
//!   OpenCode's config folder (default `$XDG_CONFIG_HOME/opencode`, else
//!   `~/.config/opencode`, on every OS), never touching `opencode.json(c)`,
//!   and sets `TRACTION_TOKEN` like the Claude Code installer. A non-default
//!   `--port` only produces a warning: export `TRACTION_PORT` for OpenCode.
//! - `install autostart [--tray-program <path>] [--no-load]` registers the
//!   daemon (and the `traction-tray` helper next to it, or at
//!   `--tray-program`) as per-user login items: HKCU `Run` values on
//!   Windows, LaunchAgents on macOS, a `systemd --user` unit plus an XDG
//!   autostart entry on Linux. `uninstall autostart [--no-load]` removes
//!   only the entries Traction wrote. Never needs admin rights; `--no-load`
//!   skips `launchctl` / `systemctl`.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use traction_daemon::{
    AutostartInstall, ClaudeCodeInstall, DaemonConfig, OpenCodeInstall, PauseCliCommand,
};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) if message.starts_with("exit:") => ExitCode::from(
            message
                .strip_prefix("exit:")
                .and_then(|code| code.parse().ok())
                .unwrap_or(1),
        ),
        Err(message) => {
            eprintln!("traction-daemon: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1).peekable();
    match args.peek().and_then(|arg| arg.to_str()) {
        Some("--version") => {
            args.next();
            if args.next().is_some() {
                return Err("usage: traction --version".to_owned());
            }
            println!("traction {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("install") => {
            args.next();
            return install(args);
        }
        Some("uninstall") => {
            args.next();
            match args.peek().and_then(|arg| arg.to_str()) {
                Some("autostart") => {
                    args.next();
                    return autostart(false, args);
                }
                #[cfg(target_os = "macos")]
                Some("homebrew") => {
                    args.next();
                    if args.next().is_some() {
                        return Err("usage: traction uninstall homebrew".into());
                    }
                    return traction_daemon::uninstall_homebrew();
                }
                _ => return uninstall(args),
            }
        }
        Some("login") => {
            args.next();
            return traction_daemon::run_login(args);
        }
        Some("doctor") => {
            args.next();
            return finish(traction_daemon::run_doctor(args));
        }
        Some("ingest") => {
            args.next();
            return traction_daemon::run_ingest(args);
        }
        Some(name @ ("pause" | "resume" | "pause-status")) => {
            let command = match name {
                "pause" => PauseCliCommand::Pause,
                "resume" => PauseCliCommand::Resume,
                _ => PauseCliCommand::Status,
            };
            args.next();
            return traction_daemon::run_pause(command, args);
        }
        Some("export-bundle") => {
            args.next();
            return finish(traction_daemon::run_export(args)?);
        }
        Some("submit") => {
            args.next();
            return finish(traction_daemon::run_submit(args)?);
        }
        Some("verify") => {
            args.next();
            return finish(traction_daemon::run_verify(args)?);
        }
        Some("vault") => {
            args.next();
            return finish(traction_daemon::run_vault(args)?);
        }
        Some("visual-proof") => {
            args.next();
            return finish(traction_daemon::run_visual_proof(args)?);
        }
        // Internal: the daemon's short-lived capture child (one Frame).
        Some("capture-frame") => {
            args.next();
            return finish(traction_daemon::run_capture_frame(args)?);
        }
        _ => {}
    }
    let config = config_from_args(args)?;

    // Signals are registered before `start` so a signal that arrives during
    // startup is not lost (and does not kill the process mid-start).
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
        .map_err(|e| format!("cannot start the signal runtime: {e}"))?;
    let signals = runtime
        .block_on(async { ShutdownSignals::register() })
        .map_err(|e| format!("cannot register shutdown signals: {e}"))?;

    let mut daemon = traction_daemon::start(config).map_err(|e| e.to_string())?;
    eprintln!("traction-daemon: listening on {}", daemon.local_addr());

    let release_stop = runtime.block_on(async {
        tokio::select! {
            () = signals.recv() => None,
            permit = daemon.release_stop_requested() => Some(permit),
        }
    });
    if let Some(permit) = release_stop {
        daemon.shutdown_for_release(&permit)
    } else {
        daemon.shutdown().map_err(|e| e.to_string())
    }
}

fn config_from_args(mut args: impl Iterator<Item = OsString>) -> Result<DaemonConfig, String> {
    let mut data_dir: Option<PathBuf> = None;
    let mut port: Option<u16> = None;
    #[cfg(unix)]
    let mut socket_path: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--data-dir") => {
                let value = args.next().ok_or("--data-dir needs a path")?;
                data_dir = Some(PathBuf::from(value));
            }
            Some("--port") => {
                let value = args.next().ok_or("--port needs a number")?;
                let value = value
                    .to_str()
                    .and_then(|v| v.parse().ok())
                    .ok_or("--port needs a number from 0 to 65535")?;
                port = Some(value);
            }
            #[cfg(unix)]
            Some("--socket-path") => {
                let value = args.next().ok_or("--socket-path needs a path")?;
                socket_path = Some(PathBuf::from(value));
            }
            _ => return Err(USAGE.to_owned()),
        }
    }
    let mut config = match data_dir {
        Some(dir) => DaemonConfig::new(dir),
        None => DaemonConfig::default_for_user().map_err(|e| e.to_string())?,
    };
    if let Some(port) = port {
        config.http_port = port;
    }
    #[cfg(unix)]
    if let Some(socket_path) = socket_path {
        config.socket_path = socket_path;
    }
    Ok(config)
}

fn uninstall(args: impl Iterator<Item = OsString>) -> Result<(), String> {
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    {
        let mut dry_run = false;
        let mut purge_local = false;
        let mut purge_exports = false;
        let mut options = Vec::new();
        let mut args = args;
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--dry-run") if !dry_run => dry_run = true,
                Some("--purge-local") if !purge_local => purge_local = true,
                Some("--purge-exports") if !purge_exports => purge_exports = true,
                Some("--data-dir" | "--port") => {
                    options.push(arg);
                    options.push(args.next().ok_or(UNINSTALL_USAGE)?);
                }
                _ => return Err(UNINSTALL_USAGE.into()),
            }
        }
        let config = config_from_args(options.into_iter())?;
        if config.http_port == 0 || (purge_exports && !purge_local) {
            return Err(UNINSTALL_USAGE.into());
        }
        if purge_local {
            traction_daemon::run_purge(&config, dry_run, purge_exports)
        } else {
            traction_daemon::run_uninstall(config, dry_run)
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = args;
        Err("packaged uninstall is unavailable on this platform".into())
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
const UNINSTALL_USAGE: &str = "usage: traction uninstall [--dry-run] [--purge-local [--purge-exports]] [--data-dir <path>] [--port <n>]";

/// Prints a finished `export-bundle`/`verify` run. A non-zero code travels as
/// the internal `exit:<n>` error so `main` returns it without printing more.
fn finish(outcome: traction_daemon::Outcome) -> Result<(), String> {
    print!("{}", outcome.stdout);
    match outcome.code {
        0 => Ok(()),
        code => Err(format!("exit:{code}")),
    }
}

/// `install <harness> [options]`.
fn install(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let harness = match args.next().as_ref().and_then(|arg| arg.to_str()) {
        Some("autostart") => return autostart(true, args),
        #[cfg(windows)]
        Some("windows-release") if args.next().is_none() => {
            return traction_daemon::install_windows_release();
        }
        #[cfg(target_os = "linux")]
        Some("linux-release") if args.next().is_none() => {
            return traction_daemon::install_linux_release();
        }
        #[cfg(target_os = "macos")]
        Some("macos-release") if args.next().is_none() => {
            return traction_daemon::install_macos_release();
        }
        #[cfg(target_os = "macos")]
        Some("homebrew-upgrade") => {
            let cask = args.next().map(PathBuf::from).ok_or(INSTALL_USAGE)?;
            if args.next().is_some() {
                return Err(INSTALL_USAGE.into());
            }
            return traction_daemon::upgrade_homebrew(&cask);
        }
        #[cfg(target_os = "macos")]
        Some("homebrew") if args.next().is_none() => {
            return traction_daemon::install_homebrew();
        }
        Some("claude-code") => Harness::ClaudeCode,
        Some("opencode") => Harness::OpenCode,
        _ => return Err(INSTALL_USAGE.to_owned()),
    };
    let mut config_path: Option<PathBuf> = None;
    let mut program: Option<PathBuf> = None;
    let mut port: Option<u16> = None;
    let mut profiles: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    let mut env_key: Option<String> = None;
    while let Some(arg) = args.next() {
        match (arg.to_str(), harness) {
            (Some("--settings"), Harness::ClaudeCode) => {
                config_path = Some(PathBuf::from(args.next().ok_or("--settings needs a path")?));
            }
            (Some("--claude-program"), Harness::ClaudeCode) => {
                program = Some(PathBuf::from(
                    args.next().ok_or("--claude-program needs a path")?,
                ));
            }
            (Some("--config-dir"), Harness::OpenCode) => {
                config_path = Some(PathBuf::from(
                    args.next().ok_or("--config-dir needs a path")?,
                ));
            }
            (Some("--opencode-program"), Harness::OpenCode) => {
                program = Some(PathBuf::from(
                    args.next().ok_or("--opencode-program needs a path")?,
                ));
            }
            (Some("--port"), _) => {
                port = Some(
                    args.next()
                        .as_ref()
                        .and_then(|v| v.to_str())
                        .and_then(|v| v.parse().ok())
                        .filter(|&port| port != 0)
                        .ok_or("--port needs a number from 1 to 65535")?,
                );
            }
            (Some("--profile"), _) => {
                profiles.push(PathBuf::from(args.next().ok_or("--profile needs a path")?));
            }
            // Test-only (the Seam B tests' scratch `HKCU` key): left out of
            // INSTALL_USAGE so users never see or rely on it.
            #[cfg(windows)]
            (Some("--windows-env-key"), _) => {
                env_key = Some(
                    args.next()
                        .and_then(|v| v.into_string().ok())
                        .filter(|v| !v.is_empty())
                        .ok_or("--windows-env-key needs an HKCU subkey")?,
                );
            }
            (Some(flag @ ("--settings" | "--claude-program")), Harness::OpenCode) => {
                return Err(format!("`{flag}` is only for `install claude-code`"));
            }
            (Some(flag @ ("--config-dir" | "--opencode-program")), Harness::ClaudeCode) => {
                return Err(format!("`{flag}` is only for `install opencode`"));
            }
            _ => return Err(INSTALL_USAGE.to_owned()),
        }
    }
    let (report, warnings) = match harness {
        Harness::ClaudeCode => {
            let mut install = ClaudeCodeInstall::for_user().map_err(|e| e.to_string())?;
            if let Some(path) = config_path {
                install.settings = path;
            }
            if let Some(path) = program {
                install.claude_program = path;
            }
            if let Some(port) = port {
                install.port = port;
            }
            if !profiles.is_empty() {
                install.profiles = profiles;
            }
            #[cfg(windows)]
            if let Some(key) = env_key {
                install.windows_env_key = key;
            }
            let report = install.run().map_err(|e| e.to_string())?;
            (report.to_string(), report.warnings)
        }
        Harness::OpenCode => {
            let mut install = OpenCodeInstall::for_user().map_err(|e| e.to_string())?;
            if let Some(path) = config_path {
                install.config_dir = path;
            }
            if let Some(path) = program {
                install.opencode_program = path;
            }
            if let Some(port) = port {
                install.port = port;
            }
            if !profiles.is_empty() {
                install.profiles = profiles;
            }
            #[cfg(windows)]
            if let Some(key) = env_key {
                install.windows_env_key = key;
            }
            let report = install.run().map_err(|e| e.to_string())?;
            (report.to_string(), report.warnings)
        }
    };
    for warning in &warnings {
        eprintln!("traction-daemon: warning: {warning}");
    }
    print!("{report}");
    Ok(())
}

/// `install autostart` / `uninstall autostart`.
fn autostart(install: bool, mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let mut config = AutostartInstall::for_user().map_err(|e| e.to_string())?;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--tray-program") if install => {
                config.tray_program =
                    PathBuf::from(args.next().ok_or("--tray-program needs a path")?);
            }
            Some("--no-load") => config.load = false,
            // Test-only root overrides, left out of the usage text.
            Some("--launch-agents-dir") => {
                config.launch_agents_dir =
                    PathBuf::from(args.next().ok_or("--launch-agents-dir needs a path")?);
            }
            Some("--config-home") => {
                config.config_home =
                    PathBuf::from(args.next().ok_or("--config-home needs a path")?);
            }
            #[cfg(windows)]
            Some("--windows-run-key") => {
                config.windows_run_key = args
                    .next()
                    .and_then(|v| v.into_string().ok())
                    .filter(|v| !v.is_empty())
                    .ok_or("--windows-run-key needs an HKCU subkey")?;
            }
            _ => return Err(INSTALL_USAGE.to_owned()),
        }
    }
    let report = if install {
        config.install()
    } else {
        config.uninstall()
    }
    .map_err(|e| e.to_string())?;
    for warning in &report.warnings {
        eprintln!("traction-daemon: warning: {warning}");
    }
    print!("{report}");
    Ok(())
}

#[derive(Clone, Copy)]
enum Harness {
    ClaudeCode,
    OpenCode,
}

const INSTALL_USAGE: &str = "usage: traction-daemon install claude-code \
    [--settings <path>] [--claude-program <path>] [--port <n>] [--profile <path>]...\n       \
    traction-daemon install opencode \
    [--config-dir <dir>] [--opencode-program <path>] [--port <n>] [--profile <path>]...\n       \
    traction-daemon install autostart [--tray-program <path>] [--no-load]\n       \
    traction-daemon uninstall autostart [--no-load]";

#[cfg(unix)]
const USAGE: &str = "unknown argument (use --data-dir <path>, --port <n>, --socket-path <path>)";
#[cfg(not(unix))]
const USAGE: &str = "unknown argument (use --data-dir <path>, --port <n>)";

#[cfg(unix)]
struct ShutdownSignals {
    interrupt: tokio::signal::unix::Signal,
    terminate: tokio::signal::unix::Signal,
}

#[cfg(unix)]
impl ShutdownSignals {
    fn register() -> std::io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }

    async fn recv(mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => {}
            _ = self.terminate.recv() => {}
        }
    }
}

#[cfg(windows)]
struct ShutdownSignals {
    ctrl_c: tokio::signal::windows::CtrlC,
    ctrl_break: tokio::signal::windows::CtrlBreak,
    ctrl_close: tokio::signal::windows::CtrlClose,
    ctrl_shutdown: tokio::signal::windows::CtrlShutdown,
}

#[cfg(windows)]
impl ShutdownSignals {
    fn register() -> std::io::Result<Self> {
        use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close, ctrl_shutdown};
        Ok(Self {
            ctrl_c: ctrl_c()?,
            ctrl_break: ctrl_break()?,
            ctrl_close: ctrl_close()?,
            ctrl_shutdown: ctrl_shutdown()?,
        })
    }

    /// For console close and system shutdown, tokio keeps the OS handler
    /// thread parked, so Windows waits (up to its grace period) while the
    /// main thread flushes and returns.
    async fn recv(mut self) {
        tokio::select! {
            _ = self.ctrl_c.recv() => {}
            _ = self.ctrl_break.recv() => {}
            _ = self.ctrl_close.recv() => {}
            _ = self.ctrl_shutdown.recv() => {}
        }
    }
}
