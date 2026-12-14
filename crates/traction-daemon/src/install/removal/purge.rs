//! The destructive part of uninstall. Inspect without opening SQLite (even a
//! read-only connection can create sidecars). After a confirmed flush, verify
//! the database and Vault, then unlink individual leaves through open handles.

use std::fs::{self, File};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};

use rusqlite::OptionalExtension;
use sha2::{Digest, Sha256};

use super::{Plan, absent, release_upgrade};
use crate::capture::vault::{VAULT_DIR, VAULT_KEY_FILE, VaultKey};
use crate::contained as open;
use crate::local_state::{self, Ownership, SHM, WAL, identity};
use crate::review::frames::EXPORTS_DIR;
use crate::{DB_FILE, DaemonConfig, SIGNING_PUB_FILE};

// Remove the WAL first. A leftover index alone is never proof of ownership.
const SQLITE: [&str; 3] = [WAL, SHM, DB_FILE];
const CHANGED: &str = "local state changed or was redirected; preview again before retrying";

pub fn run(config: &DaemonConfig, dry_run: bool, exports: bool) -> Result<(), String> {
    let data = &config.data_dir;
    let root = root(data).map_err(|e| format!("cannot verify the data directory: {e}"))?;
    check_upgrade(data)?;
    let plan = Plan::inspect(data, false)?;
    plan.describe(true, true);
    println!(
        "Permanently erase verified local history (SQLite/WAL), Vault Frames and keys, device identity, Pairing and settings under {}",
        data.display()
    );
    println!("Project folders, the server account and server device enrollment are unchanged.");
    if exports {
        println!("Erase verified exports in {EXPORTS_DIR}/ only.");
    } else {
        println!("Keep exports. Add --purge-exports to include verified local exports.");
    }
    let purge = Purge::inspect(data, root, exports)
        .map_err(|e| format!("cannot verify purge targets: {e}"))?;
    if dry_run {
        return Ok(());
    }

    let phrase = if exports {
        "PURGE INCLUDING EXPORTS"
    } else {
        "PURGE"
    };
    println!("Type {phrase} to confirm or press Enter to cancel.");
    io::stdout().flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    if io::stdin().lock().take(64).read_line(&mut line).is_err()
        || line.trim_end_matches(['\r', '\n']) != phrase
    {
        return Err("purge cancelled; nothing was removed".into());
    }
    purge.check_root(data).map_err(|e| e.to_string())?;
    let _installer = release_upgrade::lifecycle_lock(data)?;
    check_upgrade(data)?;
    let locked = Plan::inspect(data, false)?;
    if serde_json::to_vec(&locked.receipt).map_err(|e| e.to_string())?
        != serde_json::to_vec(&plan.receipt).map_err(|e| e.to_string())?
        || locked.remove != plan.remove
    {
        return Err("installation changed; preview again before retrying".into());
    }
    plan.apply(config, Some(&purge))
}

fn check_upgrade(data: &Path) -> Result<(), String> {
    match release_upgrade::journal(data).symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot inspect the upgrade journal: {e}")),
        Ok(_) => Err("recover the pending upgrade before purging local state".into()),
    }
}

fn root(data: &Path) -> io::Result<File> {
    if !data.is_absolute() || data.parent().is_none() {
        return Err(io::Error::other(
            "use an absolute, dedicated Traction directory",
        ));
    }
    let dir = open::directory(data, Path::new(""))?;
    let home = std::env::home_dir().and_then(|p| crate::paths::canonicalize(&p));
    if home
        .as_deref()
        .is_some_and(|home| crate::paths::same(data, home))
    {
        return Err(io::Error::other("refusing to purge the home directory"));
    }
    for parent in data.ancestors() {
        check_folder(parent)?;
    }
    Ok(dir)
}

fn check_folder(path: &Path) -> io::Result<()> {
    if path.join(".git").symlink_metadata().is_ok() || crate::exclusions::has_project_marker(path) {
        return Err(io::Error::other(
            "refusing to purge inside a Project folder",
        ));
    }
    Ok(())
}

fn digest(file: &File) -> io::Result<[u8; 32]> {
    copy_digest(file, io::sink())
}

fn copy_digest(mut file: &File, mut out: impl Write) -> io::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 32768];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        out.write_all(&buffer[..n])?;
        hash.update(&buffer[..n]);
    }
    Ok(hash.finalize().into())
}

