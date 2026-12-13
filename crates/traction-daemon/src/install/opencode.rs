//! `traction-daemon install opencode`: wires OpenCode into Traction.
//!
//! Steps, in order:
//! 1. refuse (writing nothing) if any file Traction would write already
//!    exists without the Traction marker;
//! 2. warnings that never stop the install: the `opencode --version` check
//!    (major 1 or 2 is supported) and another Traction registration;
//! 3. `plugins/traction.ts` (the package source, embedded at build time) and
//!    the `command/stop-track.md` / `command/resume-track.md` files, written
//!    only when `opencode --version` reports major 1 (or cannot be read). On
//!    major 2 the command files collide with the plugin's own commands and
//!    the markdown ones win (proved by the 2.4.3 fixtures), so a Traction-
//!    marked pair is removed there instead;
//! 4. the shared `TRACTION_TOKEN` step (profiles, and on Windows `HKCU`).
//!
//! `opencode.json` / `opencode.jsonc` are only ever read, to spot a duplicate
//! registration; they are never written.
//!
//! The plugin reads the daemon port from `TRACTION_PORT` (default 41937). A
//! non-default `--port` is not written anywhere: the installer warns that the
//! user must export `TRACTION_PORT` themselves.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use std::fmt;

use super::claude_code::InstallError;
use super::profile;
use super::token;
use super::version::{self, Version};
use crate::claude_code::pause::{Command, PauseAction};
use crate::config::{DEFAULT_HTTP_PORT, DaemonConfig};
use crate::fsutil::replace_file;
use crate::token::TOKEN_FILE;

/// The plugin file, embedded from the package so the two never drift.
pub(super) const PLUGIN_SOURCE: &str =
    include_str!("../../../../packages/opencode-plugin/src/traction.ts");
/// Text on the plugin's first line that marks the file as Traction's.
pub(super) const PLUGIN_MARKER: &str =
    "traction-opencode-plugin: managed by traction-daemon install opencode";
/// The marker inside the command files' front matter.
const COMMAND_MARKER: &str =
    "# traction: managed by `traction-daemon install opencode`; rerunning it rewrites this file";
/// How much of a file is read to find its marker.
const MARKER_BYTES: usize = 4096;
/// The largest `opencode.json(c)` scanned for a duplicate registration.
const MAX_CONFIG_BYTES: usize = 256 * 1024;
pub(super) const PLUGIN_FILE: &str = "traction.ts";
/// The OpenCode majors the plugin supports.
const SUPPORTED_MAJORS: [u32; 2] = [1, 2];

/// The OpenCode installer's inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodeInstall {
    /// OpenCode's config folder (holds `plugins/`, `command/`, `opencode.json`).
    pub config_dir: PathBuf,
    /// The program run as `<opencode_program> --version`.
    pub opencode_program: PathBuf,
    /// The daemon's loopback HTTP port (only checked against the default).
    pub port: u16,
    /// The shell profiles that get the `TRACTION_TOKEN` block.
    pub profiles: Vec<PathBuf>,
    /// The daemon's token file the profile block reads at shell start.
    pub token_file: PathBuf,
    /// The `HKCU` subkey `TRACTION_TOKEN` is set under.
    #[cfg(windows)]
    pub windows_env_key: String,
}

impl OpenCodeInstall {
    /// The defaults: `<$XDG_CONFIG_HOME or ~/.config>/opencode` on every OS
    /// (OpenCode uses xdg-basedir semantics everywhere), `opencode` on
    /// `PATH`, port 41937, the user's existing profiles.
    pub fn for_user() -> Result<Self, InstallError> {
        let data_dir = DaemonConfig::default_for_user()
            .map_err(|_| InstallError::NoHomeDir)?
            .data_dir;
        let home = data_dir.parent().ok_or(InstallError::NoHomeDir)?;
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        Ok(Self {
            config_dir: config_home.join("opencode"),
            opencode_program: PathBuf::from("opencode"),
            port: DEFAULT_HTTP_PORT,
            profiles: profile::default_profiles(home),
            token_file: data_dir.join(TOKEN_FILE),
            #[cfg(windows)]
            windows_env_key: super::user_env::ENVIRONMENT_KEY.to_owned(),
        })
    }

