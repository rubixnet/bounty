//! Per-user setup from a verified Windows x64 release archive.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Child;

use windows_sys::Win32::UI::WindowsAndMessaging::GetShellWindow;

use super::autostart::windows::{
    DAEMON_EXE, DAEMON_VALUE, RUN_KEY, TRAY_EXE, TRAY_VALUE, registry, run_value,
};
use super::claude_code::ClaudeCodeInstall;
use super::opencode::{OpenCodeInstall, PLUGIN_FILE};
use super::release_receipt::{Fingerprint, Kind, Receipt, harness_files, snapshot};
use super::release_upgrade::{self, Programs, Upgrade, install_lock};
use super::settings::BACKUP_SUFFIX;
use super::user_env::{ENVIRONMENT_KEY, TOKEN_VAR, set_token};
use crate::config::DaemonConfig;
use crate::fsutil::write_atomically;
use crate::pause_client::release_install_ready;
use crate::token::TOKEN_FILE;

const EXECUTABLES: [&str; 3] = ["traction.exe", DAEMON_EXE, TRAY_EXE];
const LOG: &str = "install-windows.log";

pub fn run() -> Result<(), String> {
    let config = DaemonConfig::default_for_user().map_err(|e| e.to_string())?;
    let home = config
        .data_dir
        .parent()
        .ok_or("cannot determine user profile")?;
    let bin = home.join(".local").join("bin");
    let login = [(DAEMON_VALUE, DAEMON_EXE), (TRAY_VALUE, TRAY_EXE)]
        .map(|(name, program)| (name, run_value(&bin.join(program))));
    for (name, command) in &login {
        if command.encode_utf16().count() >= 260 {
            return Err(format!(
                "the installed path is too long for the Windows {name} login entry"
            ));
        }
    }
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    let source = executable
        .parent()
        .ok_or("cannot find the unpacked archive")?;
    let _lock = install_lock(&config.data_dir)?;
    let programs = Programs {
        bin: &bin,
        names: EXECUTABLES,
    };
    let restart = |permit: Option<&str>| {
        let mut child = release_upgrade::launch(&programs.daemon(), &config.data_dir, LOG, permit)?;
        release_upgrade::health(&config, &mut child)?;
        start_tray(&programs.tray(), &config.data_dir);
        Ok(())
    };
    let legacy_login = || {
        for (name, command) in &login {
            if registry::state(RUN_KEY, name, command).map_err(|e| e.to_string())?
                != registry::ValueState::Matching
            {
                return Ok(false);
            }
        }
        Ok(true)
    };
    if release_upgrade::shell(
        Upgrade {
            config: &config,
            channel: "install-windows",
            receipt_file: Receipt::FILE,
            log: LOG,
        },
        source,
        programs,
        legacy_login,
        restart,
        || start_tray(&programs.tray(), &config.data_dir),
    )? {
        println!("Traction upgraded at {}", bin.display());
        return Ok(());
    }
    let mut receipt = Receipt::load(&config.data_dir)?;
    install_binaries(source, &bin, &mut receipt)?;

    for (name, command) in login {
        register(
            &mut receipt,
            Kind::LoginValue,
            RUN_KEY,
            name,
            &command,
            || registry::set(RUN_KEY, name, &command),
        )?;
    }

    wait_for_health(&bin.join(DAEMON_EXE), &config)?;
    start_tray(&bin.join(TRAY_EXE), &config.data_dir);

    let token = fs::read_to_string(config.data_dir.join(TOKEN_FILE))
        .map_err(|_| "cannot read the local daemon token")?;
    register(
        &mut receipt,
        Kind::TokenValue,
        ENVIRONMENT_KEY,
        TOKEN_VAR,
        token.trim(),
        || set_token(&config.data_dir, ENVIRONMENT_KEY),
    )?;

    // The daemon discovers Codex rollouts itself. There is no Codex configuration to write.
    let claude = install_claude(&bin, &mut receipt);
    let opencode = install_opencode(&bin, &mut receipt);
    claude.and(opencode)?;
    println!("Traction installed at {}", bin.display());
    Ok(())
}

