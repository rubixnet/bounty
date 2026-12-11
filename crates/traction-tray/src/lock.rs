//! One Tray Helper per user and data folder: an OS-level exclusive lock on
//! `<data dir>/tray.lock` (std `File::try_lock`: `flock` on Unix, `LockFileEx`
//! on Windows). The OS drops it when the process dies, even on a crash or a
//! kill, so a stale lock cannot happen. The file is never deleted: removing
//! it would let two helpers lock different inodes.

use std::io;
use std::path::Path;

/// The lock file in the data folder.
pub const LOCK_FILE: &str = "tray.lock";

/// Held for the helper's lifetime; dropping it releases the lock.
#[must_use = "the lock is released when this is dropped"]
#[derive(Debug)]
pub struct TrayLock {
    _file: std::fs::File,
}

#[derive(Debug)]
pub enum LockError {
    /// Another live helper holds the lock on this data folder.
    AlreadyRunning,
    Io(io::Error),
}

impl TrayLock {
    /// Takes the lock for `data_dir`, creating the folder (owner-only) if
    /// the daemon has not yet.
    pub fn acquire(data_dir: &Path) -> Result<Self, LockError> {
        use std::fs::{OpenOptions, TryLockError};
        create_data_dir(data_dir).map_err(LockError::Io)?;
        let mut options = OpenOptions::new();
        // Never truncate: the file has no content, only a lock on its inode.
        // std opens with close-on-exec, so children never inherit the lock.
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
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

fn create_data_dir(dir: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    /// Spawning a child while another test thread holds a lock fd can leak
    /// that fd into the child for the instant between fork and exec (the
    /// classic flock race), so the lock tests run one at a time.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    const CHILD_ENV: &str = "TRACTION_TRAY_LOCK_TEST_DIR";

    /// Not a test by itself: the child process of
    /// `a_killed_holder_leaves_no_stale_lock` runs it to hold the lock.
    #[test]
    fn hold_child() {
        let Some(dir) = std::env::var_os(CHILD_ENV) else {
            return;
        };
        let _lock = TrayLock::acquire(Path::new(&dir)).expect("child takes the lock");
        println!("LOCKED");
        std::thread::sleep(std::time::Duration::from_secs(120));
    }

    #[test]
    fn a_second_acquire_fails_while_held_and_works_after_drop() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let first = TrayLock::acquire(dir.path()).unwrap();
        assert!(matches!(
            TrayLock::acquire(dir.path()),
            Err(LockError::AlreadyRunning)
        ));
        drop(first);
        let again = TrayLock::acquire(dir.path()).expect("free after drop");
        drop(again);
        assert!(dir.path().join(LOCK_FILE).exists(), "never deleted");
    }

    #[test]
    fn the_data_folder_is_created_when_missing() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("fresh");
        let _lock = TrayLock::acquire(&nested).unwrap();
        assert!(nested.join(LOCK_FILE).exists());
    }

    #[test]
    fn a_killed_holder_leaves_no_stale_lock() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "lock::tests::hold_child",
                "--nocapture",
                "--quiet",
            ])
            .env(CHILD_ENV, dir.path())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        while let Some(Ok(line)) = lines.next() {
            if line.trim() == "LOCKED" {
                break;
            }
        }
        assert!(matches!(
            TrayLock::acquire(dir.path()),
            Err(LockError::AlreadyRunning)
        ));
        child.kill().unwrap();
        child.wait().unwrap();
        let _again =
            TrayLock::acquire(dir.path()).expect("the OS released the lock with the process");
    }
}
