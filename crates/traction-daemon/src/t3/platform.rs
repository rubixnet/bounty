use super::Process;

#[cfg(target_os = "linux")]
mod native {
    use super::Process;
    use std::fs;
    use std::os::unix::fs::MetadataExt;
    use std::sync::OnceLock;

    pub(in crate::t3) struct Processes {
        boot_us: u64,
        ticks_per_second: u64,
    }

    impl Processes {
        pub(in crate::t3) fn new() -> Option<Self> {
            static BOOT_US: OnceLock<Option<u64>> = OnceLock::new();
            let boot_us = (*BOOT_US.get_or_init(|| {
                fs::read_to_string("/proc/stat")
                    .ok()?
                    .lines()
                    .find_map(|line| line.strip_prefix("btime "))?
                    .parse::<u64>()
                    .ok()?
                    .checked_mul(1_000_000)
            }))?;
            // SAFETY: sysconf takes a constant selector.
            let ticks_per_second = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
                .ok()
                .filter(|n| *n != 0)?;
            Some(Self {
                boot_us,
                ticks_per_second,
            })
        }

        pub(in crate::t3) fn read(&self, pid: u32) -> Option<Process> {
            let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            // The comm field can contain whitespace and closing parentheses.
            let (_, rest) = stat.split_once('(')?;
            let (name, fields) = rest.rsplit_once(") ")?;
            let mut fields = fields.split_ascii_whitespace();
            if matches!(fields.next()?, "Z" | "X") {
                return None;
            }
            let parent = fields.next()?.parse().ok()?;
            let ticks = fields.nth(17)?.parse::<u64>().ok()?;
            let born = self.boot_us + ticks.checked_mul(1_000_000)? / self.ticks_per_second;
            Some(Process {
                pid,
                parent,
                born,
                name: name.to_owned(),
            })
        }

        pub(in crate::t3) fn born_before(&self, child: &Process, ms: u64) -> bool {
            // /proc/stat btime is rounded down to a second, and the start
            // tick is rounded down too. Use the latest possible birth.
            child.born + 1_000_000 + 1_000_000_u64.div_ceil(self.ticks_per_second)
                < ms.saturating_mul(1_000)
        }

        pub(in crate::t3) fn pids(&self) -> Option<impl Iterator<Item = u32>> {
            Some(
                fs::read_dir("/proc")
                    .ok()?
                    .flatten()
                    .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok()),
            )
        }
    }

    pub(in crate::t3) fn writes_file(pid: u32, file: (u64, u64)) -> bool {
        let Ok(fds) = fs::read_dir(format!("/proc/{pid}/fd")) else {
            return false;
        };
        fds.flatten().any(|entry| {
            // Skip unrelated descriptors before resolving their metadata.
            // In particular, the Harness's SQLite files are never targets.
            if !fs::read_link(entry.path()).is_ok_and(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "jsonl")
            }) {
                return false;
            }
            let matches = fs::metadata(entry.path())
                .is_ok_and(|meta| meta.is_file() && (meta.dev(), meta.ino()) == file);
            if !matches {
                return false;
            }
            let info = format!("/proc/{pid}/fdinfo/{}", entry.file_name().to_string_lossy());
            fs::read_to_string(info).is_ok_and(|info| {
                info.lines()
                    .find_map(|line| line.strip_prefix("flags:"))
                    .and_then(|flags| u32::from_str_radix(flags.trim(), 8).ok())
                    .is_some_and(|flags| matches!(flags & 3, 1 | 2))
            }) && fs::metadata(entry.path()).is_ok_and(|meta| (meta.dev(), meta.ino()) == file)
        })
    }
}

#[cfg(target_os = "macos")]
mod native {
    use super::Process;
    use std::ffi::CStr;
    use std::mem::{size_of, zeroed};
    use std::ptr::null_mut;

    pub(in crate::t3) struct Processes;

    impl Processes {
        pub(in crate::t3) fn new() -> Option<Self> {
            Some(Self)
        }

        pub(in crate::t3) fn read(&self, pid: u32) -> Option<Process> {
            // SAFETY: libproc receives a correctly sized proc_bsdinfo and
            // the return size is checked before any result is used.
            unsafe {
                let mut info: libc::proc_bsdinfo = zeroed();
                let size = size_of::<libc::proc_bsdinfo>() as i32;
                let read = libc::proc_pidinfo(
                    pid.try_into().ok()?,
                    libc::PROC_PIDTBSDINFO,
                    0,
                    (&mut info as *mut libc::proc_bsdinfo).cast(),
                    size,
                );
                if read != size || info.pbi_pid != pid || info.pbi_status == libc::SZOMB {
                    return None;
                }
                let name = CStr::from_bytes_until_nul(&info.pbi_name.map(|byte| byte as u8))
                    .ok()?
                    .to_str()
                    .ok()?
                    .to_owned();
                let born = info.pbi_start_tvsec.checked_mul(1_000_000)? + info.pbi_start_tvusec;
                (born != 0).then_some(Process {
                    pid,
                    parent: info.pbi_ppid,
                    born,
                    name,
                })
            }
        }

        pub(in crate::t3) fn born_before(&self, child: &Process, ms: u64) -> bool {
            child.born < ms.saturating_mul(1_000)
        }

