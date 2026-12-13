use std::path::{Path, PathBuf};

use super::{EntryState, executable};
use crate::install::autostart::AutostartInstall;
#[cfg(windows)]
use crate::install::autostart::TRAY_FILE;
use crate::install::release_receipt::{Kind, Receipt};
use crate::paths::{canonical_or_lexical, same};

fn same_file(left: &Path, right: &Path) -> bool {
    same(&canonical_or_lexical(left), &canonical_or_lexical(right))
}

fn daemon_program(cfg: &AutostartInstall, program: &Path) -> bool {
    let compatible = cfg.daemon_program.with_file_name(if cfg!(windows) {
        "traction-daemon.exe"
    } else {
        "traction-daemon"
    });
    let public = cfg.daemon_program.with_file_name(if cfg!(windows) {
        "traction.exe"
    } else {
        "traction"
    });
    executable(program)
        && [cfg.daemon_program.as_path(), &compatible, &public]
            .into_iter()
            .any(|expected| same_file(program, expected))
}

fn tray_runtime(program: &Path, graphical: bool) -> EntryState {
    if !executable(program) {
        return EntryState::Missing;
    }
    match crate::install::release_process::running(program) {
        Ok(true) => EntryState::Ready,
        Ok(false) if graphical => EntryState::Stopped,
        Ok(false) => EntryState::AtNextLogin,
        Err(_) => EntryState::Unreadable,
    }
}

fn absent_tray(expected: bool) -> EntryState {
    if expected {
        EntryState::Missing
    } else {
        EntryState::Optional
    }
}

pub(super) fn receipt_has_tray(cfg: &AutostartInstall, receipts: &[Receipt]) -> bool {
    #[cfg(target_os = "linux")]
    let path = cfg
        .config_home
        .join("autostart")
        .join(platform::DESKTOP_NAME);
    #[cfg(target_os = "macos")]
    let path = cfg
        .launch_agents_dir
        .join(format!("{}.plist", platform::TRAY_LABEL));
    #[cfg(windows)]
    let path = PathBuf::from(format!(
        "HKCU\\{}\\{}",
        cfg.windows_run_key,
        platform::TRAY_VALUE
    ));

    #[cfg(windows)]
    let kind = Kind::LoginValue;
    #[cfg(not(windows))]
    let kind = Kind::LoginFile;
    receipts
        .iter()
        .flat_map(|receipt| &receipt.entries)
        .any(|entry| entry.kind == kind && same_file(&entry.path, &path))
}

#[cfg(target_os = "linux")]
use crate::install::autostart::linux as platform;
#[cfg(target_os = "macos")]
use crate::install::autostart::macos as platform;
#[cfg(windows)]
use crate::install::autostart::windows as platform;

#[cfg(target_os = "linux")]
pub(super) fn inspect(cfg: &AutostartInstall, tray_expected: bool) -> (EntryState, EntryState) {
    use std::fs;
    use std::io;

    let unit = cfg
        .config_home
        .join("systemd/user")
        .join(platform::UNIT_NAME);
    let wants = unit
        .with_file_name("default.target.wants")
        .join(platform::UNIT_NAME);
    let desktop = cfg
        .config_home
        .join("autostart")
        .join(platform::DESKTOP_NAME);
    let daemon = match read_entry(&unit) {
        Ok(None) => EntryState::Missing,
        Ok(Some(content))
            if content
                .lines()
                .any(|line| line.starts_with(platform::UNIT_MARKER))
                && single_value(&content, "ExecStart=")
                    .and_then(decode_systemd)
                    .is_some_and(|program| daemon_program(cfg, &program))
                && single_value(&content, "WantedBy=") == Some("default.target") =>
        {
            match fs::read_link(&wants) {
                Ok(target)
                    if same_file(
                        &wants.parent().expect("wants has a parent").join(&target),
                        &unit,
                    ) =>
                {
                    EntryState::Ready
                }
                Ok(_) => EntryState::Conflict,
                Err(error) if error.kind() == io::ErrorKind::NotFound => EntryState::Disabled,
                Err(error) if error.kind() == io::ErrorKind::InvalidInput => EntryState::Conflict,
                Err(_) => EntryState::Unreadable,
            }
        }
        Ok(Some(_)) => EntryState::Conflict,
        Err(_) => EntryState::Unreadable,
    };
    let tray = match read_entry(&desktop) {
        Ok(None) => absent_tray(tray_expected),
        Ok(Some(content))
            if content
                .lines()
                .any(|line| line.trim() == platform::DESKTOP_MARKER) =>
        {
            if content.lines().any(|line| {
                matches!(
                    line.trim(),
                    "Hidden=true" | "X-GNOME-Autostart-enabled=false"
                )
            }) {
                EntryState::Disabled
            } else if let Some(program) = single_value(&content, "Exec=").and_then(decode_desktop) {
                let graphical = ["DISPLAY", "WAYLAND_DISPLAY"]
                    .iter()
                    .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
                tray_runtime(&program, graphical)
            } else {
                EntryState::Conflict
            }
        }
        Ok(Some(_)) => EntryState::Conflict,
        Err(_) => EntryState::Unreadable,
    };
    (daemon, tray)
}

