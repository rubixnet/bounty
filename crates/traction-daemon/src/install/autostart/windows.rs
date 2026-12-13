//! Windows: values under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//! (the user's own hive: no admin rights, no UAC prompt; `HKLM` is never
//! touched).
//!
//! Marker: the value's own shape. Traction writes exactly one double-quoted
//! absolute path, so a `Traction Daemon` / `Traction Tray` value is Traction's
//! when its data is exactly one quoted path whose file name is
//! `traction-daemon.exe` / `traction-tray.exe`. This was chosen over a
//! separate marker value because it needs no extra registry state to drift
//! or leak, survives the binary moving (rerunning install rewrites it), and
//! anything the user edited (extra arguments, another program) fails the
//! check and is left alone.

// The format builders compile and are unit-tested on every OS; only the
// matching OS calls them.
#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(windows)]
use super::{AutostartInstall, AutostartReport, InstallError, Plan};
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;

/// The `HKCU` subkey Windows runs per-user login items from.
pub const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
pub const DAEMON_VALUE: &str = "Traction Daemon";
pub const TRAY_VALUE: &str = "Traction Tray";
pub const DAEMON_EXE: &str = "traction-daemon.exe";
pub const TRAY_EXE: &str = "traction-tray.exe";

/// The value data for a program: its absolute path in double quotes.
pub fn run_value(program: &Path) -> String {
    format!("\"{}\"", program.display())
}

/// Whether `data` is a value Traction would write for `exe_name`.
pub fn is_traction_value(data: &str, exe_name: &str) -> bool {
    let Some(path) = data.strip_prefix('"').and_then(|d| d.strip_suffix('"')) else {
        return false;
    };
    if path.contains('"') {
        return false;
    }
    let name = path.rsplit(['\\', '/']).next().unwrap_or("");
    name.eq_ignore_ascii_case(exe_name)
}

#[cfg(windows)]
pub(in crate::install) mod registry {
    use std::io;

    use windows_sys::Win32::Foundation::ERROR_UNSUPPORTED_TYPE;
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_NOEXPAND, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };

    const ERROR_FILE_NOT_FOUND: u32 = 2;
    const ERROR_PATH_NOT_FOUND: u32 = 3;

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum ValueState {
        Missing,
        Matching,
        Different,
    }

    /// Check an exact value without treating a differently typed value as absent.
    pub fn state(key: &str, name: &str, expected: &str) -> io::Result<ValueState> {
        match get(key, name) {
            Ok(None) => Ok(ValueState::Missing),
            Ok(Some(value)) if value == expected => Ok(ValueState::Matching),
            Ok(Some(_)) => Ok(ValueState::Different),
            Err(error) if error.raw_os_error() == Some(ERROR_UNSUPPORTED_TYPE as i32) => {
                Ok(ValueState::Different)
            }
            Err(error) => Err(error),
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// Windows may keep a Run value while disabling its startup approval.
    pub fn startup_disabled(name: &str) -> io::Result<bool> {
        let key =
            wide("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
        let name = wide(name);
        let mut value = [0u8; 12];
        let mut size = value.len() as u32;
        // SAFETY: the strings are NUL-terminated and the output fits `size`.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_BINARY,
                std::ptr::null_mut(),
                value.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match status {
            0 => Ok(matches!(value[0], 3 | 7)),
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(false),
            other => Err(io::Error::from_raw_os_error(other as i32)),
        }
    }

    /// The string value `name` under `HKCU\<key>`, or `None` if absent.
    pub fn get(key: &str, name: &str) -> io::Result<Option<String>> {
        let (key_w, name_w) = (wide(key), wide(name));
        let mut size = 0u32;
        // SAFETY: both strings are live and NUL-terminated; a null data
        // pointer asks only for the size.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key_w.as_ptr(),
                name_w.as_ptr(),
                RRF_RT_REG_SZ | RRF_NOEXPAND,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            )
        };
        match status {
            0 => {}
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return Ok(None),
            other => return Err(io::Error::from_raw_os_error(other as i32)),
        }
        let mut buffer = vec![0u16; size as usize / 2 + 1];
        let mut size = u32::try_from(buffer.len() * 2).map_err(io::Error::other)?;
        // SAFETY: `buffer` is writable for `size` bytes.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key_w.as_ptr(),
                name_w.as_ptr(),
                RRF_RT_REG_SZ | RRF_NOEXPAND,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let units = (size as usize / 2).min(buffer.len());
        let text = String::from_utf16_lossy(&buffer[..units]);
        Ok(Some(text.trim_end_matches('\0').to_owned()))
    }

    /// Sets the string value `name` under `HKCU\<key>` (creating the key).
    pub fn set(key: &str, name: &str, data: &str) -> io::Result<()> {
        let (key_w, name_w, data_w) = (wide(key), wide(name), wide(data));
        let bytes = u32::try_from(data_w.len() * 2).map_err(io::Error::other)?;
        // SAFETY: live NUL-terminated buffers; `bytes` includes the terminator.
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key_w.as_ptr(),
                name_w.as_ptr(),
                REG_SZ,
                data_w.as_ptr().cast(),
                bytes,
            )
        };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        Ok(())
    }

    /// Deletes the value `name` under `HKCU\<key>`.
    pub fn delete(key: &str, name: &str) -> io::Result<()> {
        let (key_w, name_w) = (wide(key), wide(name));
        // SAFETY: live NUL-terminated buffers.
        let status =
            unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key_w.as_ptr(), name_w.as_ptr()) };
        match status {
            0 | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
            other => Err(io::Error::from_raw_os_error(other as i32)),
        }
    }
}

