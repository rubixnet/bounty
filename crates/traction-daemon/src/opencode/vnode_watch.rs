//! macOS only: write notifications for `opencode.db` and `opencode.db-wal`
//! through `kqueue` (`EVFILT_VNODE`).
//!
//! FSEvents, the folder watcher's macOS backend, reports a file's creation
//! and removal but not the in-place writes of a file that stays open, and
//! that is exactly how SQLite appends to the WAL while OpenCode runs (a
//! probe: five committed inserts into a WAL-mode database produced no event).
//! So the poller also registers the two files themselves here, as soon as
//! they exist (the folder watcher's create events say when), and a write
//! wakes it like any other notification. A vnode watch follows the file it
//! opened: a file that was deleted or renamed is re-registered by
//! [`VnodeWatch::rearm`] when its path names a different file.
//!
//! One thread blocks in `kevent` with no timeout; it exits through an
//! `EVFILT_USER` trigger. The file descriptors are opened `O_EVTONLY`, which
//! reads nothing and takes no lock.

use std::fs::Metadata;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

const STOP_IDENT: libc::uintptr_t = 1;

struct Slot {
    path: PathBuf,
    /// The open file and its identity (device, inode).
    open: Option<(OwnedFd, (u64, u64))>,
}

pub struct VnodeWatch {
    kq: Arc<OwnedFd>,
    stop: Arc<AtomicBool>,
    slots: Vec<Slot>,
    handle: Option<JoinHandle<()>>,
}

fn identity(meta: &Metadata) -> (u64, u64) {
    (meta.dev(), meta.ino())
}

fn event(ident: libc::uintptr_t, filter: i16, flags: u16, fflags: u32) -> libc::kevent {
    libc::kevent {
        ident,
        filter,
        flags,
        fflags,
        data: 0,
        udata: std::ptr::null_mut(),
    }
}

fn submit(kq: RawFd, change: &libc::kevent) -> io::Result<()> {
    // SAFETY: one valid change, no output events requested.
    let result = unsafe { libc::kevent(kq, change, 1, std::ptr::null_mut(), 0, std::ptr::null()) };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

impl VnodeWatch {
    /// Starts the thread; `wake` is called (on that thread) after every
    /// write, delete or rename of a registered file.
    pub fn start(files: &[PathBuf], wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        // SAFETY: `kqueue` returns a new descriptor or -1.
        let raw = unsafe { libc::kqueue() };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a fresh descriptor nobody else owns.
        let kq = Arc::new(unsafe { OwnedFd::from_raw_fd(raw) });
        submit(
            raw,
            &event(
                STOP_IDENT,
                libc::EVFILT_USER,
                libc::EV_ADD | libc::EV_CLEAR,
                0,
            ),
        )?;
        let stop = Arc::new(AtomicBool::new(false));
        let thread_kq = Arc::clone(&kq);
        let thread_stop = Arc::clone(&stop);
        let handle = thread::Builder::new()
            .name("traction-opencode-vnode".to_owned())
            .spawn(move || {
                let mut out = event(0, 0, 0, 0);
                loop {
                    // SAFETY: waits for one event into `out`, no timeout.
                    let n = unsafe {
                        libc::kevent(
                            thread_kq.as_raw_fd(),
                            std::ptr::null(),
                            0,
                            &mut out,
                            1,
                            std::ptr::null(),
                        )
                    };
                    if thread_stop.load(Ordering::Acquire) {
                        return;
                    }
                    if n < 0 {
                        if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        return;
                    }
                    if n > 0 && out.filter == libc::EVFILT_VNODE {
                        wake();
                    }
                }
            })?;
        let mut watch = Self {
            kq,
            stop,
            slots: files
                .iter()
                .map(|path| Slot {
                    path: path.clone(),
                    open: None,
                })
                .collect(),
            handle: Some(handle),
        };
        watch.rearm();
        Ok(watch)
    }

    /// Registers each file that exists and is not the one already
    /// registered under its path.
    pub fn rearm(&mut self) {
        let kq = self.kq.as_raw_fd();
        for slot in &mut self.slots {
            let Ok(meta) = std::fs::metadata(&slot.path) else {
                slot.open = None;
                continue;
            };
            if slot
                .open
                .as_ref()
                .is_some_and(|(_, id)| *id == identity(&meta))
            {
                continue;
            }
            slot.open = open_evt_only(&slot.path).and_then(|fd| {
                let flags =
                    libc::NOTE_WRITE | libc::NOTE_EXTEND | libc::NOTE_DELETE | libc::NOTE_RENAME;
                let change = event(
                    fd.as_raw_fd() as libc::uintptr_t,
                    libc::EVFILT_VNODE,
                    libc::EV_ADD | libc::EV_CLEAR,
                    flags,
                );
                submit(kq, &change).ok()?;
                // The identity of what was opened, not of what was stat'ed.
                let id = file_identity(&fd)?;
                Some((fd, id))
            });
        }
    }
}

fn open_evt_only(path: &Path) -> Option<OwnedFd> {
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.push(0);
    // SAFETY: NUL-terminated path; `open` returns a new descriptor or -1.
    let fd = unsafe { libc::open(bytes.as_ptr().cast(), libc::O_EVTONLY | libc::O_CLOEXEC) };
    // SAFETY: a fresh descriptor nobody else owns.
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

fn file_identity(fd: &OwnedFd) -> Option<(u64, u64)> {
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `stat` is a valid out-pointer for `fstat`.
    (unsafe { libc::fstat(fd.as_raw_fd(), &mut stat) } == 0)
        .then_some((stat.st_dev as u64, stat.st_ino))
}

impl Drop for VnodeWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let trigger = event(STOP_IDENT, libc::EVFILT_USER, 0, libc::NOTE_TRIGGER);
        let _ = submit(self.kq.as_raw_fd(), &trigger);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
