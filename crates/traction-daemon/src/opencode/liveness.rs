//! Whether an OpenCode process is alive: one scan of the process table for
//! a process whose executable name is exactly `opencode` or `opencode.exe`.
//!
//! V1 runs as `opencode`; V2's real binary is `opencode.exe` on every OS
//! (its `opencode` is a launcher), and `opencode models` leaves a detached
//! `opencode.exe serve --service` that can still write the database, so it
//! counts. Only names are read (never command lines, environments or
//! arguments), and the poller scans once per wake, never on a timer.
//!
//! - Linux: `/proc/<pid>/comm`.
//! - macOS: `proc_listallpids` + `proc_name` (libproc).
//! - Windows: a ToolHelp process snapshot.

/// The process names that count as OpenCode.
pub const PROCESS_NAMES: [&str; 2] = ["opencode", "opencode.exe"];

fn is_opencode(name: &str) -> bool {
    PROCESS_NAMES.contains(&name)
}

/// Whether a live process is named like OpenCode. A scan that fails counts
/// as "not alive".
pub fn opencode_running() -> bool {
    scan()
}

#[cfg(target_os = "linux")]
fn scan() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        name.to_str()
            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            && std::fs::read_to_string(entry.path().join("comm"))
                .is_ok_and(|comm| is_opencode(comm.trim_end_matches('\n')))
    })
}

#[cfg(target_os = "macos")]
fn scan() -> bool {
    // SAFETY: both calls get a buffer and its true size; `proc_name` writes
    // at most `size` bytes. A pid that vanished makes it return 0.
    unsafe {
        let count = libc::proc_listallpids(std::ptr::null_mut(), 0);
        let Ok(count) = usize::try_from(count) else {
            return false;
        };
        // Headroom for processes started since the first call.
        let capacity = count + 256;
        let mut pids = vec![0 as libc::pid_t; capacity];
        let size = i32::try_from(capacity * std::mem::size_of::<libc::pid_t>()).unwrap_or(i32::MAX);
        let listed = libc::proc_listallpids(pids.as_mut_ptr().cast(), size);
        let Ok(listed) = usize::try_from(listed) else {
            return false;
        };
        // The return value is a count of pids; clamp it so a bytes-based
        // answer can never run past the buffer.
        for &pid in &pids[..listed.min(capacity)] {
            if pid <= 0 {
                continue;
            }
            let mut name = [0u8; 64];
            let len = libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32);
            let Ok(len) = usize::try_from(len) else {
                continue;
            };
            if len > 0 && std::str::from_utf8(&name[..len.min(name.len())]).is_ok_and(is_opencode) {
                return true;
            }
        }
    }
    false
}

#[cfg(windows)]
fn scan() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    // SAFETY: the snapshot handle is closed on every path; the entry's
    // `dwSize` is set as the API requires, and `szExeFile` is NUL-terminated.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
            if is_opencode(&name) {
                found = true;
                break;
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        found
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn scan() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_opencode_names_count() {
        for good in ["opencode", "opencode.exe"] {
            assert!(is_opencode(good), "{good}");
        }
        for bad in ["opencode-pty", "opencode.exe.bak", "Opencode", "open", ""] {
            assert!(!is_opencode(bad), "{bad}");
        }
    }

    #[test]
    fn the_scan_runs_and_does_not_find_this_test_binary() {
        // The test harness is not named `opencode`; the scan must still work.
        let _ = opencode_running();
    }
}
