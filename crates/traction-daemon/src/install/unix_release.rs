//! Per-user setup from a verified Unix release archive.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[cfg(target_os = "linux")]
use super::autostart::linux;
#[cfg(target_os = "macos")]
use super::autostart::macos;
use super::autostart::{AutostartInstall, TRAY_FILE};
use super::claude_code::ClaudeCodeInstall;
use super::opencode::{OpenCodeInstall, PLUGIN_FILE};
use super::{profile, settings};
use crate::claude_code::pause::Command as HarnessCommand;
use crate::config::DaemonConfig;
use crate::fsutil::{write_executable, write_owner_only};
use crate::pause_client::release_install_ready;

const EXECUTABLES: [&str; 3] = ["traction", "traction-daemon", TRAY_FILE];
#[cfg(target_os = "linux")]
const INSTALLER: &str = "install-linux";
#[cfg(target_os = "macos")]
const INSTALLER: &str = "install-macos";
const SCHEMA: u32 = 1;

pub fn run() -> Result<(), String> {
    // SAFETY: geteuid has no arguments and only reads the process credentials.
    if unsafe { libc::geteuid() } == 0 {
        return Err("run the installer as your regular user".into());
    }
    let config = DaemonConfig::default_for_user().map_err(|e| e.to_string())?;
    let home = config
        .data_dir
        .parent()
        .ok_or("cannot determine home directory")?;
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let source = program.parent().ok_or("cannot find the unpacked archive")?;
    let bin = home.join(".local/bin");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&config.data_dir)
        .map_err(|e| format!("cannot create Traction's data folder: {e}"))?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(config.data_dir.join(format!("{INSTALLER}.lock")))
        .map_err(|e| e.to_string())?;
    lock.try_lock()
        .map_err(|e| format!("cannot take the release install lock: {e}"))?;

    let mut receipt = Receipt::load(&config.data_dir)?;
    install_binaries(source, &bin, &mut receipt)?;

    let mut autostart = AutostartInstall::for_user().map_err(|e| e.to_string())?;
    autostart.daemon_program = bin.join("traction-daemon");
    autostart.tray_program = bin.join(TRAY_FILE);
    autostart.load = false;
    register_and_start(&autostart, &config, &mut receipt)?;

    // Codex uses the daemon's rollout tailer, including for sessions created
    // after setup. There is no Codex configuration step.
    let claude = install_claude(&mut receipt);
    let opencode = install_opencode(&mut receipt);
    for result in [&claude, &opencode] {
        if let Err(why) = result {
            eprintln!("Traction install: {why}");
        }
    }
    claude.and(opencode)?;
    println!("Traction installed at {}", bin.display());
    Ok(())
}

#[cfg(target_os = "linux")]
fn register_and_start(
    autostart: &AutostartInstall,
    config: &DaemonConfig,
    receipt: &mut Receipt,
) -> Result<(), String> {
    use std::os::unix::fs::symlink;

    let unit = autostart
        .config_home
        .join("systemd/user")
        .join(linux::UNIT_NAME);
    let desktop = autostart
        .config_home
        .join("autostart")
        .join(linux::DESKTOP_NAME);
    let wants = unit
        .with_file_name("default.target.wants")
        .join(linux::UNIT_NAME);
    check_login_link(&wants, &unit)?;
    let login = [
        (Kind::LoginFile, unit.clone()),
        (Kind::LoginFile, desktop),
        (Kind::LoginLink, wants.clone()),
    ];
    let before = snapshot(&login)?;
    let report = autostart.install().map_err(|e| e.to_string())?;
    print!("{report}");
    warnings(&report.warnings);

    let already_running = release_install_ready(config);
    let service = linux::enable(!already_running);
    if let Err(why) = &service {
        eprintln!("Traction install: {why}; using the current session if needed");
        // `systemctl --user` can be unavailable in a headless session. Install
        // the same WantedBy link for the next systemd user login.
        if fs::symlink_metadata(&wants).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
            fs::create_dir_all(wants.parent().expect("wants has a parent"))
                .and_then(|()| symlink(&unit, &wants))
                .map_err(|e| format!("cannot enable the daemon at login: {e}"))?;
        }
    }
    receipt.record(&login, before)?;

    let child = if !already_running && service.is_err() {
        Some(launch(&autostart.daemon_program, &config.data_dir)?)
    } else {
        None
    };
    wait_for_health(config, child)?;
    start_linux_tray(autostart, config);
    Ok(())
}