fn install_binaries(source: &Path, bin: &Path, receipt: &mut Receipt) -> Result<(), String> {
    let files = EXECUTABLES.map(|name| (Kind::Binary, bin.join(name)));
    let mut copies = Vec::new();
    for ((_, path), name) in files.iter().zip(EXECUTABLES) {
        let bytes =
            fs::read(source.join(name)).map_err(|e| format!("cannot read packaged {name}: {e}"))?;
        match fs::symlink_metadata(path) {
            Ok(meta)
                if meta.is_file() && fs::read(path).is_ok_and(|existing| existing == bytes) => {}
            Ok(_) => {
                return Err(format!(
                    "{} already exists with different contents or type",
                    path.display()
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                copies.push((path, name, bytes))
            }
            Err(error) => return Err(format!("cannot inspect {}: {error}", path.display())),
        }
    }
    let before = snapshot(&files)?;
    fs::create_dir_all(bin).map_err(|e| e.to_string())?;
    let result = copies.into_iter().try_for_each(|(path, name, bytes)| {
        let stage = format!(".{name}.stage-{}", std::process::id());
        write_atomically(bin, &stage, &bytes)?;
        // Publish the completed file atomically without replacing an existing path.
        let staged = bin.join(stage);
        let result = fs::hard_link(&staged, path);
        let _ = fs::remove_file(staged);
        result
    });
    receipt.record(&files, before)?;
    result.map_err(|e| format!("cannot install the release binaries: {e}"))
}

fn register(
    receipt: &mut Receipt,
    kind: Kind,
    key: &str,
    name: &str,
    expected: &str,
    create: impl FnOnce() -> io::Result<()>,
) -> Result<(), String> {
    use registry::ValueState;

    let path = PathBuf::from(format!(r"HKCU\{key}\{name}"));
    let error = |error| format!("cannot update {}: {error}", path.display());
    let state = registry::state(key, name, expected).map_err(error)?;
    let fingerprint = |state| match state {
        ValueState::Missing => None,
        ValueState::Matching => Some(Fingerprint::new(path.clone(), Some(expected.as_bytes()))),
        ValueState::Different => Some(Fingerprint::new(path.clone(), None)),
    };

    let after = match state {
        ValueState::Missing => {
            create().map_err(error)?;
            registry::state(key, name, expected).map_err(error)?
        }
        ValueState::Matching => state,
        ValueState::Different => {
            eprintln!("Traction install: keeping existing {}", path.display());
            state
        }
    };
    receipt.observe(kind, &path, fingerprint(state), fingerprint(after));
    receipt.save()
}

fn launch(program: &Path, data: &Path) -> Result<Child, String> {
    release_upgrade::launch(program, data, LOG, None)
}

fn wait_for_health(program: &Path, config: &DaemonConfig) -> Result<(), String> {
    if !release_install_ready(config) {
        let mut child = launch(program, &config.data_dir)?;
        release_upgrade::health(config, &mut child)
            .map_err(|error| format!("{error}; see ~/.traction/{LOG}"))?;
    }
    println!("Authenticated daemon health: ready");
    Ok(())
}

fn start_tray(program: &Path, data: &Path) {
    // SAFETY: GetShellWindow takes no arguments and only queries the current desktop.
    if unsafe { GetShellWindow() }.is_null() {
        println!("Tray Helper registered for the next Windows desktop login");
        return;
    }

    // The Tray Helper's own lock makes a second launch a no-op.
    if let Err(error) = launch(program, data) {
        eprintln!("Traction install: {error}; see ~/.traction/{LOG}");
    }
}

fn harness_program(bin: &Path, name: &str) -> PathBuf {
    let paths = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&paths)
        .filter(|path| path.is_absolute())
        .chain([bin.to_owned()])
        .flat_map(|dir| ["exe", "cmd", "bat"].map(|ext| dir.join(format!("{name}.{ext}"))))
        .find(|path| path.is_file())
        .unwrap_or_else(|| bin.join(format!("{name}.exe")))
}

fn install_claude(bin: &Path, receipt: &mut Receipt) -> Result<(), String> {
    let mut install = ClaudeCodeInstall::for_user().map_err(|e| e.to_string())?;
    let dir = install
        .settings
        .parent()
        .ok_or("cannot determine Claude Code config folder")?;
    install.claude_program = harness_program(bin, "claude");
    if !dir.is_dir() && !install.claude_program.is_file() {
        return Ok(());
    }
    let mut files = harness_files(&install.commands_dir(), &install.profiles);
    files.push((Kind::ClaudeHooks, install.settings.clone()));
    // The backup may hold user configuration. The receipt records only its path.
    files.push((
        Kind::ClaudeBackup,
        dir.join(format!("settings.json{BACKUP_SUFFIX}")),
    ));
    let before = snapshot(&files)?;
    let result = install.run_with(receipt.allowed_changes(&files, &before), None);
    receipt.record(&files, before)?;
    print!("{}", result.map_err(|e| e.to_string())?);
    Ok(())
}

fn install_opencode(bin: &Path, receipt: &mut Receipt) -> Result<(), String> {
    let mut install = OpenCodeInstall::for_user().map_err(|e| e.to_string())?;
    install.opencode_program = harness_program(bin, "opencode");
    if !install.config_dir.is_dir() && !install.opencode_program.is_file() {
        return Ok(());
    }
    let mut files = harness_files(&install.config_dir.join("command"), &install.profiles);
    files.push((
        Kind::OpenCodePlugin,
        install.plugins_dir().join(PLUGIN_FILE),
    ));
    let before = snapshot(&files)?;
    let result = install.run_with(receipt.allowed_changes(&files, &before), None);
    receipt.record(&files, before)?;
    print!("{}", result.map_err(|e| e.to_string())?);
    Ok(())
}