    /// Runs every install step.
    pub fn run(&self) -> Result<OpenCodeInstallReport, InstallError> {
        self.run_with(
            |_| true,
            #[cfg(windows)]
            Some(&self.windows_env_key),
        )
    }

    pub(super) fn run_with(
        &self,
        may_change: impl Fn(&Path) -> bool,
        #[cfg(windows)] windows_env_key: Option<&str>,
    ) -> Result<OpenCodeInstallReport, InstallError> {
        let data_dir = self
            .token_file
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .ok_or_else(|| InstallError::TokenFileWithoutFolder(self.token_file.clone()))?;

        let plugin_path = self.plugins_dir().join(PLUGIN_FILE);
        let found_version = version::probe(&self.opencode_program);
        // Major 2 loads `command/*.md` into the same name map as the plugin's
        // commands and the markdown ones win, so only major 1 (or an unknown
        // version) gets them.
        let write_commands = match found_version {
            Some(Version(major, ..)) => major == 1,
            None => true,
        };
        let mut files = vec![(
            plugin_path.clone(),
            PLUGIN_SOURCE.to_owned(),
            Marker::Plugin,
        )];
        let mut stale_commands = Vec::new();
        for command in Command::ALL {
            let path = self.config_dir.join("command").join(command.file_name);
            if write_commands {
                files.push((path, command_file(command), Marker::Command));
            } else {
                stale_commands.push(path);
            }
        }
        files.retain(|(path, _, _)| may_change(path));
        stale_commands.retain(|path| may_change(path));
        // Checked for all files before the first write.
        for (path, _, marker) in &files {
            if is_foreign(path, *marker).map_err(|error| InstallError::Write {
                path: path.clone(),
                error,
            })? {
                return Err(InstallError::Foreign { path: path.clone() });
            }
        }

        let mut warnings = Vec::new();
        match found_version {
            Some(Version(major, ..)) if SUPPORTED_MAJORS.contains(&major) => {}
            Some(found) => warnings.push(format!(
                "OpenCode {found} is not major 1 or 2, which the plugin was built for; \
                 installing anyway"
            )),
            None => warnings.push(
                "could not check the OpenCode version (is `opencode` on PATH?); installing anyway. Install it, or pass \
                 `--opencode-program <path>` (on Windows, the path to `opencode.cmd`)"
                    .to_owned(),
            ),
        }
        warnings.extend(self.duplicate_registrations(&plugin_path));
        if self.port != DEFAULT_HTTP_PORT {
            warnings.push(format!(
                "the plugin calls port {DEFAULT_HTTP_PORT} unless TRACTION_PORT is set; \
                 export TRACTION_PORT={} for OpenCode",
                self.port
            ));
        }

        for path in &stale_commands {
            match is_foreign(path, Marker::Command) {
                Ok(false) if path.exists() => {
                    fs::remove_file(path).map_err(|error| InstallError::Write {
                        path: path.clone(),
                        error,
                    })?;
                    warnings.push(format!(
                        "removed {}: on OpenCode 2 the plugin provides /stop-track and /resume-track",
                        path.display()
                    ));
                }
                Ok(_) => {}
                Err(error) => warnings.push(format!(
                    "could not read {} to see whether Traction wrote it ({error}); left it alone",
                    path.display()
                )),
            }
        }
        let mut installed = Vec::new();
        for (path, contents, _) in &files {
            if !fs::read(path).is_ok_and(|bytes| bytes == contents.as_bytes()) {
                replace_file(path, contents.as_bytes()).map_err(|error| InstallError::Write {
                    path: path.clone(),
                    error,
                })?;
            }
            installed.push(path.clone());
        }

        let token = token::install(
            &self
                .profiles
                .iter()
                .filter(|path| may_change(path))
                .cloned()
                .collect::<Vec<_>>(),
            &self.token_file,
            data_dir,
            #[cfg(windows)]
            windows_env_key,
        );
        warnings.extend(token.warnings);

        Ok(OpenCodeInstallReport {
            files: installed,
            profiles: token.profiles,
            user_env: token.user_env,
            warnings,
        })
    }