fn regular(file: &File) -> io::Result<()> {
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("expected an ordinary file"));
    }
    if !open::single_link(file)? {
        return Err(io::Error::other("refusing a hard-linked file"));
    }
    Ok(())
}

fn is_frame(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .and_then(|n| n.strip_suffix(".bin"))
        .and_then(traction_core::parse_frame_id)
        .is_some()
}

struct Target {
    path: PathBuf,
    id: String,
    // SQLite changes at flush. Bind it by file identity until the owner
    // and final contents can be checked with the daemon lock held.
    hash: Option<[u8; 32]>,
}

impl Target {
    fn inspect(root: &File, path: &Path, mutable: bool) -> io::Result<Option<Self>> {
        let Some(file) = open::open(root, path, false).map(Some).or_else(absent)? else {
            return Ok(None);
        };
        regular(&file)?;
        Ok(Some(Self {
            path: path.into(),
            id: identity(&file)?,
            hash: if mutable { None } else { Some(digest(&file)?) },
        }))
    }

    fn verify(&self, file: &File) -> io::Result<()> {
        regular(file)?;
        if identity(file)? != self.id || (self.hash.is_some() && Some(digest(file)?) != self.hash) {
            return Err(io::Error::other(CHANGED));
        }
        Ok(())
    }

    // Verify exactly the bytes passed to the authenticator, including when
    // a directory is renamed or the original file is edited in place.
    fn read(&self, root: &File) -> io::Result<zeroize::Zeroizing<Vec<u8>>> {
        let file = open::open(root, &self.path, false)?;
        regular(&file)?;
        let mut bytes = zeroize::Zeroizing::new(Vec::new());
        if identity(&file)? != self.id || Some(copy_digest(&file, &mut *bytes)?) != self.hash {
            return Err(io::Error::other(CHANGED));
        }
        Ok(bytes)
    }

    fn remove(&self, root: &File) -> io::Result<()> {
        let dir = self.path.parent().expect("relative target");
        let parent = if dir.as_os_str().is_empty() {
            root
        } else {
            &open::open(root, dir, true)?
        };
        let name = self.path.file_name().expect("verified leaf");
        open::remove(parent, Path::new(name), |file| self.verify(file))
    }
}

pub(super) struct Purge {
    root: File,
    files: Vec<Target>,
    database: Vec<Target>,
    sidecars: Option<[u8; 32]>,
    frames: Vec<Target>,
    record: Target,
    keep_exports: bool,
}

impl Purge {
    fn inspect(data: &Path, root: File, exports: bool) -> io::Result<Self> {
        let record =
            Target::inspect(&root, Path::new(local_state::FILE), false)?.ok_or_else(|| {
                io::Error::other("no local ownership record; legacy data kept for manual review")
            })?;
        let owner = Ownership::read(&root)?.ok_or_else(|| io::Error::other(CHANGED))?;
        let mut plan = Self {
            root,
            record,
            files: vec![],
            database: vec![],
            sidecars: owner.digest(Path::new(WAL)),
            frames: vec![],
            keep_exports: false,
        };
        for name in SQLITE {
            if let Some(target) = Target::inspect(&plan.root, Path::new(name), true)? {
                println!("Verify after shutdown and erase: {name}");
                plan.database.push(target);
            }
        }
        for name in [
            crate::TOKEN_FILE,
            crate::DEVICE_SECRET_FILE,
            crate::SIGNING_KEY_FILE,
            SIGNING_PUB_FILE,
            crate::SERVER_TOKEN_FILE,
            crate::SERVER_URL_FILE,
            crate::SERVER_KEY_ID_FILE,
            crate::CAPTURE_NONCE_FILE,
            crate::VISUAL_PROOF_FILE,
            crate::PINS_FILE,
        ] {
            plan.owned(&owner, Path::new(name))?;
        }
        for dir in [VAULT_DIR, EXPORTS_DIR] {
            if dir == EXPORTS_DIR && !exports {
                plan.keep_exports = true;
                continue;
            }
            let Some(_) = open::open(&plan.root, Path::new(dir), true)
                .map(Some)
                .or_else(absent)?
            else {
                continue;
            };
            check_folder(&data.join(dir))?;
            for entry in fs::read_dir(data.join(dir))? {
                let name = entry?.file_name();
                let path = Path::new(dir).join(&name);
                if dir == EXPORTS_DIR {
                    if owner.digest(&path).is_some() {
                        plan.owned(&owner, &path)?;
                    }
                } else if is_frame(&name)
                    && let Some(frame) = Target::inspect(&plan.root, &path, false)?
                {
                    plan.frames.push(frame);
                }
            }
            if dir == VAULT_DIR {
                let key_path = Path::new(VAULT_DIR).join(VAULT_KEY_FILE);
                if !plan.frames.is_empty()
                    && !plan.database.iter().any(|f| f.path == Path::new(DB_FILE))
                {
                    for frame in &plan.frames {
                        println!(
                            "Keep (missing database, unverified Frame): {}",
                            frame.path.display()
                        );
                    }
                    if Target::inspect(&plan.root, &key_path, true)?.is_some() {
                        return Err(io::Error::other(
                            "missing database. Kept the Vault key and unverified Frames. Restore the database or move the Frames to safety before retrying",
                        ));
                    }
                } else {
                    plan.owned(&owner, &key_path)?;
                    println!(
                        "Verify against Frame Records after shutdown: {} Vault candidate(s).",
                        plan.frames.len()
                    );
                }
            }
        }
        Ok(plan)
    }