#[cfg(target_os = "macos")]
fn register_and_start(
    autostart: &AutostartInstall,
    config: &DaemonConfig,
    receipt: &mut Receipt,
) -> Result<(), String> {
    let [daemon, tray] = [macos::DAEMON_LABEL, macos::TRAY_LABEL]
        .map(|label| autostart.launch_agents_dir.join(format!("{label}.plist")));
    let login = [
        (Kind::LoginFile, daemon.clone()),
        (Kind::LoginFile, tray.clone()),
    ];
    let before = snapshot(&login)?;
    let report = autostart
        .install_release_agents(config)
        .map_err(|e| e.to_string())?;
    receipt.record(&login, before)?;
    print!("{report}");
    warnings(&report.warnings);

    let already_running = release_install_ready(config);
    if let Some(domain) = macos::gui_domain() {
        if !already_running {
            macos::start_agent(&domain, macos::DAEMON_LABEL, &daemon)?;
        }
        wait_for_health(config, None)?;
        macos::start_agent(&domain, macos::TRAY_LABEL, &tray)
    } else {
        eprintln!(
            "Traction install: no macOS GUI session; the Tray Helper starts at the next GUI login"
        );
        let child = if already_running {
            None
        } else {
            Some(launch(&autostart.daemon_program, &config.data_dir)?)
        };
        wait_for_health(config, child)
    }
}

fn wait_for_health(config: &DaemonConfig, mut child: Option<Child>) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !release_install_ready(config) {
        if let Some(process) = &mut child
            && let Some(status) = process.try_wait().map_err(|e| e.to_string())?
        {
            return Err(format!(
                "daemon exited ({status}); see ~/.traction/{INSTALLER}.log"
            ));
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "daemon did not answer its authenticated health check; check the login agent or ~/.traction/{INSTALLER}.log"
            ));
        }
        thread::sleep(Duration::from_millis(50));
    }
    println!("Authenticated daemon health: ready");
    Ok(())
}

#[cfg(target_os = "linux")]
fn start_linux_tray(autostart: &AutostartInstall, config: &DaemonConfig) {
    if ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    {
        let tray = launch(&autostart.tray_program, &config.data_dir).and_then(|mut process| {
            thread::sleep(Duration::from_millis(100));
            match process.try_wait().map_err(|e| e.to_string())? {
                Some(status) if !status.success() => Err(format!("Tray Helper exited ({status})")),
                _ => Ok(()),
            }
        });
        if let Err(why) = tray {
            eprintln!("Traction install: {why}; see ~/.traction/{INSTALLER}.log");
        }
    }
}

fn install_binaries(source: &Path, bin: &Path, receipt: &mut Receipt) -> Result<(), String> {
    let binaries = EXECUTABLES.map(|name| (Kind::Binary, bin.join(name)));
    let mut copies = Vec::new();
    for ((_, path), name) in binaries.iter().zip(EXECUTABLES) {
        let input =
            fs::read(source.join(name)).map_err(|e| format!("cannot read packaged {name}: {e}"))?;
        match fs::symlink_metadata(path) {
            Ok(meta)
                if meta.is_file()
                    && meta.permissions().mode() & 0o111 != 0
                    && fs::read(path).is_ok_and(|bytes| bytes == input) => {}
            Ok(_) => {
                return Err(format!(
                    "{} already exists with different contents or permissions",
                    path.display()
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                copies.push((path, input));
            }
            Err(e) => return Err(format!("cannot inspect {}: {e}", path.display())),
        }
    }
    let before = snapshot(&binaries)?;
    fs::create_dir_all(bin).map_err(|e| e.to_string())?;
    let result = copies.into_iter().try_for_each(|(path, input)| {
        write_executable(path, &input)
            .map_err(|e| format!("cannot install {}: {e}", path.display()))
    });
    receipt.record(&binaries, before)?;
    result
}

fn launch(program: &Path, data: &Path) -> Result<Child, String> {
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(data.join(format!("{INSTALLER}.log")))
        .map_err(|e| e.to_string())?;
    Command::new(program)
        .current_dir(data)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log)
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", program.display()))
}

#[cfg(target_os = "linux")]
fn check_login_link(path: &Path, unit: &Path) -> Result<(), String> {
    match fs::read_link(path) {
        Ok(target) => {
            let target = path.parent().expect("login link has a parent").join(target);
            if crate::paths::canonical_or_lexical(&target)
                != crate::paths::canonical_or_lexical(unit)
            {
                return Err(format!("{} points to another service", path.display()));
            }
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot inspect {}: {e}", path.display())),
    }
}

fn detected(program: &str, config_dir: &Path) -> bool {
    config_dir.is_dir()
        || std::env::var_os("PATH").is_some_and(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                dir.is_absolute()
                    && fs::metadata(dir.join(program))
                        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            })
        })
}

