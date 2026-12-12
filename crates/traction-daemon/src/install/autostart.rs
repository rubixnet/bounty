//! `traction-daemon install autostart` / `uninstall autostart`: user-space
//! login items for the daemon and the Tray Helper.
//!
//! - Windows ([`windows`]): `HKCU\...\Run` values `Traction Daemon` and
//!   `Traction Tray`.
//! - macOS ([`macos`]): LaunchAgents `dev.traction.daemon.plist` and
//!   `dev.traction.tray.plist`.
//! - Linux ([`linux`]): a `systemd --user` unit for the daemon and an XDG
//!   autostart `.desktop` entry for the tray.
//!
//! Rules that hold on every OS:
//! - Nothing here asks for elevation: only the user's own hive, folders and
//!   service manager are touched (never `HKLM`, `/Library`, `/etc`).
//! - Every entry carries a Traction marker. Install refuses (writing
//!   nothing, non-zero exit) when a same-named entry exists without it;
//!   uninstall removes only marked entries and reports any other (warning,
//!   exit 0, entry left alone).
//! - Rerunning install rewrites identical content; an unchanged entry is
//!   not reloaded.
//! - The launch commands are the bare program path: no flags, so both
//!   programs use their defaults, and nothing in this module can switch on
//!   any optional sensor.
//! - The tray program is optional: when it is not there, only the daemon
//!   entry is installed and a warning says so.
//! - Loading (`launchctl`, `systemctl`) is skipped by `--no-load`; a failed
//!   load is a warning because the entry is on disk and starts at next login.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::claude_code::InstallError;
use crate::fsutil::replace_file;

pub mod linux;
pub mod macos;
pub mod windows;

/// The tray helper's file name next to the daemon.
#[cfg(windows)]
pub const TRAY_FILE: &str = "traction-tray.exe";
/// The tray helper's file name next to the daemon.
#[cfg(not(windows))]
pub const TRAY_FILE: &str = "traction-tray";

/// How much of an existing entry is read to look for the marker.
const MARKER_BYTES: usize = 64 * 1024;

/// The installer's inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutostartInstall {
    /// The daemon binary the entries launch (default: the running one).
    pub daemon_program: PathBuf,
    /// The tray helper (default: next to the daemon). Used only if it exists.
    pub tray_program: PathBuf,
    /// Run `launchctl` / `systemctl` after writing (off by `--no-load`).
    pub load: bool,
    /// macOS: the LaunchAgents folder (default `~/Library/LaunchAgents`).
    pub launch_agents_dir: PathBuf,
    /// Linux: the XDG config home (default `$XDG_CONFIG_HOME`, else
    /// `~/.config`).
    pub config_home: PathBuf,
    /// Windows: the `HKCU` subkey holding the `Run` values.
    #[cfg(windows)]
    pub windows_run_key: String,
}

impl AutostartInstall {
    /// The defaults for the current user and running binary.
    pub fn for_user() -> Result<Self, InstallError> {
        let home = std::env::home_dir()
            .filter(|home| home.is_absolute())
            .ok_or(InstallError::NoHomeDir)?;
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        let exe = std::env::current_exe().map_err(|error| InstallError::Write {
            path: PathBuf::from("the running traction-daemon binary"),
            error,
        })?;
        let daemon_program = crate::paths::canonicalize(&exe).unwrap_or(exe);
        let tray_program = daemon_program
            .parent()
            .map(|dir| dir.join(TRAY_FILE))
            .unwrap_or_else(|| PathBuf::from(TRAY_FILE));
        Ok(Self {
            daemon_program,
            tray_program,
            load: true,
            launch_agents_dir: home.join("Library").join("LaunchAgents"),
            config_home,
            #[cfg(windows)]
            windows_run_key: windows::RUN_KEY.to_owned(),
        })
    }