    fn owned(&mut self, owner: &Ownership, path: &Path) -> io::Result<()> {
        let Some(expected) = owner.digest(path) else {
            if open::open(&self.root, path, false)
                .map(Some)
                .or_else(absent)?
                .is_some()
            {
                println!("Keep (no ownership record): {}", path.display());
            }
            return Ok(());
        };
        if let Some(file) = Target::inspect(&self.root, path, false)? {
            if file.hash == Some(expected) {
                println!("Erase: {}", path.display());
                self.files.push(file);
            } else {
                println!("Keep (edited or unverified): {}", path.display());
            }
        }
        Ok(())
    }

    fn check_root(&self, data: &Path) -> io::Result<()> {
        if identity(&root(data)?)? != identity(&self.root)? {
            return Err(io::Error::other(CHANGED));
        }
        self.record
            .verify(&open::open(&self.root, &self.record.path, false)?)
    }

    pub(super) fn erase(
        &self,
        data: &Path,
        _lock: &crate::lock::InstanceLock,
    ) -> Result<usize, String> {
        let mut removed = 0;
        self.apply(data, &mut removed).map_err(|error| format!(
            "local purge incomplete after {removed} file(s) removed: {error}. Integrations may already be removed. Binaries retained. Review and retry with the same flags."
        ))?;
        Ok(removed)
    }

    fn apply(&self, data: &Path, removed: &mut usize) -> io::Result<()> {
        self.check_root(data)?;
        let _ownership = local_state::lock(data)?;
        for file in self.files.iter().chain(&self.frames) {
            file.verify(&open::open(&self.root, &file.path, false)?)?;
        }
        // A capture or a new Project marker may have arrived while the
        // confirmation was pending. Do not erase the key under a new Frame.
        for dir in [VAULT_DIR, EXPORTS_DIR] {
            if dir == EXPORTS_DIR && !self.files.iter().any(|file| file.path.starts_with(dir)) {
                continue;
            }
            if open::open(&self.root, Path::new(dir), true)
                .map(Some)
                .or_else(absent)?
                .is_some()
            {
                check_folder(&data.join(dir))?;
                if dir == VAULT_DIR {
                    let mut count = 0;
                    for entry in fs::read_dir(data.join(dir))? {
                        count += usize::from(is_frame(&entry?.file_name()));
                    }
                    if count != self.frames.len() {
                        return Err(io::Error::other(CHANGED));
                    }
                }
            }
        }
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let snapshot = builder.prefix("traction-purge-").tempdir()?;
        let database = self.after_flush(snapshot.path())?;
        let frames = self.verified_frames(snapshot.path(), &database)?;
        snapshot.close()?;
        self.check_root(data)?;
        for target in frames.into_iter().chain(&database).chain(&self.files) {
            target
                .remove(&self.root)
                .map_err(|e| io::Error::other(format!("{}: {e}", target.path.display())))?;
            *removed += 1;
        }
        Ok(())
    }