#[cfg(target_os = "linux")]
fn read_entry(path: &Path) -> std::io::Result<Option<String>> {
    crate::doctor::read_file(path, 64 * 1024)?
        .map(|bytes| String::from_utf8(bytes).map_err(std::io::Error::other))
        .transpose()
}

#[cfg(target_os = "linux")]
fn single_value<'a>(content: &'a str, key: &str) -> Option<&'a str> {
    let mut values = content
        .lines()
        .filter_map(|line| line.trim().strip_prefix(key));
    let value = values.next()?;
    values.next().is_none().then_some(value)
}

/// Decode just the one-program commands the installer generates. Verify the
/// round-trip so shell fragments, flags and desktop field codes are refused.
#[cfg(target_os = "linux")]
fn decode_systemd(command: &str) -> Option<PathBuf> {
    let text = unquote(command)?.replace("%%", "%").replace("$$", "$");
    (Path::new(&text).is_absolute() && platform::exec_start(&text) == command)
        .then(|| PathBuf::from(text))
}

#[cfg(target_os = "linux")]
fn decode_desktop(command: &str) -> Option<PathBuf> {
    let text = unquote(&command.replace("\\\\", "\\"))?.replace("%%", "%");
    (Path::new(&text).is_absolute() && platform::desktop_exec(&text) == command)
        .then(|| PathBuf::from(text))
}

#[cfg(target_os = "linux")]
fn unquote(command: &str) -> Option<String> {
    let Some(quoted) = command.strip_prefix('"') else {
        return Some(command.to_owned());
    };
    let mut chars = quoted.strip_suffix('"')?.chars();
    let mut result = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => result.push(chars.next()?),
            '"' => return None,
            ch => result.push(ch),
        }
    }
    Some(result)
}

#[cfg(target_os = "macos")]
pub(super) fn inspect(cfg: &AutostartInstall, tray_expected: bool) -> (EntryState, EntryState) {
    let daemon_path = cfg
        .launch_agents_dir
        .join(format!("{}.plist", platform::DAEMON_LABEL));
    let tray_path = cfg
        .launch_agents_dir
        .join(format!("{}.plist", platform::TRAY_LABEL));
    // SAFETY: getuid does not take pointers or change the process.
    let domain = format!("gui/{}", unsafe { libc::getuid() });
    let disabled = if daemon_path.is_file() || tray_path.is_file() {
        command_output(
            "/bin/launchctl",
            &["print-disabled".as_ref(), domain.as_ref()],
        )
    } else {
        None
    };
    let disabled = disabled
        .as_deref()
        .and_then(|bytes| std::str::from_utf8(bytes).ok());
    let agent = |path: &Path, label, tray| {
        let program = match agent_program(path, label) {
            Ok(Some(program)) => program,
            Ok(None) if tray => return absent_tray(tray_expected),
            Ok(None) => return EntryState::Missing,
            Err(state) => return state,
        };
        if disabled.is_some_and(|text| is_disabled(text, label)) {
            return EntryState::Disabled;
        }
        if disabled.is_some() {
            let service = format!("{domain}/{label}");
            let output = command_output("/bin/launchctl", &["print".as_ref(), service.as_ref()]);
            if output
                .as_deref()
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .and_then(|text| {
                    text.lines()
                        .find_map(|line| line.trim().strip_prefix("path = "))
                })
                .is_some_and(|actual| !same_file(Path::new(actual), path))
            {
                return EntryState::Conflict;
            }
        }
        if tray {
            tray_runtime(&program, disabled.is_some())
        } else if daemon_program(cfg, &program) {
            EntryState::Ready
        } else {
            EntryState::Conflict
        }
    };
    (
        agent(&daemon_path, platform::DAEMON_LABEL, false),
        agent(&tray_path, platform::TRAY_LABEL, true),
    )
}

#[cfg(target_os = "macos")]
fn is_disabled(text: &str, label: &str) -> bool {
    text.lines()
        .filter_map(|line| line.split_once("=>"))
        .any(|(name, value)| {
            name.trim().trim_matches('"') == label && matches!(value.trim(), "disabled" | "true")
        })
}