    /// Writes (or rewrites) the entries and loads them.
    pub fn install(&self) -> Result<AutostartReport, InstallError> {
        let (plan, mut report) = self.plan()?;
        #[cfg(target_os = "macos")]
        macos::install(self, &plan, &mut report)?;
        #[cfg(target_os = "linux")]
        linux::install(self, &plan, &mut report)?;
        #[cfg(windows)]
        windows::install(self, &plan, &mut report)?;
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let _ = plan;
        Ok(report)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn install_release_agents(
        &self,
        config: &crate::config::DaemonConfig,
    ) -> Result<AutostartReport, InstallError> {
        let (plan, mut report) = self.plan()?;
        macos::install_release_agents(self, &plan, &mut report, config)?;
        Ok(report)
    }

    fn plan(&self) -> Result<(Plan, AutostartReport), InstallError> {
        let daemon = checked_program(&self.daemon_program)?;
        let mut report = AutostartReport::default();
        let tray = match crate::paths::canonicalize(&self.tray_program) {
            Some(path) if path.is_file() => Some(checked_program(&path)?),
            _ => {
                report.warnings.push(format!(
                    "the tray helper {} was not found; only the daemon entry was installed \
                     (pass --tray-program <path> and rerun to add the tray)",
                    self.tray_program.display()
                ));
                None
            }
        };
        Ok((Plan { daemon, tray }, report))
    }

    /// Removes the Traction-marked entries; anything else is reported.
    pub fn uninstall(&self) -> Result<AutostartReport, InstallError> {
        let mut report = AutostartReport::default();
        #[cfg(target_os = "macos")]
        macos::uninstall(self, &mut report)?;
        #[cfg(target_os = "linux")]
        linux::uninstall(self, &mut report)?;
        #[cfg(windows)]
        windows::uninstall(self, &mut report)?;
        Ok(report)
    }
}

/// What to register: the daemon always, the tray when it exists.
pub struct Plan {
    pub daemon: PathBuf,
    pub tray: Option<PathBuf>,
}

/// What a run did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AutostartReport {
    /// One line per entry written, kept or removed.
    pub lines: Vec<String>,
    /// Problems that did not stop the run (shown on stderr).
    pub warnings: Vec<String>,
}

impl fmt::Display for AutostartReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for line in &self.lines {
            writeln!(f, "{line}")?;
        }
        Ok(())
    }
}

/// A program path the entries can carry: absolute, UTF-8, one line.
fn checked_program(path: &Path) -> Result<PathBuf, InstallError> {
    let bad = |why: &str| InstallError::Write {
        path: path.to_path_buf(),
        error: io::Error::new(io::ErrorKind::InvalidInput, why.to_owned()),
    };
    let text = path.to_str().ok_or_else(|| bad("the path is not UTF-8"))?;
    if !path.is_absolute() {
        return Err(bad("the path is not absolute"));
    }
    if text.chars().any(char::is_control) {
        return Err(bad("the path holds a control character"));
    }
    Ok(path.to_path_buf())
}

/// A file entry's state on disk.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Existing {
    Missing,
    Ours,
    Foreign,
}

/// Whether `path` is missing, a Traction entry (it holds `marker`) or not.
pub(crate) fn inspect(path: &Path, marker: &str) -> io::Result<Existing> {
    use std::io::Read;
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Existing::Missing),
        Err(error) => return Err(error),
    };
    let mut head = Vec::new();
    file.by_ref()
        .take(MARKER_BYTES as u64)
        .read_to_end(&mut head)?;
    Ok(if String::from_utf8_lossy(&head).contains(marker) {
        Existing::Ours
    } else {
        Existing::Foreign
    })
}

/// Writes `content` unless the file already holds exactly it; true if
/// the file changed.
pub(crate) fn write_if_changed(path: &Path, content: &str) -> io::Result<bool> {
    if fs::read(path).is_ok_and(|current| current == content.as_bytes()) {
        return Ok(false);
    }
    replace_file(path, content.as_bytes())?;
    Ok(true)
}

/// Refuses the whole install if any of `entries` (path, marker) is foreign.
pub(crate) fn refuse_foreign(entries: &[(&Path, &str)]) -> Result<(), InstallError> {
    for (path, marker) in entries {
        let existing = inspect(path, marker).map_err(|error| InstallError::Write {
            path: path.to_path_buf(),
            error,
        })?;
        if existing == Existing::Foreign {
            return Err(InstallError::Foreign {
                path: path.to_path_buf(),
            });
        }
    }
    Ok(())
}

/// Removes `path` if it is a Traction entry; a foreign one is reported.
/// Returns true if the entry was ours (and is now gone).
pub(crate) fn remove_ours(
    path: &Path,
    marker: &str,
    report: &mut AutostartReport,
) -> Result<bool, InstallError> {
    let write_error = |error| InstallError::Write {
        path: path.to_path_buf(),
        error,
    };
    match inspect(path, marker).map_err(write_error)? {
        Existing::Missing => Ok(false),
        Existing::Ours => {
            fs::remove_file(path).map_err(write_error)?;
            report.lines.push(format!("removed: {}", path.display()));
            Ok(true)
        }
        Existing::Foreign => {
            report
                .warnings
                .push(foreign_note(&path.display().to_string()));
            Ok(false)
        }
    }
}

/// The uninstall warning for an entry Traction did not write.
pub(crate) fn foreign_note(what: &str) -> String {
    format!("{what} was not written by Traction and was left untouched")
}

/// Runs a service-manager command; the error is a one-line reason.
pub(crate) fn run_tool(program: &str, args: &[&str]) -> Result<(), String> {
    let output = Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("`{program}` could not run: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr);
    Err(format!(
        "`{program} {}` failed ({}): {}",
        args.join(" "),
        output.status,
        detail.trim()
    ))
}