    pub(super) fn plugins_dir(&self) -> PathBuf {
        self.config_dir.join("plugins")
    }

    /// Warnings for other Traction registrations: a `plugin`/`plugins` entry
    /// in `opencode.json(c)` mentioning traction, or another file under
    /// `plugin/` or `plugins/` carrying the plugin marker.
    pub(super) fn duplicate_registrations(&self, ours: &Path) -> Vec<String> {
        let mut found = Vec::new();
        for name in ["opencode.json", "opencode.jsonc"] {
            let path = self.config_dir.join(name);
            match read_prefix(&path, MAX_CONFIG_BYTES) {
                Ok((bytes, true)) if bytes.len() > MAX_CONFIG_BYTES => found.push(format!(
                    "{} is larger than {} KiB; skipped the duplicate-registration check for it",
                    path.display(),
                    MAX_CONFIG_BYTES / 1024
                )),
                Ok((bytes, _)) => {
                    if registration_mentions_traction(&String::from_utf8_lossy(&bytes)) {
                        found.push(format!(
                            "{} registers a Traction plugin of its own; \
                             OpenCode may load it twice",
                            path.display()
                        ));
                    }
                }
                Err(_) => {}
            }
        }
        for dir in ["plugin", "plugins"] {
            let Ok(entries) = fs::read_dir(self.config_dir.join(dir)) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let is_script = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext == "ts" || ext == "js");
                if path == ours || !is_script || !path.is_file() {
                    continue;
                }
                let head = read_prefix(&path, MARKER_BYTES).map(|(bytes, _)| bytes);
                if head.is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains(PLUGIN_MARKER)) {
                    found.push(format!(
                        "{} is another Traction plugin file; OpenCode may load it twice",
                        path.display()
                    ));
                }
            }
        }
        found
    }
}

/// What an OpenCode install did, printed as the summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodeInstallReport {
    /// The plugin and command files, written or already current.
    pub files: Vec<PathBuf>,
    /// The profiles holding the `TRACTION_TOKEN` block.
    pub profiles: Vec<PathBuf>,
    /// Where the per-user `TRACTION_TOKEN` was set (Windows only).
    pub user_env: Option<String>,
    pub warnings: Vec<String>,
}

impl fmt::Display for OpenCodeInstallReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, file) in self.files.iter().enumerate() {
            let kind = if i == 0 { "plugin" } else { "command" };
            writeln!(f, "{kind}: {}", file.display())?;
        }
        for profile in &self.profiles {
            writeln!(f, "profile: {} (exports TRACTION_TOKEN)", profile.display())?;
        }
        if self.profiles.is_empty() {
            writeln!(
                f,
                "profiles: none found (pass --profile <path> so new terminals get TRACTION_TOKEN)"
            )?;
        }
        if let Some(user_env) = &self.user_env {
            writeln!(f, "user environment variable: {user_env}")?;
        }
        for warning in &self.warnings {
            writeln!(f, "warning: {warning}")?;
        }
        writeln!(
            f,
            "open a new terminal (and restart OpenCode) so the plugin can authenticate"
        )
    }
}

/// The full text of `command`'s file (V1: only runs when the plugin is not
/// loaded, so the body says nothing was paused).
fn command_file(command: Command) -> String {
    let verb = match command.action {
        PauseAction::Stop => "paused",
        PauseAction::Resume => "resumed",
    };
    format!(
        "---\ndescription: {}\n{COMMAND_MARKER}\n---\nTraction isn't running; tracking was not {verb}.\n",
        command.description
    )
}