#[cfg(target_os = "macos")]
fn agent_program(path: &Path, label: &str) -> Result<Option<PathBuf>, EntryState> {
    let path = match std::fs::canonicalize(path) {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(EntryState::Unreadable),
    };
    if crate::doctor::read_file(&path, 64 * 1024)
        .map_err(|_| EntryState::Unreadable)?
        .is_none()
    {
        return Ok(None);
    }
    let raw = command_output(
        "/usr/bin/plutil",
        &[
            "-convert".as_ref(),
            "json".as_ref(),
            "-o".as_ref(),
            "-".as_ref(),
            "--".as_ref(),
            path.as_os_str(),
        ],
    )
    .ok_or(EntryState::Conflict)?;
    let settings: serde_json::Value =
        serde_json::from_slice(&raw).map_err(|_| EntryState::Conflict)?;
    if settings["Label"] != label
        || settings[platform::MARKER] != true
        || settings["RunAtLoad"] != true
    {
        return Err(EntryState::Conflict);
    }
    if settings["Disabled"] == true {
        return Err(EntryState::Disabled);
    }
    let Some([program]) = settings["ProgramArguments"].as_array().map(Vec::as_slice) else {
        return Err(EntryState::Conflict);
    };
    let program = program
        .as_str()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or(EntryState::Conflict)?;
    if !settings["Program"].is_null()
        && settings["Program"]
            .as_str()
            .is_none_or(|path| !same_file(Path::new(path), &program))
    {
        return Err(EntryState::Conflict);
    }
    Ok(Some(program))
}

/// Run only native read-only login inspection commands. Their output stays
/// private. If a command fills the pipe or stalls, kill it at the deadline.
#[cfg(target_os = "macos")]
fn command_output(tool: &str, args: &[&std::ffi::OsStr]) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let mut child = Command::new(tool)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_millis(350);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                let mut bytes = Vec::new();
                child
                    .stdout
                    .take()?
                    .take(64 * 1024)
                    .read_to_end(&mut bytes)
                    .ok()?;
                return Some(bytes);
            }
            Ok(Some(_)) => return None,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(windows)]
pub(super) fn inspect(cfg: &AutostartInstall, tray_expected: bool) -> (EntryState, EntryState) {
    let entry = |name, tray| {
        let key = &cfg.windows_run_key;
        let data = match platform::registry::get(key, name) {
            Ok(Some(data)) => data,
            Ok(None) if tray => return absent_tray(tray_expected),
            Ok(None) => return EntryState::Missing,
            Err(error)
                if error.raw_os_error()
                    == Some(windows_sys::Win32::Foundation::ERROR_UNSUPPORTED_TYPE as i32) =>
            {
                return EntryState::Conflict;
            }
            Err(_) => return EntryState::Unreadable,
        };
        let executable = if tray {
            TRAY_FILE
        } else {
            platform::DAEMON_EXE
        };
        let valid = platform::is_traction_value(&data, executable)
            || (!tray && platform::is_traction_value(&data, "traction.exe"));
        let program = Path::new(data.trim_matches('"'));
        if !valid || !program.is_absolute() || (!tray && !daemon_program(cfg, program)) {
            return EntryState::Conflict;
        }
        if key == platform::RUN_KEY {
            match platform::registry::startup_disabled(name) {
                Ok(true) => return EntryState::Disabled,
                Ok(false) => {}
                Err(_) => return EntryState::Unreadable,
            }
        }
        if tray {
            use windows_sys::Win32::UI::WindowsAndMessaging::GetShellWindow;
            // SAFETY: this only queries the current desktop and takes no pointers.
            let graphical = !unsafe { GetShellWindow() }.is_null();
            tray_runtime(program, graphical)
        } else {
            EntryState::Ready
        }
    };
    (
        entry(platform::DAEMON_VALUE, false),
        entry(platform::TRAY_VALUE, true),
    )
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn login_commands_round_trip_installer_paths() {
        for path in ["/app", "/my app/a%$b", "/my app/a\\\"b'cd", "/my `app`/a"] {
            assert_eq!(
                decode_systemd(&platform::exec_start(path)),
                Some(PathBuf::from(path))
            );
            assert_eq!(
                decode_desktop(&platform::desktop_exec(path)),
                Some(PathBuf::from(path))
            );
        }
        assert!(decode_systemd("/app --flag").is_none());
        assert!(decode_desktop("\"/app\" --flag").is_none());
    }
}