fn install_claude(receipt: &mut Receipt) -> Result<(), String> {
    let mut install = ClaudeCodeInstall::for_user().map_err(|e| e.to_string())?;
    let config_dir = install
        .settings
        .parent()
        .ok_or("cannot determine Claude Code config folder")?;
    if !detected("claude", config_dir) {
        return Ok(());
    }
    use_login_profile(&mut install.profiles, &receipt.dir);
    let mut files = harness_files(&install.commands_dir(), &install.profiles);
    files.push((Kind::ClaudeHooks, install.settings.clone()));
    let backup = config_dir.join(format!("settings.json{}", settings::BACKUP_SUFFIX));
    files.push((Kind::ClaudeBackup, backup));
    let before = snapshot(&files)?;
    let report = install.run();
    receipt.record(&files, before)?;
    print!("{}", report.map_err(|e| e.to_string())?);
    Ok(())
}

fn install_opencode(receipt: &mut Receipt) -> Result<(), String> {
    let mut install = OpenCodeInstall::for_user().map_err(|e| e.to_string())?;
    if !detected("opencode", &install.config_dir) {
        return Ok(());
    }
    use_login_profile(&mut install.profiles, &receipt.dir);
    let mut files = harness_files(&install.config_dir.join("command"), &install.profiles);
    files.push((
        Kind::OpenCodePlugin,
        install.plugins_dir().join(PLUGIN_FILE),
    ));
    let before = snapshot(&files)?;
    let report = install.run();
    receipt.record(&files, before)?;
    print!("{}", report.map_err(|e| e.to_string())?);
    Ok(())
}

#[cfg(target_os = "linux")]
fn use_login_profile(profiles: &mut Vec<PathBuf>, data_dir: &Path) {
    let home = data_dir.parent().expect("data folder is below home");
    // Bash uses the first of these login profiles that exists. A minimal
    // profile may have no interactive shell files for the installers to find.
    let login_profile = [".bash_profile", ".bash_login", ".profile"]
        .into_iter()
        .map(|name| home.join(name))
        .find(|path| path.is_file())
        .or_else(|| profiles.is_empty().then(|| home.join(".profile")));
    if let Some(path) = login_profile
        && !profiles.contains(&path)
    {
        profiles.push(path);
    }
}

#[cfg(target_os = "macos")]
fn use_login_profile(profiles: &mut Vec<PathBuf>, data_dir: &Path) {
    let home = data_dir.parent().expect("data folder is below home");
    let shell = std::env::var_os("SHELL");
    let login = match shell
        .as_deref()
        .and_then(|path| Path::new(path).file_name())
        .and_then(|name| name.to_str())
    {
        Some("bash") => [".bash_profile", ".bash_login", ".profile"]
            .into_iter()
            .map(|name| home.join(name))
            .find(|path| path.is_file())
            .unwrap_or_else(|| home.join(".bash_profile")),
        Some("zsh") | None => {
            let zdotdir = std::env::var_os("ZDOTDIR")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute());
            zdotdir.as_deref().unwrap_or(home).join(".zshrc")
        }
        _ => return,
    };
    if !profiles.contains(&login) {
        profiles.push(login);
    }
}

