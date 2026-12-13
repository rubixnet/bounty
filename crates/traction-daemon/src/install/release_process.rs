//! Identify processes by the installed executable, never by their name alone.

use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::DaemonConfig;
use crate::lock::{InstanceLock, LockError};

const EXIT_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) fn lock_daemon(data: &Path) -> Result<InstanceLock, String> {
    let deadline = Instant::now() + EXIT_TIMEOUT;
    loop {
        match InstanceLock::acquire(data) {
            Ok(lock) => return Ok(lock),
            Err(LockError::AlreadyRunning) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(LockError::AlreadyRunning) => return Err("the daemon still holds its lock".into()),
            Err(LockError::Io(error)) => {
                return Err(format!("cannot check the daemon lock: {error}"));
            }
        }
    }
}

pub(super) fn stop(
    config: &DaemonConfig,
    daemon: &Path,
    tray: &Path,
    discard_trial: bool,
) -> Result<(), String> {
    stop_daemon(config, daemon, discard_trial, false)?;
    stop_tray(tray)
}

pub(super) fn stop_for_uninstall(config: &DaemonConfig, daemon: &Path) -> Result<(), String> {
    stop_daemon(config, daemon, false, true)
}

fn stop_daemon(
    config: &DaemonConfig,
    daemon: &Path,
    discard_trial: bool,
    require_flush_receipt: bool,
) -> Result<(), String> {
    let processes =
        matching(daemon).map_err(|error| format!("cannot inspect the daemon: {error}"))?;
    if require_flush_receipt && processes.len() > 1 {
        return Err("multiple daemons are using this executable; stop the other instances gracefully before uninstalling".into());
    }
    for process in processes {
        if discard_trial {
            process
                .terminate(true)
                .map_err(|error| format!("cannot stop the trial daemon: {error}"))?;
            process.wait(false)?;
            continue;
        }
        let nonce = super::release_upgrade::nonce()?;
        let request = super::release_upgrade::stop_request(process.pid());
        let receipt = config
            .data_dir
            .join(super::release_upgrade::stop_receipt(process.pid()));
        crate::fsutil::write_owner_only(&config.data_dir, &request, nonce.as_bytes())
            .map_err(|error| format!("cannot authorize a graceful shutdown: {error}"))?;
        let requested = crate::pause_client::request_release_stop(config, &nonce);
        if !requested {
            let _ = std::fs::remove_file(config.data_dir.join(&request));
            if require_flush_receipt {
                return Err("cannot authenticate the installed daemon for this data directory and port; stop it gracefully before retrying".into());
            }
            #[cfg(unix)]
            {
                if !crate::pause_client::release_install_ready(config) {
                    return Err(
                        "cannot authenticate the installed daemon for this data directory".into(),
                    );
                }
                process
                    .terminate(false)
                    .map_err(|error| format!("cannot signal the installed daemon: {error}"))?;
            }
            #[cfg(windows)]
            return Err("the installed daemon does not support authenticated shutdown; shut it down gracefully before retrying".into());
        }
        let result = process.wait(true);
        let _ = std::fs::remove_file(config.data_dir.join(request));
        result?;
        if requested {
            if !std::fs::read(&receipt).is_ok_and(|bytes| bytes == nonce.as_bytes()) {
                return Err("the installed daemon did not confirm its writer flushed".into());
            }
            std::fs::remove_file(receipt).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

pub(super) fn stop_tray(tray: &Path) -> Result<(), String> {
    for process in
        matching(tray).map_err(|error| format!("cannot inspect the Tray Helper: {error}"))?
    {
        process
            .terminate(true)
            .map_err(|error| format!("cannot stop the Tray Helper: {error}"))?;
        process.wait(false)?;
    }
    Ok(())
}

pub(super) fn running(program: &Path) -> Result<bool, String> {
    matching(program)
        .map(|processes| !processes.is_empty())
        .map_err(|e| e.to_string())
}

fn matching(program: &Path) -> io::Result<Vec<Process>> {
    let target = match program.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    Ok(processes()?
        .into_iter()
        .filter(|process| process.pid() != std::process::id())
        .filter(|process| {
            process
                .path()
                .and_then(|path| path.canonicalize().ok())
                .as_ref()
                == Some(&target)
        })
        .collect())
}

#[cfg(unix)]
struct Process(libc::pid_t);

#[cfg(unix)]
impl Process {
    fn pid(&self) -> u32 {
        self.0 as u32
    }

    fn terminate(&self, force: bool) -> io::Result<()> {
        // SAFETY: the process table provided a positive PID matched to our executable.
        if unsafe { libc::kill(self.0, if force { libc::SIGKILL } else { libc::SIGTERM }) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            Ok(())
        } else {
            Err(error)
        }
    }

    fn wait(&self, _check_exit: bool) -> Result<(), String> {
        let deadline = Instant::now() + EXIT_TIMEOUT;
        while self.path().is_some() {
            if Instant::now() >= deadline {
                return Err("the installed process did not exit".into());
            }
            thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn path(&self) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{}/exe", self.0)).ok()
    }

    #[cfg(target_os = "macos")]
    fn path(&self) -> Option<PathBuf> {
        use std::os::unix::ffi::OsStrExt;
        let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: libproc receives a writable buffer of the given length.
        let len =
            unsafe { libc::proc_pidpath(self.0, path.as_mut_ptr().cast(), path.len() as u32) };
        (len > 0).then(|| {
            let end = path
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(path.len());
            PathBuf::from(std::ffi::OsStr::from_bytes(&path[..end]))
        })
    }
}

#[cfg(target_os = "linux")]
fn processes() -> io::Result<Vec<Process>> {
    Ok(std::fs::read_dir("/proc")?
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .filter(|pid| *pid > 0)
        .map(Process)
        .collect())
}

#[cfg(target_os = "macos")]
fn processes() -> io::Result<Vec<Process>> {
    // SAFETY: the first call sizes the snapshot and the second receives a writable PID array.
    unsafe {
        let count = libc::proc_listallpids(std::ptr::null_mut(), 0);
        if count <= 0 {
            return Err(io::Error::last_os_error());
        }
        let mut pids = vec![0; count as usize + 256];
        let listed = libc::proc_listallpids(
            pids.as_mut_ptr().cast(),
            (pids.len() * size_of::<libc::pid_t>()) as i32,
        );
        if listed <= 0 {
            return Err(io::Error::last_os_error());
        }
        pids.truncate(listed as usize);
        Ok(pids
            .into_iter()
            .filter(|pid| *pid > 0)
            .map(Process)
            .collect())
    }
}

#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
#[cfg(windows)]
use windows::{
    Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, WAIT_OBJECT_0},
    Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
    Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
    },
};
#[cfg(windows)]
use windows_sys as windows;

#[cfg(windows)]
struct Process(u32, OwnedHandle);

#[cfg(windows)]
impl Process {
    fn pid(&self) -> u32 {
        self.0
    }

    fn path(&self) -> Option<PathBuf> {
        use std::os::windows::ffi::OsStringExt;
        let mut path = [0u16; 32768];
        let mut len = path.len() as u32;
        // SAFETY: the handle is live and the buffer is writable for len UTF-16 units.
        let ok = unsafe {
            QueryFullProcessImageNameW(self.1.as_raw_handle(), 0, path.as_mut_ptr(), &mut len)
        };
        (ok != 0).then(|| PathBuf::from(std::ffi::OsString::from_wide(&path[..len as usize])))
    }

    fn terminate(&self, _force: bool) -> io::Result<()> {
        // SAFETY: the handle pins the exact process matched to the installed path.
        let ok = unsafe { TerminateProcess(self.1.as_raw_handle(), 1) };
        if ok != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn wait(&self, check_exit: bool) -> Result<(), String> {
        // SAFETY: the handle remains open until the wait and exit-status check finish.
        unsafe {
            if WaitForSingleObject(self.1.as_raw_handle(), EXIT_TIMEOUT.as_millis() as u32)
                != WAIT_OBJECT_0
            {
                return Err("the installed process did not exit".into());
            }
            let mut code = 0;
            if check_exit
                && (GetExitCodeProcess(self.1.as_raw_handle(), &mut code) == 0 || code != 0)
            {
                return Err("the installed daemon reported a failed shutdown".into());
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
fn processes() -> io::Result<Vec<Process>> {
    // SAFETY: ToolHelp writes one initialized, sized entry on each call.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut results = Vec::new();
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            let pid = entry.th32ProcessID;
            if pid != std::process::id() {
                let handle = OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
                    0,
                    pid,
                );
                if !handle.is_null() {
                    results.push(Process(pid, OwnedHandle::from_raw_handle(handle)));
                }
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        Ok(results)
    }
}
