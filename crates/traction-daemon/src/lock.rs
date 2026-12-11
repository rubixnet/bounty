//! Single-instance lock: at most one daemon per user and data folder.
//!
//! Holds an exclusive OS file lock on `<data dir>/daemon.lock`, shared
//! across logon sessions.
//!
//! Either way the OS releases the lock when the process dies (even on a
//! crash), so a restart never needs manual cleanup. The lock file itself is
//! never deleted: removing it would let two daemons lock different inodes.
//!
//! [`InstanceLock`] can only be obtained through [`InstanceLock::acquire`].
//! Code that must only run while this daemon owns the data folder (e.g.
//! replacing a stale Unix socket) takes `&InstanceLock` as proof.

use std::io;
use std::path::Path;

/// The lock file in the data folder.
pub const LOCK_FILE: &str = "daemon.lock";

/// Held for the daemon's lifetime; dropping it releases the lock.
#[must_use = "the lock is released when this is dropped"]
pub struct InstanceLock {
    _file: std::fs::File,
}

#[derive(Debug)]
pub enum LockError {
    /// Another live daemon holds the lock on this data folder.
    AlreadyRunning,
    /// The lock could not be created or checked.
    Io(io::Error),
}

impl InstanceLock {
    /// Takes the lock for `data_dir`, which must already exist.
    pub fn acquire(data_dir: &Path) -> Result<Self, LockError> {
        use std::fs::{OpenOptions, TryLockError};

        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;

            options.mode(0o600);
        }
        let file = options
            .open(data_dir.join(LOCK_FILE))
            .map_err(LockError::Io)?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(LockError::AlreadyRunning),
            Err(TryLockError::Error(error)) => Err(LockError::Io(error)),
        }
    }
}
