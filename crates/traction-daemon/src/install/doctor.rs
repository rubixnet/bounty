//! Inspect the locations and formats used by the per-user installers.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::autostart::{AutostartInstall, TRAY_FILE};
use super::opencode::{PLUGIN_FILE, PLUGIN_MARKER, PLUGIN_SOURCE, traction_registrations};
use super::release_receipt::{Kind, Receipt};
use crate::claude_code::hook::Hook;
use crate::config::{DEFAULT_HTTP_PORT, DaemonConfig};
use crate::doctor::read_file;
use crate::paths::{canonical_or_lexical, same};
use crate::token::{BusToken, TOKEN_FILE};

mod login;

#[derive(Clone, Copy)]
pub(crate) enum EntryState {
    Ready,
    AtNextLogin,
    Stopped,
    Optional,
    Missing,
    Disabled,
    Conflict,
    Unreadable,
}

#[derive(Clone, Copy)]
pub(crate) enum HarnessState {
    Ready,
    Absent,
    Missing,
    Invalid,
    Conflict,
    TokenMismatch,
}

impl HarnessState {
    pub(crate) fn expected(self) -> bool {
        !matches!(self, Self::Absent)
    }
}

pub(crate) struct InstallChecks {
    pub(crate) daemon: EntryState,
    pub(crate) tray: EntryState,
    pub(crate) claude: HarnessState,
    pub(crate) opencode: HarnessState,
    pub(crate) opencode_db: bool,
    pub(crate) codex: bool,
    pub(crate) receipt_unreadable: bool,
}

impl InstallChecks {
    pub(crate) fn read(config: &DaemonConfig, #[cfg(windows)] run_key: Option<&str>) -> Self {
        let mut receipt_unreadable = false;
        let receipts: Vec<_> = [
            Receipt::FILE,
            #[cfg(target_os = "macos")]
            Receipt::HOMEBREW_FILE,
        ]
        .into_iter()
        .filter_map(|file| {
            match read_file(&config.data_dir.join(file), 1024 * 1024)
                .map_err(|_| ())
                .and_then(|bytes| {
                    Receipt::from_bytes(&config.data_dir, file, bytes.as_deref()).map_err(|_| ())
                }) {
                Ok(receipt) => Some(receipt),
                Err(()) => {
                    receipt_unreadable = true;
                    None
                }
            }
        })
        .collect();
        let paths = |kind| {
            receipts
                .iter()
                .flat_map(|receipt| &receipt.entries)
                .filter(move |entry| entry.kind == kind)
                .map(|entry| entry.path.clone())
                .collect::<Vec<_>>()
        };
        let (daemon, tray) = match AutostartInstall::for_user() {
            Ok(login) => {
                #[cfg(windows)]
                let mut login = login;
                #[cfg(windows)]
                if let Some(key) = run_key {
                    login.windows_run_key = key.to_owned();
                }
                let tray_expected = paths(Kind::Binary)
                    .iter()
                    .any(|path| path.ends_with(TRAY_FILE))
                    || login::receipt_has_tray(&login, &receipts);
                login::inspect(&login, tray_expected)
            }
            Err(_) => (EntryState::Unreadable, EntryState::Unreadable),
        };
        let claude_paths = paths(Kind::ClaudeHooks);
        let dir = config.claude_config_dir.as_deref();
        let claude_expected =
            !claude_paths.is_empty() || dir.is_some_and(Path::exists) || on_path("claude");
        let mut claude_paths = claude_paths;
        if let Some(dir) = dir {
            add_unique(&mut claude_paths, dir.join("settings.json"));
        }
        let opencode_db = config.opencode_db.as_deref().is_some_and(Path::exists);
        let claude = claude_hooks(&claude_paths, claude_expected, config.http_port);
        let opencode = opencode_plugin(paths(Kind::OpenCodePlugin), opencode_db, config.http_port);
        Self {
            daemon,
            tray,
            claude: check_harness_token(config, claude),
            opencode: check_harness_token(config, opencode),
            opencode_db,
            codex: config.codex_home.as_deref().is_some_and(Path::exists)
                || std::env::var_os(crate::codex::CODEX_HOME_ENV)
                    .is_some_and(|dir| !dir.is_empty())
                || on_path("codex"),
            receipt_unreadable,
        }
    }
}

