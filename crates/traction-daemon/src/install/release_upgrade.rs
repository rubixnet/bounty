//! Recovery point for a packaged daemon trial. The installer and the daemon
//! both honor the journal: only the selected trial may open the database
//! while a release is pending.

use std::io;
use std::path::{Path, PathBuf};

const JOURNAL: &str = "release-upgrade";
const PERMIT: &str = "TRACTION_RELEASE_TRIAL";

pub(crate) fn pending(data: &Path) -> io::Result<Option<PathBuf>> {
    let journal = data.join(JOURNAL);
    match std::fs::read_to_string(journal.join("permit")) {
        Ok(permit) if std::env::var(PERMIT).is_ok_and(|value| value == permit) => Ok(Some(journal)),
        Ok(_) => Err(io::Error::other(
            "a Traction upgrade is pending; rerun the release installer to recover",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !journal.try_exists()? => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn stop_request(pid: u32) -> String {
    format!("release-stop-{pid}")
}

pub(crate) fn stop_receipt(pid: u32) -> String {
    format!("release-stopped-{pid}")
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(super) use transaction::*;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod transaction {
    use std::fs::{self, File, OpenOptions};
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::super::release_process;
    use super::super::release_receipt::{self, Kind, Receipt};
    use super::{JOURNAL, PERMIT, PathBuf, io};
    use crate::config::DaemonConfig;
    use crate::fsutil::write_owner_only;
    use crate::pause_client::release_install_ready;

    pub(in crate::install) fn nonce() -> Result<String, String> {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|e| e.to_string())?;
        use std::fmt::Write;
        let mut hex = String::with_capacity(32);
        for byte in random {
            write!(hex, "{byte:02x}").expect("writing to a string");
        }
        Ok(hex)
    }

    const STAGING: &str = "release-upgrade-staging";
    const RETIRED: &str = "release-upgrade-completed";
    const RUNTIME: &[&str] = &[
        crate::local_state::FILE,
        crate::storage::DB_FILE,
        "traction.db-wal",
        "traction.db-shm",
        crate::token::TOKEN_FILE,
        crate::secret::DEVICE_SECRET_FILE,
        crate::signing_key::SIGNING_KEY_FILE,
        crate::signing_key::SIGNING_PUB_FILE,
        crate::sync::SERVER_TOKEN_FILE,
        crate::sync::SERVER_URL_FILE,
        crate::sync::SERVER_KEY_ID_FILE,
        crate::capture::nonce::CAPTURE_NONCE_FILE,
        crate::capture::settings::VISUAL_PROOF_FILE,
        crate::capture::retention::PINS_FILE,
        crate::capture::vault::VAULT_DIR,
        crate::config::GLOBAL_IGNORE_FILE,
    ];

    #[derive(Clone, Copy)]
    pub(in crate::install) struct Programs<'a> {
        pub bin: &'a Path,
        pub names: [&'static str; 3],
    }

    impl Programs<'_> {
        pub fn daemon(&self) -> PathBuf {
            self.bin.join(self.names[1])
        }

        pub fn tray(&self) -> PathBuf {
            self.bin.join(self.names[2])
        }

        pub fn stop(&self, config: &DaemonConfig, trial: bool) -> Result<(), String> {
            release_process::stop(config, &self.daemon(), &self.tray(), trial)
        }
    }

    pub(in crate::install) fn install_lock(data: &Path) -> Result<File, String> {
        let mut dir = fs::DirBuilder::new();
        dir.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir.mode(0o700);
        }
        dir.create(data).map_err(|error| error.to_string())?;
        let lock = lifecycle_lock(data)?;
        let _ = remove_tree(&data.join(RETIRED));
        let _ = remove_tree(&data.join(STAGING));
        Ok(lock)
    }

    pub(in crate::install) fn lifecycle_lock(data: &Path) -> Result<File, String> {
        let path = data.join("release-install.lock");
        regular(&path).map_err(|error| error.to_string())?;
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let lock = opts.open(path).map_err(|error| error.to_string())?;
        lock.try_lock()
            .map_err(|error| format!("another release installer holds the lock: {error}"))?;
        Ok(lock)
    }

    pub(in crate::install) fn different_release(
        source: &Path,
        programs: Programs<'_>,
    ) -> Result<bool, String> {
        let mut different = false;
        for name in programs.names {
            let incoming = source.join(name);
            if !regular(&incoming).map_err(|e| e.to_string())? {
                return Err(format!("the archive is missing {name}"));
            }
            let dest = programs.bin.join(name);
            if regular(&dest).map_err(|e| format!("cannot inspect {}: {e}", dest.display()))? {
                different |= !same_file(&incoming, &dest).map_err(|e| e.to_string())?;
            }
        }
        Ok(different)
    }

    fn same_file(left: &Path, right: &Path) -> io::Result<bool> {
        use std::io::{BufRead, BufReader};
        let mut left = BufReader::new(File::open(left)?);
        let mut right = BufReader::new(File::open(right)?);
        loop {
            let l = left.fill_buf()?;
            let r = right.fill_buf()?;
            let len = l.len().min(r.len());
            if l[..len] != r[..len] || (len == 0 && l.len() != r.len()) {
                return Ok(false);
            }
            if len == 0 {
                return Ok(true);
            }
            left.consume(len);
            right.consume(len);
        }
    }

    pub(in crate::install) fn verify_installed(
        programs: Programs<'_>,
        receipt: &Receipt,
        legacy_login: impl FnOnce() -> Result<bool, String>,
    ) -> Result<(), String> {
        let files = programs
            .names
            .map(|name| (Kind::Binary, programs.bin.join(name)));
        for (_, file) in &files {
            if !regular(file).map_err(|error| error.to_string())? {
                return Err(format!("cannot establish ownership of {}", file.display()));
            }
        }
        let current = release_receipt::snapshot(&files)?;
        if files
            .iter()
            .zip(&current)
            .all(|((kind, path), fingerprint)| receipt.owns(*kind, path, fingerprint))
        {
            return Ok(());
        }
        if receipt
            .entries
            .iter()
            .all(|entry| entry.kind != Kind::Binary)
            && legacy_login()?
            && same_file(&files[0].1, &files[1].1).map_err(|e| e.to_string())?
        {
            return Ok(());
        }
        Err("cannot upgrade over foreign, incomplete, or edited release executables".into())
    }

    pub(in crate::install) fn launch(
        program: &Path,
        data: &Path,
        log: &str,
        permit: Option<&str>,
    ) -> Result<Child, String> {
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let log = options.open(data.join(log)).map_err(|e| e.to_string())?;
        let mut command = Command::new(program);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        if let Some(permit) = permit {
            command.env(PERMIT, permit);
        } else {
            command.env_remove(PERMIT);
        }
        command
            .current_dir(data)
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(|e| e.to_string())?)
            .stderr(log)
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", program.display()))
    }

    pub(in crate::install) fn health(
        config: &DaemonConfig,
        child: &mut Child,
    ) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                return Err(format!(
                    "daemon exited ({status}) before its authenticated health check"
                ));
            }
            if release_install_ready(config) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err("the new daemon did not answer its authenticated health check".into());
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    pub(in crate::install) fn journal(data: &Path) -> PathBuf {
        data.join(JOURNAL)
    }

    pub(in crate::install) fn exists(data: &Path) -> bool {
        data.join(JOURNAL).exists()
    }

    #[derive(Clone, Copy)]
    pub(in crate::install) struct Upgrade<'a> {
        pub config: &'a DaemonConfig,
        pub channel: &'static str,
        pub receipt_file: &'static str,
        pub log: &'static str,
    }

    impl Upgrade<'_> {
        pub fn recover(
            &self,
            previous: Programs<'_>,
            trial: Programs<'_>,
            restore_package: impl FnOnce(&Path) -> Result<(), String>,
            start_previous: impl FnOnce(&str) -> Result<(), String>,
        ) -> Result<(), String> {
            let data = &self.config.data_dir;
            let journal = data.join(JOURNAL);
            if !journal.exists() {
                return Ok(());
            }
            if fs::read_to_string(journal.join("channel")).map_err(|e| e.to_string())?
                != self.channel
            {
                return Err("rerun the installer that owns the pending upgrade".into());
            }
            let trial_marker = journal.join("trial");
            let restoring = journal.join("restoring");
            let restored = journal.join("restored");
            if !restored.exists() {
                if trial_marker.exists() {
                    trial.stop(self.config, true)?;
                } else {
                    previous.stop(self.config, false)?;
                }
                let _lock = release_process::lock_daemon(data)?;
                if trial_marker.exists() {
                    // Once the candidate stops, a retry must never kill a
                    // previous binary published during a partial restoration.
                    io_result(mark(&journal, "restoring", b""))?;
                    io_result(fs::remove_file(&trial_marker))?;
                    io_result(sync_dir(&journal))?;
                }
                restore_package(&journal)?;
                if restoring.exists() {
                    io_result(restore_state(
                        data,
                        &journal.join("data"),
                        self.receipt_file,
                    ))?;
                }
                io_result(mark(&journal, "restored", b""))?;
            }
            if !release_install_ready(self.config) {
                let permit = io_result(fs::read_to_string(journal.join("permit")))?;
                start_previous(&permit)?;
            }
            io_result(retire(data))?;
            eprintln!("Restored Traction's previous release and local data.");
            let _ = fs::remove_dir_all(data.join(RETIRED));
            Ok(())
        }

        pub fn prepare(
            &self,
            previous: Programs<'_>,
            save_package: impl FnOnce(&Path) -> Result<(), String>,
        ) -> Result<(), String> {
            let data = &self.config.data_dir;
            let stage = data.join(STAGING);
            io_result(reset_directory(&stage))?;
            io_result(write_owner_only(&stage, "channel", self.channel.as_bytes()))?;
            let permit = nonce()?;
            io_result(write_owner_only(&stage, "permit", permit.as_bytes()))?;
            save_package(&stage)?;
            previous.stop(self.config, false)?;
            let _lock = release_process::lock_daemon(data)?;
            io_result(snapshot_state(data, &stage.join("data"), self.receipt_file))?;
            io_result(sync_dir(&stage))?;
            io_result(fs::rename(stage, data.join(JOURNAL)))?;
            io_result(sync_dir(data))
        }

        pub fn trial(&self, programs: Programs<'_>) -> Result<Child, String> {
            let journal = self.config.data_dir.join(JOURNAL);
            let permit = io_result(fs::read_to_string(journal.join("permit")))?;
            io_result(mark(
                &journal,
                "trial",
                std::process::id().to_string().as_bytes(),
            ))?;
            launch(
                &programs.daemon(),
                &self.config.data_dir,
                self.log,
                Some(&permit),
            )
        }

        pub fn commit(&self) -> Result<(), String> {
            io_result(retire(&self.config.data_dir))?;
            let _ = fs::remove_dir_all(self.config.data_dir.join(RETIRED));
            Ok(())
        }
    }

    pub(in crate::install) fn shell(
        upgrade: Upgrade<'_>,
        source: &Path,
        programs: Programs<'_>,
        legacy_login: impl FnOnce() -> Result<bool, String>,
        restart: impl Fn(Option<&str>) -> Result<(), String>,
        start_tray: impl Fn(),
    ) -> Result<bool, String> {
        let data = &upgrade.config.data_dir;
        let recover = || {
            upgrade.recover(
                programs,
                programs,
                |journal| copy_binaries(&journal.join("bin"), programs),
                |permit| restart(Some(permit)),
            )
        };
        recover()?;
        if !different_release(source, programs)? {
            return Ok(false);
        }
        let mut receipt = Receipt::load(data)?;
        verify_installed(programs, &receipt, legacy_login)?;
        let files = programs
            .names
            .map(|name| (Kind::Binary, programs.bin.join(name)));
        let before = release_receipt::snapshot(&files)?;
        if let Err(error) = upgrade.prepare(programs, |stage| {
            let bin = stage.join("bin");
            io_result(create_private_dir(&bin))?;
            copy_binaries(
                programs.bin,
                Programs {
                    bin: &bin,
                    names: programs.names,
                },
            )
        }) {
            if exists(data) {
                recover()?;
            } else if !release_install_ready(upgrade.config) {
                restart(None)?;
            }
            return Err(error);
        }
        let attempt = (|| {
            copy_binaries(source, programs)?;
            let mut process = upgrade.trial(programs)?;
            health(upgrade.config, &mut process)?;
            for ((kind, path), prior) in files.iter().zip(&before) {
                if !receipt.owns(*kind, path, prior) {
                    receipt.observe(*kind, path, None, prior.clone());
                }
            }
            receipt.record(&files, before)?;
            upgrade.commit()?;
            Ok::<_, String>(())
        })();
        if let Err(error) = attempt {
            recover().map_err(|recovery| {
                format!("upgrade failed: {error}; recovery pending: {recovery}")
            })?;
            return Err(format!(
                "upgrade failed: {error}; the previous release was restored"
            ));
        }
        println!("Authenticated daemon health: ready");
        start_tray();
        Ok(true)
    }

    pub(in crate::install) fn regular(path: &Path) -> io::Result<bool> {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() && !linked(&meta) => Ok(true),
            Ok(_) => Err(io::Error::other(format!(
                "{} is not a regular file",
                path.display()
            ))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn linked(meta: &fs::Metadata) -> bool {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
            meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        }
        #[cfg(unix)]
        {
            meta.is_symlink()
        }
    }

    fn copy_binaries(source: &Path, dest: Programs<'_>) -> Result<(), String> {
        for name in dest.names {
            let path = dest.bin.join(name);
            io_result(regular(&path))?;
            let contents = io_result(fs::read(source.join(name)))?;
            #[cfg(unix)]
            io_result(crate::fsutil::write_executable(&path, &contents))?;
            #[cfg(windows)]
            io_result(crate::fsutil::write_atomically(dest.bin, name, &contents))?;
        }
        io_result(sync_dir(dest.bin))
    }

    fn snapshot_state(data: &Path, backup: &Path, receipt_file: &str) -> io::Result<()> {
        create_private_dir(backup)?;
        for name in RUNTIME.iter().copied().chain([receipt_file]) {
            copy_state(&data.join(name), &backup.join(name))?;
        }
        sync_dir(backup)
    }

    fn restore_state(data: &Path, backup: &Path, receipt_file: &str) -> io::Result<()> {
        for name in RUNTIME.iter().copied().chain([receipt_file]) {
            let path = data.join(name);
            if name == crate::capture::vault::VAULT_DIR {
                remove_tree(&path)?;
            } else if regular(&path)? {
                fs::remove_file(&path)?;
            }
            copy_state(&backup.join(name), &path)?;
        }
        sync_dir(data)
    }

    fn copy_state(source: &Path, dest: &Path) -> io::Result<()> {
        let meta = match fs::symlink_metadata(source) {
            Ok(meta) if !linked(&meta) => meta,
            Ok(_) => {
                return Err(io::Error::other(format!(
                    "linked upgrade state: {}",
                    source.display()
                )));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        if meta.is_dir()
            && source.file_name() == Some(std::ffi::OsStr::new(crate::capture::vault::VAULT_DIR))
        {
            create_private_dir(dest)?;
            for entry in fs::read_dir(source)? {
                let entry = entry?;
                copy_state(&entry.path(), &dest.join(entry.file_name()))?;
            }
            return sync_dir(dest);
        }
        if !meta.is_file() {
            return Err(io::Error::other(format!(
                "unexpected upgrade state: {}",
                source.display()
            )));
        }
        let mut input = File::open(source)?;
        #[cfg(windows)]
        let mut output = crate::owner_only::create_new(dest)?;
        #[cfg(unix)]
        let mut output = {
            use std::os::unix::fs::OpenOptionsExt;
            OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(dest)?
        };
        io::copy(&mut input, &mut output)?;
        output.sync_all()
    }

    fn create_private_dir(path: &Path) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(path)
        }
        #[cfg(windows)]
        {
            fs::create_dir(path)
        }
    }

    fn remove_tree(path: &Path) -> io::Result<()> {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() && !linked(&meta) => fs::remove_dir_all(path),
            Ok(_) => Err(io::Error::other(format!(
                "expected a directory at {}",
                path.display()
            ))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn reset_directory(path: &Path) -> io::Result<()> {
        remove_tree(path)?;
        create_private_dir(path)
    }

    fn mark(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
        write_owner_only(dir, name, bytes)?;
        sync_dir(dir)
    }

    fn retire(data: &Path) -> io::Result<()> {
        let retired = data.join(RETIRED);
        remove_tree(&retired)?;
        fs::rename(data.join(JOURNAL), retired)?;
        sync_dir(data)
    }

    fn sync_dir(path: &Path) -> io::Result<()> {
        #[cfg(unix)]
        {
            File::open(path)?.sync_all()
        }
        #[cfg(windows)]
        {
            let _ = path;
            Ok(())
        }
    }

    fn io_result<T>(result: io::Result<T>) -> Result<T, String> {
        result.map_err(|error| format!("cannot save or restore release state: {error}"))
    }
}
