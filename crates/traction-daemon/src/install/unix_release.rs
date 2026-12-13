//! Per-user setup from a verified Unix release archive.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::thread;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use super::autostart::linux;
#[cfg(target_os = "macos")]
use super::autostart::macos;
use super::autostart::{AutostartInstall, TRAY_FILE};
use super::claude_code::ClaudeCodeInstall;
use super::opencode::{OpenCodeInstall, PLUGIN_FILE};
use super::release_receipt::{Kind, Receipt, harness_files, snapshot};
use super::release_upgrade::{self, Programs, Upgrade, install_lock};
use super::settings;
use crate::config::DaemonConfig;
use crate::fsutil::write_executable;
use crate::pause_client::release_install_ready;

#[cfg(target_os = "macos")]
pub mod homebrew;

const EXECUTABLES: [&str; 3] = ["traction", "traction-daemon", TRAY_FILE];
#[cfg(target_os = "linux")]
const INSTALLER: &str = "install-linux";
#[cfg(target_os = "macos")]
const INSTALLER: &str = "install-macos";

pub fn run() -> Result<(), String> {
    let config = user_config()?;
    let _lock = install_lock(&config.data_dir)?;
    #[cfg(target_os = "macos")]
    if config
        .data_dir
        .join(homebrew::RECEIPT)
        .symlink_metadata()
        .is_ok()
    {
        return Err(
            "Traction's per-user setup belongs to Homebrew; use the Homebrew installer".into(),
        );
    }
    let home = config
        .data_dir
        .parent()
        .ok_or("cannot determine home directory")?;
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let source = program.parent().ok_or("cannot find the unpacked archive")?;
    let bin = home.join(".local/bin");
    let programs = Programs {
        bin: &bin,
        names: EXECUTABLES,
    };
    let log = if cfg!(target_os = "linux") {
        "install-linux.log"
    } else {
        "install-macos.log"
    };
    let restart = |permit: Option<&str>| {
        let mut child = release_upgrade::launch(&programs.daemon(), &config.data_dir, log, permit)?;
        release_upgrade::health(&config, &mut child)?;
        start_upgraded_tray(programs, &config);
        Ok(())
    };
    if release_upgrade::shell(
        Upgrade {
            config: &config,
            channel: INSTALLER,
            receipt_file: Receipt::FILE,
            log,
        },
        source,
        programs,
        || legacy_login(programs),
        restart,
        || start_upgraded_tray(programs, &config),
    )? {
        println!("Traction upgraded at {}", bin.display());
        return Ok(());
    }
    let mut receipt = Receipt::load(&config.data_dir)?;
    install_binaries(source, &bin, &mut receipt)?;
    setup_user(&bin, &config, &mut receipt)
}

fn user_config() -> Result<DaemonConfig, String> {
    // SAFETY: geteuid has no arguments and only reads the process credentials.
    if unsafe { libc::geteuid() } == 0 {
        return Err("run the installer as your regular user".into());
    }
    DaemonConfig::default_for_user().map_err(|e| e.to_string())
}

#[cfg(target_os = "linux")]
fn legacy_login(programs: Programs<'_>) -> Result<bool, String> {
    let login = AutostartInstall::for_user().map_err(|e| e.to_string())?;
    Ok(fs::read_to_string(
        login
            .config_home
            .join("systemd/user")
            .join(linux::UNIT_NAME),
    )
    .is_ok_and(|rule| rule == linux::unit_file(&programs.daemon()))
        && fs::read_to_string(
            login
                .config_home
                .join("autostart")
                .join(linux::DESKTOP_NAME),
        )
        .is_ok_and(|rule| rule == linux::desktop_file(&programs.tray())))
}

#[cfg(target_os = "macos")]
fn legacy_login(programs: Programs<'_>) -> Result<bool, String> {
    let login = AutostartInstall::for_user().map_err(|e| e.to_string())?;
    Ok([
        (macos::DAEMON_LABEL, programs.daemon()),
        (macos::TRAY_LABEL, programs.tray()),
    ]
    .into_iter()
    .all(|(label, target)| {
        macos::agent_points_to(
            &login.launch_agents_dir.join(format!("{label}.plist")),
            &target,
        )
    }))
}

fn start_upgraded_tray(programs: Programs<'_>, config: &DaemonConfig) {
    #[cfg(target_os = "linux")]
    start_linux_tray(&programs.tray(), config);
    #[cfg(target_os = "macos")]
    if macos::gui_domain().is_some() {
        let _ = launch(&programs.tray(), &config.data_dir);
    }
}

fn setup_user(bin: &Path, config: &DaemonConfig, receipt: &mut Receipt) -> Result<(), String> {
    let mut autostart = AutostartInstall::for_user().map_err(|e| e.to_string())?;
    autostart.daemon_program = bin.join("traction-daemon");
    autostart.tray_program = bin.join(TRAY_FILE);
    autostart.load = false;
    register_and_start(&autostart, config, receipt)?;

    // Codex uses the daemon's rollout tailer, including for sessions created
    // after setup. There is no Codex configuration step.
    let claude = install_claude(receipt);
    let opencode = install_opencode(receipt);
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
    start_linux_tray(&autostart.tray_program, config);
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
    let report = autostart.install_release_agents(config);
    receipt.record(&login, before)?;
    let report = report.map_err(|e| e.to_string())?;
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
fn start_linux_tray(program: &Path, config: &DaemonConfig) {
    if ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    {
        let tray = launch(program, &config.data_dir).and_then(|mut process| {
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
    let log = if cfg!(target_os = "linux") {
        "install-linux.log"
    } else {
        "install-macos.log"
    };
    release_upgrade::launch(program, data, log, None)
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
    let report = install.run_with(receipt.allowed_changes(&files, &before));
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
    let report = install.run_with(receipt.allowed_changes(&files, &before));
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

fn warnings(warnings: &[String]) {
    for warning in warnings {
        eprintln!("Traction install: {warning}");
    }
}

#[cfg(test)]
mod tests {
    use super::super::release_receipt::Origin;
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