fn check_harness_token(config: &DaemonConfig, state: HarnessState) -> HarnessState {
    if !matches!(state, HarnessState::Ready) {
        return state;
    }
    // A freshly installed shell fragment applies on the next login. Check
    // a token already exported by this shell without requiring one.
    let Some(exported) = std::env::var_os("TRACTION_TOKEN") else {
        return state;
    };
    let matches = read_file(&config.data_dir.join(TOKEN_FILE), 1024)
        .ok()
        .flatten()
        .and_then(|bytes| BusToken::parse(&bytes))
        .is_some_and(|token| {
            exported
                .to_str()
                .is_some_and(|value| token.matches(value.as_bytes()))
        });
    if matches {
        state
    } else {
        HarnessState::TokenMismatch
    }
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths)
            .filter(|dir| dir.is_absolute())
            .any(|dir| {
                #[cfg(windows)]
                return ["exe", "cmd", "bat"]
                    .iter()
                    .any(|ext| dir.join(program).with_extension(ext).is_file());
                #[cfg(not(windows))]
                return executable(&dir.join(program));
            })
    })
}

pub(super) fn executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        metadata.is_file()
    })
}

fn add_unique(paths: &mut Vec<PathBuf>, path: PathBuf) {
    let path = canonical_or_lexical(&path);
    if !paths
        .iter()
        .any(|other| same(&canonical_or_lexical(other), &path))
    {
        paths.push(path);
    }
}

fn claude_hooks(paths: &[PathBuf], expected: bool, port: u16) -> HarnessState {
    use HarnessState::*;
    if !expected {
        return Absent;
    }
    for path in paths {
        let settings = match read_file(path, 1024 * 1024) {
            Ok(Some(bytes)) => serde_json::from_slice::<Value>(&bytes),
            Ok(None) => return Missing,
            Err(_) => return Invalid,
        };
        let Ok(settings) = settings else {
            return Invalid;
        };
        if !settings.is_object() || settings["disableAllHooks"] == true {
            return Invalid;
        }
        let Some(events) = settings["hooks"].as_object() else {
            return if settings["hooks"].is_null() {
                Missing
            } else {
                Invalid
            };
        };

        let mut found = std::collections::HashSet::new();
        for (event, groups) in events {
            for group in groups.as_array().into_iter().flatten() {
                for hook in group["hooks"].as_array().into_iter().flatten() {
                    let Some(url) = hook["url"]
                        .as_str()
                        .filter(|url| super::settings::is_traction_url(url))
                    else {
                        continue;
                    };
                    let Some(event) = Hook::from_name(event) else {
                        return Invalid;
                    };
                    if !found.insert(event) {
                        return Conflict;
                    }
                    let address = url
                        .strip_prefix("http://127.0.0.1:")
                        .or_else(|| url.strip_prefix("http://localhost:"));
                    let matcher = group["matcher"].as_str();
                    if address
                        .and_then(|address| address.split_once('/'))
                        .and_then(|(port, _)| port.parse().ok())
                        != Some(port)
                        || hook["type"] != "http"
                        || hook["timeout"] != 1
                        || hook["onFailure"] != "continue"
                        || hook["headers"]["Authorization"] != "Bearer $TRACTION_TOKEN"
                        || !hook["allowedEnvVars"]
                            .as_array()
                            .is_some_and(|vars| vars.iter().any(|var| var == "TRACTION_TOKEN"))
                        || !(matcher == Some("*")
                            || (!event.is_tool_hook() && matcher.is_none_or(str::is_empty)))
                    {
                        return Invalid;
                    }
                }
            }
        }
        if found.len() != Hook::ALL.len() {
            return Missing;
        }
    }
    if paths.is_empty() { Missing } else { Ready }
}