    // Keep the original ownership record as the retry point until the
    // binaries and installer receipt are gone. Missing leaves are idempotent.
    pub(super) fn finish(&self, data: &Path, mut removed: usize) -> io::Result<()> {
        let _ownership = local_state::lock(data)?;
        self.check_root(data)?;
        if !self.keep_exports || !Ownership::retain_exports(data, &self.root)? {
            self.record.remove(&self.root)?;
            removed += 1;
        }
        println!("Local purge complete. Erased {removed} verified file(s).");
        Ok(())
    }

    // SQLite only sees this private snapshot. Copy from the contained
    // handles and hash the same stream we use to authorize removal.
    fn after_flush(&self, snapshot: &Path) -> io::Result<Vec<Target>> {
        let mut files = Vec::new();
        let mut ids = Vec::new();
        for name in SQLITE {
            let path = Path::new(name);
            let before = self.database.iter().find(|file| file.path == path);
            let Some(file) = open::open(&self.root, path, false)
                .map(Some)
                .or_else(absent)?
            else {
                // SQLite can remove its sidecars when the last writer closes.
                if name == DB_FILE && before.is_some() {
                    return Err(io::Error::other(CHANGED));
                }
                continue;
            };
            let before = before.ok_or_else(|| io::Error::other(CHANGED))?;
            before.verify(&file)?;
            if name == WAL && file.metadata()?.len() == 0 {
                println!("Keep (unverified empty SQLite WAL): {WAL}");
                continue;
            }
            if name == SHM && files.is_empty() {
                println!("Keep (unverified SQLite index without WAL): {SHM}");
                continue;
            }
            ids.push(local_state::sqlite_identity(&before.id, &file.metadata()?));
            let hash = if name == SHM {
                // Never let SQLite trust or modify a supplied shared index.
                digest(&file)?
            } else {
                let dest = snapshot.join(path);
                #[cfg(windows)]
                let copy = crate::owner_only::create_new(&dest)?;
                #[cfg(unix)]
                let copy = File::create_new(dest)?;
                copy_digest(&file, copy)?
            };
            files.push(Target {
                path: path.to_owned(),
                id: before.id.clone(),
                hash: Some(hash),
            });
        }
        if let [wal, shm, db] = ids.as_slice() {
            let binding = local_state::sqlite_binding(db, wal, shm);
            if self.sidecars != Some(Sha256::digest(binding.as_bytes()).into()) {
                return Err(io::Error::other(
                    "unverified SQLite sidecars: database binding differs",
                ));
            }
        } else if files.iter().any(|target| target.path == Path::new(WAL)) {
            return Err(io::Error::other(
                "unverified SQLite sidecars: incomplete set",
            ));
        }
        Ok(files)
    }

    fn verified_frames(&self, snapshot: &Path, database: &[Target]) -> io::Result<Vec<&Target>> {
        // Inspection refused a missing database with a recoverable Vault.
        // after_flush refuses a database that disappeared after inspection.
        if database.is_empty() {
            return Ok(Vec::new());
        }
        let public = self
            .files
            .iter()
            .find(|file| file.path == Path::new(SIGNING_PUB_FILE))
            .ok_or_else(|| {
                io::Error::other("cannot verify the database without the original signing.pub")
            })?;
        let key = public.read(&self.root)?;
        let key = std::str::from_utf8(&key).map_err(io::Error::other)?;
        let db = crate::storage::open_read_only(snapshot).map_err(io::Error::other)?;
        let known: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM chain_key WHERE public_key = ?1) AND EXISTS(SELECT 1 FROM daemon_run)",
            [key.trim()], |row| row.get(0)
        ).map_err(io::Error::other)?;
        if !known {
            return Err(io::Error::other(
                "database belongs to a different installation",
            ));
        }
        if let Some(index) = database.iter().find(|file| file.path == Path::new(SHM)) {
            check_index(&index.read(&self.root)?, snapshot)?;
        }
        let mut frames = Vec::new();
        if !self.frames.is_empty() {
            let key_path = Path::new(VAULT_DIR).join(VAULT_KEY_FILE);
            let key = self
                .files
                .iter()
                .find(|f| f.path == key_path)
                .ok_or_else(|| {
                    io::Error::other("cannot verify Vault Frames without the original Vault key")
                })?;
            let vault = VaultKey::from_bytes(&key.read(&self.root)?)?;
            let mut query = db
                .prepare("SELECT frame_hash FROM frame WHERE frame_id = ?1")
                .map_err(io::Error::other)?;
            for file in &self.frames {
                let id = file.path.file_stem().unwrap().to_str().unwrap();
                let hash: Option<String> = query
                    .query_row([id], |row| row.get(0))
                    .optional()
                    .map_err(io::Error::other)?;
                let bytes = file.read(&self.root)?;
                if let Some(hash) = hash
                    && let Some(digest) = crate::audit::decode_hash(&hash)
                    && let Ok((salt, webp)) =
                        crate::capture::vault::decrypt_frame(&bytes, &vault, id, &digest)
                    && traction_core::frame_hash_hex(&webp, &salt) == hash
                {
                    frames.push(file);
                } else {
                    println!("Keep (edited or unverified): {}", file.path.display());
                }
            }
        }
        Ok(frames)
    }
}