fn harness_files(commands: &Path, profiles: &[PathBuf]) -> Vec<Candidate> {
    HarnessCommand::ALL
        .iter()
        .map(|command| (Kind::Command, commands.join(command.file_name)))
        .chain(
            profiles
                .iter()
                .cloned()
                .map(|path| (Kind::TokenBlock, path)),
        )
        .collect()
}

fn warnings(warnings: &[String]) {
    for warning in warnings {
        eprintln!("Traction install: {warning}");
    }
}

type Candidate = (Kind, PathBuf);

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Binary,
    LoginFile,
    LoginLink,
    ClaudeHooks,
    ClaudeBackup,
    Command,
    #[serde(rename = "opencode_plugin", alias = "open_code_plugin")]
    OpenCodePlugin,
    TokenBlock,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Origin {
    Created,
    PreExisting,
    Modified,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct Fingerprint {
    target: PathBuf,
    sha256: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    kind: Kind,
    path: PathBuf,
    origin: Origin,
    fingerprint: Fingerprint,
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    #[serde(skip)]
    dir: PathBuf,
    schema: u32,
    version: String,
    entries: Vec<Entry>,
}

impl Receipt {
    #[cfg(target_os = "linux")]
    const FILE: &str = "install-linux.json";
    #[cfg(target_os = "macos")]
    const FILE: &str = "install-macos.json";

    fn load(dir: &Path) -> Result<Self, String> {
        let version = env!("CARGO_PKG_VERSION");
        let mut receipt = match fs::read(dir.join(Self::FILE)) {
            Ok(bytes) => serde_json::from_slice::<Self>(&bytes)
                .map_err(|e| format!("invalid {}: {e}", Self::FILE))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self {
                dir: dir.to_owned(),
                schema: SCHEMA,
                version: version.to_owned(),
                entries: Vec::new(),
            },
            Err(e) => return Err(format!("cannot read {}: {e}", Self::FILE)),
        };
        if receipt.schema != SCHEMA || receipt.version != version {
            return Err(format!(
                "existing {} is for a different installer or release version",
                Self::FILE
            ));
        }
        receipt.dir = dir.to_owned();
        Ok(receipt)
    }

    fn record(
        &mut self,
        files: &[Candidate],
        before: Vec<Option<Fingerprint>>,
    ) -> Result<(), String> {
        for (((kind, path), before), after) in files.iter().zip(before).zip(snapshot(files)?) {
            let index = self
                .entries
                .iter()
                .position(|entry| entry.kind == *kind && entry.path == *path);
            let previous = index.map(|index| self.entries.remove(index));
            if let Some(fingerprint) = after {
                let origin = match before {
                    Some(old)
                        if previous
                            .as_ref()
                            .is_some_and(|entry| entry.fingerprint == old) =>
                    {
                        previous.expect("matching receipt entry").origin
                    }
                    None => Origin::Created,
                    Some(old) if old == fingerprint && previous.is_none() => Origin::PreExisting,
                    Some(_) => Origin::Modified,
                };
                let entry = Entry {
                    kind: *kind,
                    path: path.clone(),
                    origin,
                    fingerprint,
                };
                self.entries
                    .insert(index.unwrap_or(self.entries.len()), entry);
            }
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        write_owner_only(&self.dir, Self::FILE, &bytes)
            .map_err(|e| format!("cannot write {}: {e}", Self::FILE))
    }
}

fn snapshot(files: &[Candidate]) -> Result<Vec<Option<Fingerprint>>, String> {
    files
        .iter()
        .map(|(kind, path)| {
            fingerprint(*kind, path).map_err(|e| format!("cannot inspect {}: {e}", path.display()))
        })
        .collect()
}

fn fingerprint(kind: Kind, path: &Path) -> io::Result<Option<Fingerprint>> {
    if kind == Kind::LoginLink {
        return match fs::read_link(path) {
            Ok(target) => Ok(Some(Fingerprint {
                target,
                sha256: None,
            })),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        };
    }
    let target = match fs::canonicalize(path) {
        Ok(target) if target.is_file() => target,
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a regular file",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if kind == Kind::ClaudeBackup {
        // The existing backup can hold the user's original credentials.
        return Ok(Some(Fingerprint {
            target,
            sha256: None,
        }));
    }
    let bytes = fs::read(&target)?;
    let fragment = match kind {
        Kind::TokenBlock => token_blocks(&bytes),
        Kind::ClaudeHooks => claude_hooks(&bytes),
        _ => Some(bytes),
    };
    Ok(fragment.map(|bytes| Fingerprint {
        target,
        sha256: Some(
            Sha256::digest(bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        ),
    }))
}

fn token_blocks(bytes: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut inside = false;
    let mut block = Vec::new();
    for line in text.lines() {
        inside |= line.trim() == profile::BLOCK_START;
        if inside {
            block.extend_from_slice(line.as_bytes());
            block.push(b'\n');
            inside = line.trim() != profile::BLOCK_END;
        }
    }
    (!block.is_empty()).then_some(block)
}

fn claude_hooks(bytes: &[u8]) -> Option<Vec<u8>> {
    let settings = serde_json::from_slice::<serde_json::Value>(bytes).ok()?;
    let mut hooks = Vec::new();
    for (event, groups) in settings.get("hooks")?.as_object()? {
        for group in groups.as_array().into_iter().flatten() {
            for hook in group["hooks"].as_array().into_iter().flatten() {
                if hook["url"].as_str().is_some_and(settings::is_traction_url) {
                    hooks.push((event, &group["matcher"], hook));
                }
            }
        }
    }
    (!hooks.is_empty()).then(|| serde_json::to_vec(&hooks).expect("hooks serialize"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipt_preserves_ownership_on_retry_and_marks_user_edits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let files = [(Kind::ClaudeHooks, path.clone())];
        let mut receipt = Receipt::load(dir.path()).unwrap();
        let original = br#"{"env":{"KEY":"original-secret-canary"}}"#;
        fs::write(&path, original).unwrap();
        let before = snapshot(&files).unwrap();
        let merged = settings::merge(Some(original), 41937).unwrap();
        fs::write(&path, &merged).unwrap();
        receipt.record(&files, before).unwrap();
        assert!(matches!(receipt.entries[0].origin, Origin::Created));

        let mut updated: serde_json::Value = serde_json::from_slice(&merged).unwrap();
        updated["env"]["KEY"] = "user-only-change".into();
        fs::write(&path, serde_json::to_vec(&updated).unwrap()).unwrap();
        let mut receipt = Receipt::load(dir.path()).unwrap();
        receipt.record(&files, snapshot(&files).unwrap()).unwrap();
        assert_eq!(receipt.entries.len(), 1);
        assert!(matches!(receipt.entries[0].origin, Origin::Created));

        updated["hooks"]["SessionStart"][0]["hooks"][0]["timeout"] = 2.into();
        fs::write(&path, serde_json::to_vec(&updated).unwrap()).unwrap();
        let before = snapshot(&files).unwrap();
        fs::write(&path, merged).unwrap();
        receipt.record(&files, before).unwrap();
        assert!(matches!(receipt.entries[0].origin, Origin::Modified));
        let saved = fs::read_to_string(dir.path().join(Receipt::FILE)).unwrap();
        assert!(!saved.contains("original-secret-canary"));
        assert!(!saved.contains("user-only-change"));
        assert!(!saved.contains("TRACTION_TOKEN"));
    }

    #[test]
    fn foreign_binary_conflict_leaves_all_executables_unmodified() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("archive");
        let bin = dir.path().join("bin");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&bin).unwrap();
        for name in EXECUTABLES {
            fs::write(source.join(name), b"archive executable").unwrap();
        }
        let foreign = bin.join(TRAY_FILE);
        fs::write(&foreign, b"existing tray executable").unwrap();
        let mut receipt = Receipt::load(dir.path()).unwrap();
        assert!(install_binaries(&source, &bin, &mut receipt).is_err());
        assert!(!bin.join("traction").exists());
        assert_eq!(fs::read(foreign).unwrap(), b"existing tray executable");
        assert!(!dir.path().join(Receipt::FILE).exists());
    }
}