/// Which marker a Traction-written file carries.
#[derive(Clone, Copy)]
enum Marker {
    /// On the first line of the plugin file.
    Plugin,
    /// A line inside the front matter of a command file.
    Command,
}

impl Marker {
    fn present_in(self, head: &str) -> bool {
        match self {
            Self::Plugin => head
                .lines()
                .next()
                .is_some_and(|l| l.contains(PLUGIN_MARKER)),
            Self::Command => {
                let mut lines = head.lines();
                lines.next().is_some_and(|l| l.trim_end() == "---")
                    && lines
                        .take_while(|l| l.trim_end() != "---")
                        .any(|l| l.trim_end() == COMMAND_MARKER)
            }
        }
    }
}

/// Whether `path` exists and does not carry its marker (non-UTF-8 counts as
/// foreign). Only the first [`MARKER_BYTES`] are read.
fn is_foreign(path: &Path, marker: Marker) -> io::Result<bool> {
    match read_prefix(path, MARKER_BYTES) {
        Ok((bytes, _)) => Ok(match std::str::from_utf8(&bytes) {
            Ok(text) => !marker.present_in(text),
            // A cut inside a multi-byte character is still fine: lossy.
            Err(_) => !marker.present_in(&String::from_utf8_lossy(&bytes)),
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Up to `max` bytes of `path`, and whether the file held more than `max`
/// (in which case `max + 1` bytes are returned).
fn read_prefix(path: &Path, max: usize) -> io::Result<(Vec<u8>, bool)> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular file",
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)?;
    let more = bytes.len() > max;
    if more && max == MARKER_BYTES {
        bytes.truncate(max);
    }
    Ok((bytes, more))
}

/// The package name or file identified by a top-level plugin entry. Both
/// OpenCode keys accept strings and tuples with an options object.
pub(super) fn traction_registrations(bytes: &[u8]) -> Option<Vec<String>> {
    let json = json_without_comments(bytes)?;
    let config: serde_json::Value = serde_json::from_slice(&json).ok()?;
    Some(
        ["plugin", "plugins"]
            .into_iter()
            .filter_map(|key| config.get(key)?.as_array())
            .flatten()
            .filter_map(|entry| {
                entry
                    .as_str()
                    .or_else(|| entry.as_array()?.first()?.as_str())
            })
            .filter(|name| name.to_ascii_lowercase().contains("traction"))
            .map(str::to_owned)
            .collect(),
    )
}

fn registration_mentions_traction(text: &str) -> bool {
    traction_registrations(text.as_bytes()).is_some_and(|names| !names.is_empty())
}

/// Strip JSONC comments and trailing commas while preserving quoted text.
fn json_without_comments(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut json = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match &bytes[i..] {
            [b'"', ..] => {
                let end = string_end(bytes, i);
                json.extend_from_slice(&bytes[i..end]);
                i = end;
            }
            [b'/', b'/', rest @ ..] => {
                let count = rest
                    .iter()
                    .position(|&byte| byte == b'\n')
                    .unwrap_or(rest.len());
                json.push(b' ');
                i += count + 2;
            }
            [b'/', b'*', rest @ ..] => {
                let count = rest.windows(2).position(|pair| pair == b"*/")?;
                json.push(b' ');
                i += count + 4;
            }
            [closing @ (b']' | b'}'), ..] => {
                if let Some(pos) = json.iter().rposition(|byte| !byte.is_ascii_whitespace())
                    && json[pos] == b','
                {
                    json.truncate(pos);
                }
                json.push(*closing);
                i += 1;
            }
            [byte, ..] => {
                json.push(*byte);
                i += 1;
            }
            [] => break,
        }
    }
    Some(json)
}

/// The index just past the string literal starting at `start` (a `"`).
fn string_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}
