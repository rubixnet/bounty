//! Proof of authorship for small, replaceable state and local exports.
//! Record only bytes we just produced, never adopt a file found on disk.
//! The keys are hashes of relative names, never deletion instructions.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read};
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{contained, fsutil};

pub(crate) const FILE: &str = "local-ownership.json";
pub(crate) const WAL: &str = "traction.db-wal";
pub(crate) const SHM: &str = "traction.db-shm";
const LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ownership {
    root: String,
    files: BTreeMap<String, [u8; 32]>,
}

pub(crate) fn identity(file: &File) -> io::Result<String> {
    contained::file_identity(file, &file.metadata()?)
}

// SQLite mutates these files in place. Bind newly created sidecars to the
// database and to each other, never adopting a pre-existing pair. Include
// birth times where available to distinguish recycled inode numbers.
pub(crate) fn sqlite_binding(db: &str, wal: &str, shm: &str) -> String {
    format!("traction/sqlite/1/{db}/{wal}/{shm}")
}

pub(crate) fn sqlite_identity(id: &str, meta: &std::fs::Metadata) -> String {
    let birth = meta
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_nanos());
    format!("{id}@{birth}")
}

pub(crate) fn record_sidecars(data: &Path) {
    fn identify(path: &Path) -> io::Result<String> {
        // Opening and closing a second fd on Unix would drop SQLite's locks.
        #[cfg(unix)]
        let (id, meta) = {
            use std::os::unix::fs::MetadataExt;
            let meta = path.symlink_metadata()?;
            (format!("{}:{}", meta.dev(), meta.ino()), meta)
        };
        #[cfg(windows)]
        let (id, meta) = {
            let file = File::open(path)?;
            (identity(&file)?, file.metadata()?)
        };
        if !meta.is_file() {
            return Err(io::Error::other("invalid SQLite file"));
        }
        Ok(sqlite_identity(&id, &meta))
    }
    if let [Ok(db), Ok(wal), Ok(shm)] =
        [crate::DB_FILE, WAL, SHM].map(|name| identify(&data.join(name)))
    {
        record(
            data,
            Path::new(WAL),
            sqlite_binding(&db, &wal, &shm).as_bytes(),
        );
    }
}

fn slot(path: &Path) -> String {
    // Writers and directory enumeration can spell the same Windows export
    // with different separators. Keep the key tied to the same path components.
    let normalized: std::path::PathBuf = path.components().collect();
    slot_for_spelling(&normalized)
}

fn slot_for_spelling(path: &Path) -> String {
    let hash: String = Sha256::digest(path.as_os_str().as_encoded_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if path.starts_with(crate::review::frames::EXPORTS_DIR) {
        format!("export:{hash}")
    } else {
        hash
    }
}

impl Ownership {
    pub(crate) fn read(root: &File) -> io::Result<Option<Self>> {
        let file = match contained::open(root, Path::new(FILE), false) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if !file.metadata()?.is_file() || file.metadata()?.len() > LIMIT {
            return Err(io::Error::other("invalid local ownership record"));
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        let record: Self = serde_json::from_slice(&bytes)
            .map_err(|_| io::Error::other("unrecognized local ownership record"))?;
        if record.root != identity(root)? {
            return Err(io::Error::other(
                "local ownership record belongs to a different directory",
            ));
        }
        Ok(Some(record))
    }

    pub(crate) fn digest(&self, path: &Path) -> Option<[u8; 32]> {
        let digest = self.files.get(&slot(path)).copied();
        #[cfg(windows)]
        if digest.is_none()
            && let Some(name) = path.file_name()
            && path.parent() == Some(Path::new(crate::review::frames::EXPORTS_DIR))
        {
            // Schema 1 originally hashed the raw path spelling. A direct
            // export could have been recorded with a forward slash.
            let mut legacy = std::ffi::OsString::from("exports/");
            legacy.push(name);
            return self
                .files
                .get(&slot_for_spelling(Path::new(&legacy)))
                .copied();
        }
        digest
    }

    // Under the ownership lock. A later purge from an unpacked CLI can
    // still identify exports without retaining fingerprints of erased keys.
    pub(crate) fn retain_exports(data: &Path, root: &File) -> io::Result<bool> {
        let mut record =
            Self::read(root)?.ok_or_else(|| io::Error::other("missing ownership record"))?;
        record.files.retain(|name, _| name.starts_with("export:"));
        if record.files.is_empty() {
            return Ok(false);
        }
        fsutil::write_owner_only(data, FILE, &serde_json::to_vec(&record)?)?;
        Ok(true)
    }

    fn update(data: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let data = data.canonicalize()?;
        let root = contained::directory(&data, Path::new(""))?;
        let _lock = lock(&data)?;
        let mut record = Self::read(&root)?.unwrap_or(Self {
            root: identity(&root)?,
            files: BTreeMap::new(),
        });
        record
            .files
            .insert(slot(path), Sha256::digest(bytes).into());
        let encoded = serde_json::to_vec(&record)?;
        if encoded.len() as u64 > LIMIT {
            return Err(io::Error::other("local ownership record is full"));
        }
        fsutil::write_owner_only(&data, FILE, &encoded)
    }
}

pub(crate) fn lock(data: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(data.join("local-ownership.lock"))?;
    if !file.metadata()?.is_file() || !contained::single_link(&file)? {
        return Err(io::Error::other("invalid ownership lock"));
    }
    // Never hold startup or the sync client indefinitely for bookkeeping.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

// A failure to record ownership must never interrupt tracking or invalidate
// a successfully written key. Purge will retain the unproven file.
pub(crate) fn record(data: &Path, path: &Path, bytes: &[u8]) {
    if Ownership::update(data, path, bytes).is_err() {
        crate::log::warn("could not record local ownership; purge will require manual review");
    }
}

pub(crate) fn write_atomically(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    fsutil::write_atomically(dir, name, bytes)?;
    record(dir, Path::new(name), bytes);
    Ok(())
}

pub(crate) fn write_owner_only(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    fsutil::write_owner_only(dir, name, bytes)?;
    record(dir, Path::new(name), bytes);
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn windows_export_slots_match_for_both_separators_and_legacy_records() {
        let slash = Path::new("exports/작업.traction-bundle");
        let native = Path::new(r"exports\작업.traction-bundle");
        assert_eq!(slot(slash), slot(native));
        let mut owner = Ownership {
            root: String::new(),
            files: BTreeMap::from([(slot_for_spelling(slash), [1; 32])]),
        };
        assert_eq!(owner.digest(native), Some([1; 32]));
        owner.files.insert(slot(native), [2; 32]);
        assert_eq!(owner.digest(slash), Some([2; 32]));
        assert_eq!(
            owner.digest(Path::new(r"exports\unowned.traction-bundle")),
            None
        );
    }
}