        pub(in crate::t3) fn pids(&self) -> Option<impl Iterator<Item = u32>> {
            // SAFETY: libproc receives a buffer of its declared capacity.
            unsafe {
                let count = usize::try_from(libc::proc_listallpids(null_mut(), 0)).ok()?;
                let mut pids = vec![0i32; count + 256];
                let bytes = (pids.len() * size_of::<i32>()).try_into().ok()?;
                let listed =
                    usize::try_from(libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes))
                        .ok()?;
                pids.truncate(listed);
                Some(
                    pids.into_iter()
                        .filter_map(|p| u32::try_from(p).ok())
                        .filter(|p| *p > 0),
                )
            }
        }
    }

    // XNU's proc_fileinfo and vnode_fdinfo (sys/proc_info.h). This flavor
    // returns vnode metadata without the path or contents of the descriptor.
    #[repr(C)]
    struct FileInfo {
        open_flags: u32,
        status: u32,
        offset: libc::off_t,
        file_type: i32,
        guard_flags: u32,
    }

    #[repr(C)]
    struct VnodeFdInfo {
        file: FileInfo,
        vnode: libc::vnode_info,
    }

    pub(in crate::t3) fn writes_file(pid: u32, file: (u64, u64)) -> bool {
        const PROC_PIDFDVNODEINFO: i32 = 1;
        const FWRITE: u32 = 2;
        let Ok(pid) = i32::try_from(pid) else {
            return false;
        };
        // SAFETY: both buffers have the size given to libproc. Only whole
        // descriptors and complete vnode records are examined.
        unsafe {
            let needed = libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, null_mut(), 0);
            if !(1..=131_072).contains(&needed) {
                return false;
            }
            let mut fds = Vec::<libc::proc_fdinfo>::with_capacity(
                (needed as usize).div_ceil(size_of::<libc::proc_fdinfo>()) + 16,
            );
            let bytes = (fds.capacity() * size_of::<libc::proc_fdinfo>()) as i32;
            let read = libc::proc_pidinfo(
                pid,
                libc::PROC_PIDLISTFDS,
                0,
                fds.as_mut_ptr().cast(),
                bytes,
            );
            if read <= 0 || read >= bytes {
                return false;
            }
            fds.set_len(read as usize / size_of::<libc::proc_fdinfo>());
            fds.iter().any(|fd| {
                if fd.proc_fdtype != libc::PROX_FDTYPE_VNODE as u32 {
                    return false;
                }
                let mut info: VnodeFdInfo = zeroed();
                let size = size_of::<VnodeFdInfo>() as i32;
                libc::proc_pidfdinfo(
                    pid,
                    fd.proc_fd,
                    PROC_PIDFDVNODEINFO,
                    (&mut info as *mut VnodeFdInfo).cast(),
                    size,
                ) == size
                    && info.file.open_flags & FWRITE != 0
                    && (
                        u64::from(info.vnode.vi_stat.vst_dev),
                        info.vnode.vi_stat.vst_ino,
                    ) == file
            })
        }
    }
}

#[cfg(windows)]
mod native {
    use super::Process;
    use std::collections::HashMap;
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    pub(in crate::t3) struct Processes {
        snapshot_ms: u64,
        parents: HashMap<u32, (u32, String)>,
    }

    impl Processes {
        pub(in crate::t3) fn new() -> Option<Self> {
            let snapshot_ms = crate::clock::now_ms();
            // SAFETY: the snapshot handle is closed and the API receives
            // a PROCESSENTRY32W with its size set.
            unsafe {
                let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
                if snapshot == INVALID_HANDLE_VALUE {
                    return None;
                }
                let mut entry: PROCESSENTRY32W = zeroed();
                entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
                let mut parents = HashMap::new();
                let mut more = Process32FirstW(snapshot, &mut entry) != 0;
                while more {
                    let end = entry
                        .szExeFile
                        .iter()
                        .position(|c| *c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    if let Ok(name) = String::from_utf16(&entry.szExeFile[..end]) {
                        parents.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
                    }
                    more = Process32NextW(snapshot, &mut entry) != 0;
                }
                CloseHandle(snapshot);
                Some(Self {
                    snapshot_ms,
                    parents,
                })
            }
        }

        pub(in crate::t3) fn read(&self, pid: u32) -> Option<Process> {
            let (parent, name) = self.parents.get(&pid)?;
            // SAFETY: query-only handle, initialized writable outputs,
            // and every successfully opened handle is closed.
            unsafe {
                let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if handle.is_null() {
                    return None;
                }
                let mut created: FILETIME = zeroed();
                let mut exited: FILETIME = zeroed();
                let mut kernel: FILETIME = zeroed();
                let mut user: FILETIME = zeroed();
                let mut status = 0;
                let ok = GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user)
                    != 0
                    && GetExitCodeProcess(handle, &mut status) != 0
                    && status == 259;
                CloseHandle(handle);
                if !ok {
                    return None;
                }
                let filetime =
                    (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
                let born = filetime.checked_sub(116_444_736_000_000_000)? / 10;
                let process = Process {
                    pid,
                    parent: *parent,
                    born,
                    name: name.clone(),
                };
                self.born_before(&process, self.snapshot_ms)
                    .then_some(process)
            }
        }

        pub(in crate::t3) fn born_before(&self, child: &Process, ms: u64) -> bool {
            child.born < ms.saturating_mul(1_000)
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod native {
    use super::Process;

    pub(in crate::t3) struct Processes;

    impl Processes {
        pub(in crate::t3) fn new() -> Option<Self> {
            None
        }
        pub(in crate::t3) fn read(&self, _: u32) -> Option<Process> {
            None
        }
        pub(in crate::t3) fn born_before(&self, _: &Process, _: u64) -> bool {
            false
        }
        #[cfg(unix)]
        pub(in crate::t3) fn pids(&self) -> Option<impl Iterator<Item = u32>> {
            Some(std::iter::empty())
        }
    }

    #[cfg(unix)]
    pub(in crate::t3) fn writes_file(_: u32, _: (u64, u64)) -> bool {
        false
    }
}

pub(super) use native::Processes;
#[cfg(unix)]
pub(super) use native::writes_file;