#[cfg(windows)]
fn location(key: &str, name: &str) -> PathBuf {
    PathBuf::from(format!("HKCU\\{key}\\{name}"))
}

#[cfg(windows)]
pub fn install(
    cfg: &AutostartInstall,
    plan: &Plan,
    report: &mut AutostartReport,
) -> Result<(), InstallError> {
    let key = cfg.windows_run_key.as_str();
    let mut values = vec![(DAEMON_VALUE, DAEMON_EXE, run_value(&plan.daemon))];
    if let Some(tray) = &plan.tray {
        values.push((TRAY_VALUE, TRAY_EXE, run_value(tray)));
    }
    let write_error = |name: &str, error| InstallError::Write {
        path: location(key, name),
        error,
    };
    let mut current = Vec::new();
    for (name, exe, _) in &values {
        let existing = registry::get(key, name).map_err(|e| write_error(name, e))?;
        if existing
            .as_deref()
            .is_some_and(|data| !is_traction_value(data, exe))
        {
            return Err(InstallError::Foreign {
                path: location(key, name),
            });
        }
        current.push(existing);
    }
    for ((name, _, data), existing) in values.iter().zip(current) {
        let changed = existing.as_deref() != Some(data.as_str());
        if changed {
            registry::set(key, name, data).map_err(|e| write_error(name, e))?;
        }
        let state = if changed {
            "written"
        } else {
            "already up to date"
        };
        report
            .lines
            .push(format!("{state}: {}", location(key, name).display()));
    }
    Ok(())
}

#[cfg(windows)]
pub fn uninstall(cfg: &AutostartInstall, report: &mut AutostartReport) -> Result<(), InstallError> {
    let key = cfg.windows_run_key.as_str();
    for (name, exe) in [(DAEMON_VALUE, DAEMON_EXE), (TRAY_VALUE, TRAY_EXE)] {
        let write_error = |error| InstallError::Write {
            path: location(key, name),
            error,
        };
        match registry::get(key, name).map_err(write_error)? {
            None => {}
            Some(data) if is_traction_value(&data, exe) => {
                registry::delete(key, name).map_err(write_error)?;
                report
                    .lines
                    .push(format!("removed: {}", location(key, name).display()));
            }
            Some(_) => report.warnings.push(super::foreign_note(
                &location(key, name).display().to_string(),
            )),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_values_are_one_quoted_path() {
        let value = run_value(Path::new(
            "C:\\Program Files\\Traction\\traction-daemon.exe",
        ));
        assert_eq!(
            value,
            "\"C:\\Program Files\\Traction\\traction-daemon.exe\""
        );
        assert!(is_traction_value(&value, DAEMON_EXE));
        assert!(!is_traction_value(&value, TRAY_EXE));
    }

    #[test]
    fn edited_or_foreign_values_are_not_ours() {
        assert!(!is_traction_value("C:\\x\\traction-daemon.exe", DAEMON_EXE));
        assert!(!is_traction_value(
            "\"C:\\x\\traction-daemon.exe\" --flag",
            DAEMON_EXE
        ));
        assert!(!is_traction_value("\"C:\\x\\other.exe\"", DAEMON_EXE));
    }
}