fn opencode_plugin(expected_paths: Vec<PathBuf>, db_exists: bool, port: u16) -> HarnessState {
    use HarnessState::*;
    let install = super::opencode::OpenCodeInstall::for_user().ok();
    let project = std::env::current_dir().ok();
    let mut configs = Vec::new();
    let mut plugins = Vec::new();
    let mut expected = expected_paths.clone();
    if let Some(config) = &install {
        add_unique(&mut configs, config.config_dir.clone());
        add_unique(&mut expected, config.plugins_dir().join(PLUGIN_FILE));
    }
    if let Some(project) = project {
        add_unique(&mut configs, project.join(".opencode"));
        for name in ["opencode.json", "opencode.jsonc"] {
            add_unique(&mut plugins, project.join(name));
        }
    }
    for config in &configs {
        for name in ["opencode.json", "opencode.jsonc"] {
            add_unique(&mut plugins, config.join(name));
        }
        for name in ["plugin", "plugins"] {
            let dir = config.join(name);
            if let Ok(entries) = fs::read_dir(&dir) {
                for entry in entries.take(1024).flatten() {
                    let path = entry.path();
                    if matches!(
                        path.extension().and_then(|ext| ext.to_str()),
                        Some("js" | "ts")
                    ) {
                        add_unique(&mut expected, path);
                    }
                }
            }
        }
    }
    let mut registrations = 0;
    for path in plugins {
        let bytes = match read_file(&path, 256 * 1024) {
            Ok(Some(bytes)) => bytes,
            Err(_) if db_exists || !expected_paths.is_empty() => return Invalid,
            Ok(None) | Err(_) => continue,
        };
        let Some(specs) = traction_registrations(&bytes) else {
            return Invalid;
        };
        for spec in specs {
            if spec.starts_with("file:") || spec.starts_with('.') || Path::new(&spec).is_absolute()
            {
                let Some(file) = local_plugin_path(&path, &spec) else {
                    return Invalid;
                };
                match read_file(&file, 256 * 1024) {
                    Ok(None) => return Missing,
                    Ok(Some(bytes)) if bytes == PLUGIN_SOURCE.as_bytes() => {}
                    _ => return Invalid,
                }
            }
            registrations += 1;
        }
    }
    for path in expected {
        let documented = path.ends_with(PLUGIN_FILE)
            || expected_paths
                .iter()
                .any(|expected| same(&canonical_or_lexical(expected), &path));
        match read_file(&path, 256 * 1024) {
            Ok(Some(bytes)) if bytes == PLUGIN_SOURCE.as_bytes() => registrations += 1,
            Ok(Some(bytes))
                if String::from_utf8_lossy(&bytes)
                    .lines()
                    .next()
                    .is_some_and(|line| line.contains(PLUGIN_MARKER)) =>
            {
                return Invalid;
            }
            Ok(Some(_)) | Err(_) if documented => return Invalid,
            Ok(_) | Err(_) => {}
        }
    }
    if registrations > 1 {
        return Conflict;
    }
    if registrations == 1 {
        let plugin_port = std::env::var("TRACTION_PORT")
            .ok()
            .map_or(Some(DEFAULT_HTTP_PORT), |value| value.parse().ok());
        return if plugin_port == Some(port) {
            Ready
        } else {
            Invalid
        };
    }
    if db_exists
        || !expected_paths.is_empty()
        || on_path("opencode")
        || install.is_some_and(|install| install.config_dir.exists())
    {
        Missing
    } else {
        Absent
    }
}

fn local_plugin_path(config: &Path, spec: &str) -> Option<PathBuf> {
    let path = if let Some(uri_path) = spec.strip_prefix("file://") {
        if !uri_path.starts_with('/') || uri_path.starts_with("//") {
            return None;
        }
        let mut path = Vec::new();
        let mut bytes = uri_path.bytes();
        while let Some(byte) = bytes.next() {
            if byte == b'%' {
                let digits = [bytes.next()?, bytes.next()?];
                path.push(u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()?);
            } else {
                path.push(byte);
            }
        }
        let path = String::from_utf8(path).ok()?;
        #[cfg(windows)]
        let path = path.strip_prefix('/')?.to_owned();
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return None;
        }
        path
    } else {
        PathBuf::from(spec)
    };
    Some(config.parent()?.join(path))
}