// SQLite rebuilt this index from the copied WAL, validating its checksums.
// Both native WalIndexHdr copies must agree with the recovered commit (page
// size, last frame, database size, frame checksum and both WAL salts).
fn check_index(index: &[u8], snapshot: &Path) -> io::Result<()> {
    let mut recovered = [0; 48];
    File::open(snapshot.join(SHM))?.read_exact(&mut recovered)?;
    if index.is_empty()
        || !index.len().is_multiple_of(32768)
        || index[..48] != index[48..96]
        || index[..4] != 3_007_000u32.to_ne_bytes()
        || recovered[16..20] == [0; 4]
        || index[12..40] != recovered[12..40]
    {
        return Err(io::Error::other("unverified SQLite WAL or shared index"));
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::capture::vault;

    #[test]
    fn changing_the_directory_binding_cannot_supply_database_or_frame_evidence() {
        let fixture = tempfile::tempdir().unwrap();
        let parent = fixture.path().canonicalize().unwrap();
        let data = parent.join("data");
        let pinned = parent.join("pinned");
        fs::create_dir(&data).unwrap();
        let db = crate::storage::open(&data).unwrap();
        let signing = crate::signing_key::load_or_create(&data).unwrap();
        let _sealer = crate::storage::Sealer::open(&db, signing).unwrap();
        db.execute("INSERT INTO daemon_run VALUES (1, 1, 2)", [])
            .unwrap();
        let key = VaultKey::load_or_create(&data).unwrap();
        let salt = [1; 16];
        let webp = b"RIFFwebp";
        let hash = traction_core::frame_hash_hex(webp, &salt);
        let id = "1000-00";
        vault::write_frame(
            &data,
            &key,
            id,
            &crate::audit::decode_hash(&hash).unwrap(),
            &salt,
            webp,
        )
        .unwrap();
        db.execute(
            "INSERT INTO frame VALUES (?1,0,1000,?2,'turn_start',NULL,NULL,1,1,'present')",
            [id, &hash],
        )
        .unwrap();
        drop(db);

        let purge = Purge::inspect(&data, root(&data).unwrap(), false).unwrap();
        let snapshot = tempfile::tempdir().unwrap();
        let files = purge.after_flush(snapshot.path()).unwrap();
        fs::rename(&data, &pinned).unwrap();
        fs::create_dir_all(data.join(VAULT_DIR)).unwrap();
        fs::write(data.join(DB_FILE), b"other database").unwrap();
        fs::write(vault::frame_path(&data, id), b"other Frame").unwrap();

        // Only the original database, key and ciphertext can authenticate.
        let frames = purge.verified_frames(snapshot.path(), &files).unwrap();
        assert_eq!(frames.len(), 1);
        assert!(purge.check_root(&data).is_err());
        // Put valid ciphertext at the old path. It must not vouch for
        // a changed file under the pinned directory.
        fs::copy(vault::frame_path(&pinned, id), vault::frame_path(&data, id)).unwrap();
        fs::write(vault::frame_path(&pinned, id), b"changed").unwrap();
        assert!(purge.verified_frames(snapshot.path(), &files).is_err());
        assert_eq!(fs::read(data.join(DB_FILE)).unwrap(), b"other database");
        assert_eq!(
            fs::read(vault::frame_path(&pinned, id)).unwrap(),
            b"changed"
        );
    }
}
