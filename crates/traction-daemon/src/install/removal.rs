//! Plan and remove a packaged, per-user installation from its ownership receipt.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::autostart::{AutostartInstall, TRAY_FILE};
use super::claude_code::ClaudeCodeInstall;
use super::opencode::{OpenCodeInstall, PLUGIN_FILE};
use super::release_process;
use super::release_receipt::{self, Entry, Fingerprint, Kind, Origin, Receipt};
use super::{profile, release_upgrade, settings};
use crate::config::DaemonConfig;

mod purge;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
const BINARIES: [&str; 3] = ["traction.exe", "traction-daemon.exe", TRAY_FILE];
#[cfg(not(windows))]
const BINARIES: [&str; 3] = ["traction", "traction-daemon", TRAY_FILE];

pub use purge::run as run_purge;

pub fn run(config: DaemonConfig, dry_run: bool) -> Result<(), String> {
    uninstall(config, dry_run, false)
}

#[cfg(target_os = "macos")]
pub(super) fn homebrew_setup(config: DaemonConfig) -> Result<(), String> {
    uninstall(config, false, true)
}

fn uninstall(mut config: DaemonConfig, dry_run: bool, setup_only: bool) -> Result<(), String> {
    // Resolve a custom data directory once so a symlink or junction cannot
    // point the installer and daemon locks at different installations.
    if let Some(dir) = config
        .data_dir
        .canonicalize()
        .map(Some)
        .or_else(absent)
        .map_err(|e| e.to_string())?
    {
        config.data_dir = dir;
    }
    let data = config.data_dir.as_path();
    let plan = Plan::inspect(data, setup_only)?;
    if dry_run || plan.receipt.is_none() {
        plan.describe(dry_run, false);
        return Ok(());
    }

    let _installer = release_upgrade::lifecycle_lock(data)?;
    // Read again after acquiring the installer's lock, so an upgrade cannot
    // change the receipt or executable out from under this operation.
    let plan = Plan::inspect(data, setup_only)?;
    plan.describe(false, false);
    plan.apply(&config, None)
}

struct Plan {
    receipt: Option<Receipt>,
    remove: Vec<usize>,
    keep: Vec<String>,
    programs: [Option<PathBuf>; 2],
    #[cfg(target_os = "macos")]
    remove_package: bool,
}

impl Plan {
    fn inspect(data: &Path, _setup_only: bool) -> Result<Self, String> {
        let receipt = load(data, Receipt::FILE)?;
        #[cfg(target_os = "macos")]
        let receipt = {
            let homebrew = load(data, Receipt::HOMEBREW_FILE)?;
            if _setup_only {
                homebrew
            } else if homebrew.is_some() && receipt.is_some() {
                return Err("both the shell and Homebrew claim this installation; resolve the receipts before removing either".into());
            } else {
                homebrew.or(receipt)
            }
        };
        let mut plan = Self {
            receipt,
            remove: Vec::new(),
            keep: Vec::new(),
            programs: [None, None],
            #[cfg(target_os = "macos")]
            remove_package: false,
        };

        if let Some(receipt) = &plan.receipt {
            if release_upgrade::journal(data).symlink_metadata().is_ok() {
                return Err("a Traction upgrade is pending; rerun the release installer to recover before uninstalling".into());
            }
            for (index, entry) in receipt.entries.iter().enumerate() {
                match decision(entry) {
                    Decision::Remove => {
                        plan.remove.push(index);
                        if entry.kind == Kind::Binary {
                            for (name, program) in BINARIES[1..].iter().zip(&mut plan.programs) {
                                if entry.path.file_name().is_some_and(|file| file == *name) {
                                    if program.is_some() {
                                        return Err(format!(
                                            "the receipt lists more than one {name}"
                                        ));
                                    }
                                    *program = Some(entry.path.clone());
                                }
                            }
                        }
                    }
                    Decision::Keep(reason) => {
                        plan.keep
                            .push(format!("{} ({reason})", entry.path.display()));
                    }
                    Decision::RemoveUneditedHooks => {
                        plan.remove.push(index);
                        plan.keep.push(format!(
                            "{} (edited or ambiguous Claude Code hooks)",
                            entry.path.display()
                        ));
                    }
                    Decision::Absent => {}
                }
            }
            #[cfg(target_os = "macos")]
            if let Some(package) = &receipt.homebrew {
                if receipt
                    .entries
                    .iter()
                    .any(|entry| entry.kind == Kind::Binary)
                {
                    return Err("the Homebrew receipt also claims standalone binaries".into());
                }
                plan.remove_package = !_setup_only && package.installed()?;
                for (name, program) in BINARIES[1..].iter().zip(&mut plan.programs) {
                    let path = package.directory.join(name);
                    if !package.directory.is_absolute()
                        || path.canonicalize().is_ok_and(|canonical| canonical != path)
                    {
                        return Err("the Homebrew receipt points to a redirected package".into());
                    }
                    if release_upgrade::regular(&path).map_err(|e| e.to_string())? {
                        *program = Some(path);
                    }
                }
            }
        }

        plan.inspect_legacy();
        plan.keep.sort_unstable();
        plan.keep.dedup();
        Ok(plan)
    }

    fn describe(&self, dry_run: bool, purge: bool) {
        if dry_run {
            println!("Traction uninstall preview");
        }
        if self.receipt.is_none() {
            println!("No packaged Traction installation receipt found.");
        }
        for (program, action) in self
            .programs
            .iter()
            .zip(["Stop and flush daemon", "Stop Tray Helper"])
        {
            if let Some(path) = program {
                println!("{action} if running: {}", path.display());
            }
        }
        for entry in self.entries() {
            let action = match entry.kind {
                Kind::ClaudeHooks => "Remove owned Claude Code hooks from",
                Kind::TokenBlock => "Remove owned token block from",
                #[cfg(not(windows))]
                Kind::LoginFile | Kind::LoginLink => "Disable and remove login entry",
                #[cfg(windows)]
                Kind::LoginValue => "Disable and remove login entry",
                _ => "Remove",
            };
            println!("{action}: {}", entry.path.display());
        }
        #[cfg(target_os = "macos")]
        if self.remove_package {
            println!(
                "Remove package through Homebrew: brew uninstall --cask rubixnet/traction/traction"
            );
        }
        if let Some(receipt) = &self.receipt {
            println!(
                "Remove installer receipt after cleanup: {}",
                receipt.path().display()
            );
        }
        for item in &self.keep {
            println!("Keep (review manually): {item}");
        }
        if !purge {
            println!("Keep local history, Vault, device identity, Pairing and exports.");
        }
    }

    fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.remove.iter().filter_map(|index| {
            self.receipt
                .as_ref()
                .map(|receipt| &receipt.entries[*index])
        })
    }

    fn apply(&self, config: &DaemonConfig, purge: Option<&purge::Purge>) -> Result<(), String> {
        release_upgrade::regular(&config.data_dir.join(crate::lock::LOCK_FILE))
            .map_err(|e| e.to_string())?;
        let [daemon, tray] = &self.programs;
        if let Some(path) = daemon {
            release_process::stop_for_uninstall(config, path)?;
        }
        let daemon_lock = crate::lock::InstanceLock::acquire(&config.data_dir).map_err(|error| {
            match error {
                crate::lock::LockError::AlreadyRunning => {
                    "a daemon still holds the selected data directory; stop it gracefully before retrying".into()
                }
                crate::lock::LockError::Io(error) => format!("cannot check the daemon lock: {error}"),
            }
        })?;
        if let Some(path) = tray {
            release_process::stop_tray(path)?;
        }

        #[cfg(target_os = "macos")]
        self.unload_agents()?;

        // Disable login before removing integrations. Keep the CLI until all
        // other fallible removals are complete so it can retry an interruption.
        for entry in self.entries().filter(|entry| is_login(entry.kind)) {
            remove_entry(entry)?;
        }
        #[cfg(target_os = "linux")]
        if self.entries().any(|entry| is_login(entry.kind))
            && let Err(error) =
                super::autostart::run_tool("systemctl", &["--user", "daemon-reload"])
        {
            eprintln!("Traction uninstall: user systemd reload unavailable ({error})");
        }
        for entry in self
            .entries()
            .filter(|entry| !is_login(entry.kind) && entry.kind != Kind::Binary)
        {
            remove_entry(entry)?;
        }
        if let Some(purge) = purge {
            let removed = purge.erase(&config.data_dir, &daemon_lock)?;
            self.remove_package_files()
                .and_then(|()| purge.finish(&config.data_dir, removed).map_err(|e| e.to_string()))
                .map_err(|e| format!(
                    "uninstall incomplete after {removed} local file(s) removed: {e}. Retry with the same flags using a verified unpacked release if necessary."
                ))?;
            println!("Traction removal complete.");
        } else {
            self.remove_package_files()?;
            println!("Traction removal complete. Local data was kept.");
        }
        Ok(())
    }

    fn remove_package_files(&self) -> Result<(), String> {
        let Some(receipt) = &self.receipt else {
            return Ok(());
        };
        let current = std::env::current_exe()
            .and_then(fs::canonicalize)
            .map_err(|e| e.to_string())?;
        let mut self_binary = None;
        for entry in self.entries().filter(|entry| entry.kind == Kind::Binary) {
            if entry.fingerprint.target == current {
                self_binary = Some(entry);
            } else {
                remove_entry(entry)?;
            }
        }
        if let Some(entry) = self_binary {
            remove_entry(entry)?;
        }
        #[cfg(target_os = "macos")]
        if self.remove_package {
            super::unix_release::homebrew::remove_package()?;
        }
        fs::remove_file(receipt.path())
            .map_err(|e| format!("cannot remove the installer receipt: {e}"))?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn unload_agents(&self) -> Result<(), String> {
        use super::autostart::{macos, run_tool};
        use super::unix_release::homebrew::registered_service;

        if let Some(domain) = macos::gui_domain() {
            for (label, program) in [macos::DAEMON_LABEL, macos::TRAY_LABEL]
                .into_iter()
                .zip(&self.programs)
            {
                let Some(program) = program else { continue };
                let expected = format!("{label}.plist");
                if let Some(entry) = self.entries().find(|entry| {
                    entry.kind == Kind::LoginFile
                        && entry
                            .path
                            .file_name()
                            .is_some_and(|name| name == expected.as_str())
                }) && let Some(service) =
                    registered_service(&domain, label, &entry.path, program)?
                {
                    run_tool("/bin/launchctl", &["bootout", &service])?;
                }
            }
        }
        Ok(())
    }

    fn inspect_legacy(&mut self) {
        let Some(home) = std::env::home_dir().filter(|home| home.is_absolute()) else {
            return;
        };
        let mut candidates = Vec::new();
        candidates.extend(BINARIES.map(|name| (Kind::Binary, home.join(".local/bin").join(name))));
        if let Ok(login) = AutostartInstall::for_user() {
            login_candidates(&login, &mut candidates);
        }
        let profiles = profile::default_profiles(&home);
        candidates.extend(
            profiles
                .into_iter()
                .chain([home.join(".profile"), home.join(".bash_login")])
                .map(|path| (Kind::TokenBlock, path)),
        );
        if let Ok(claude) = ClaudeCodeInstall::for_user() {
            candidates.extend(release_receipt::harness_files(&claude.commands_dir(), &[]));
            candidates.push((Kind::ClaudeHooks, claude.settings.clone()));
        }
        if let Ok(mut opencode) = OpenCodeInstall::for_user() {
            let mut dirs = vec![opencode.config_dir.clone()];
            if let Some(receipt) = &self.receipt {
                dirs.extend(
                    receipt
                        .entries
                        .iter()
                        .filter(|entry| entry.kind == Kind::OpenCodePlugin)
                        .filter_map(|entry| Some(entry.path.parent()?.parent()?.to_owned())),
                );
            }
            dirs.sort_unstable();
            dirs.dedup();
            for dir in dirs {
                let plugin = dir.join("plugins").join(PLUGIN_FILE);
                candidates.extend(release_receipt::harness_files(&dir.join("command"), &[]));
                candidates.push((Kind::OpenCodePlugin, plugin.clone()));
                opencode.config_dir = dir;
                self.keep.extend(opencode.duplicate_registrations(&plugin));
            }
        }
        for (kind, path) in candidates {
            if !self.receipt.as_ref().is_some_and(|receipt| {
                receipt
                    .entries
                    .iter()
                    .any(|entry| entry.kind == kind && entry.path == path)
            }) && !matches!(current(kind, &path), Ok(None))
            {
                self.keep.push(format!(
                    "{} (no installer ownership record)",
                    path.display()
                ));
            }
        }
    }
}

fn load(data: &Path, file: &'static str) -> Result<Option<Receipt>, String> {
    if release_upgrade::regular(&data.join(file)).map_err(|e| e.to_string())? {
        Receipt::load_from(data, file).map(Some)
    } else {
        Ok(None)
    }
}

fn is_login(kind: Kind) -> bool {
    #[cfg(windows)]
    {
        kind == Kind::LoginValue
    }
    #[cfg(not(windows))]
    {
        matches!(kind, Kind::LoginFile | Kind::LoginLink)
    }
}

fn login_candidates(login: &AutostartInstall, files: &mut Vec<release_receipt::Candidate>) {
    #[cfg(target_os = "linux")]
    {
        use super::autostart::linux::{DESKTOP_NAME, UNIT_NAME};
        let systemd = login.config_home.join("systemd/user");
        files.extend([
            (Kind::LoginFile, systemd.join(UNIT_NAME)),
            (
                Kind::LoginLink,
                systemd.join("default.target.wants").join(UNIT_NAME),
            ),
            (
                Kind::LoginFile,
                login.config_home.join("autostart").join(DESKTOP_NAME),
            ),
        ]);
    }
    #[cfg(target_os = "macos")]
    {
        use super::autostart::macos::{DAEMON_LABEL, TRAY_LABEL};
        files.extend([DAEMON_LABEL, TRAY_LABEL].map(|label| {
            (
                Kind::LoginFile,
                login.launch_agents_dir.join(format!("{label}.plist")),
            )
        }));
    }
    #[cfg(windows)]
    {
        let _ = login;
        files.extend(windows::candidates());
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Absent,
    Keep(&'static str),
    Remove,
    RemoveUneditedHooks,
}

fn decision(entry: &Entry) -> Decision {
    let path = &entry.path;
    if !known_location(entry.kind, path) {
        return Decision::Keep("unrecognized installer receipt location");
    }
    let current = match current(entry.kind, path) {
        Ok(Some(current)) => current,
        Ok(None)
            if matches!(entry.kind, Kind::ClaudeHooks | Kind::TokenBlock) && path.is_file() =>
        {
            return Decision::Keep("recorded fragment is missing or edited");
        }
        Ok(None) => return Decision::Absent,
        Err(_) => return Decision::Keep("unreadable, ambiguous or redirected"),
    };
    if entry.kind == Kind::ClaudeBackup {
        return Decision::Keep("original Claude Code settings backup");
    }
    if !matches!(entry.origin, Origin::Created) {
        return Decision::Keep("pre-existing or edited since installation");
    }
    if entry.fingerprint.matches_entry(&current, path) {
        return Decision::Remove;
    }
    if entry.kind == Kind::ClaudeHooks && !entry.fingerprint.unchanged_hooks(&current).is_empty() {
        return Decision::RemoveUneditedHooks;
    }
    Decision::Keep("pre-existing or edited since installation")
}

fn known_location(kind: Kind, path: &Path) -> bool {
    #[cfg(windows)]
    if matches!(kind, Kind::LoginValue | Kind::TokenValue) {
        return windows::registry_location(kind, path).is_some();
    }
    if !path.is_absolute()
        || path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return false;
    }
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    match kind {
        Kind::Binary => BINARIES.contains(&name),
        Kind::Command => crate::claude_code::pause::Command::ALL
            .iter()
            .any(|command| command.file_name == name),
        Kind::OpenCodePlugin => name == PLUGIN_FILE,
        Kind::ClaudeHooks => name == "settings.json",
        Kind::ClaudeBackup => name == format!("settings.json{}", settings::BACKUP_SUFFIX),
        Kind::TokenBlock => true,
        #[cfg(target_os = "macos")]
        Kind::LoginFile => {
            use super::autostart::macos::{DAEMON_LABEL, TRAY_LABEL};
            name.strip_suffix(".plist")
                .is_some_and(|label| [DAEMON_LABEL, TRAY_LABEL].contains(&label))
        }
        #[cfg(target_os = "macos")]
        Kind::LoginLink => false,
        #[cfg(target_os = "linux")]
        Kind::LoginFile => [
            super::autostart::linux::UNIT_NAME,
            super::autostart::linux::DESKTOP_NAME,
        ]
        .contains(&name),
        #[cfg(target_os = "linux")]
        Kind::LoginLink => {
            name == super::autostart::linux::UNIT_NAME
                && path
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|dir| dir == "default.target.wants")
        }
        #[cfg(windows)]
        Kind::LoginValue | Kind::TokenValue => false,
    }
}

fn current(kind: Kind, path: &Path) -> io::Result<Option<Fingerprint>> {
    #[cfg(windows)]
    if matches!(kind, Kind::LoginValue | Kind::TokenValue) {
        return windows::fingerprint(kind, path);
    }
    #[cfg(not(windows))]
    if kind == Kind::LoginLink {
        return release_receipt::fingerprint(kind, path);
    }
    if matches!(kind, Kind::ClaudeHooks | Kind::TokenBlock) {
        // These are the only edits allowed through an existing dotfile link.
        // The receipt must also match the resolved target and fragment hash.
        let Some(meta) = path.symlink_metadata().map(Some).or_else(absent)? else {
            return Ok(None);
        };
        if !meta.is_file() && !meta.is_symlink() {
            return Err(io::Error::other("expected a settings file or symlink"));
        }
        let target = path.canonicalize()?;
        if !release_upgrade::regular(&target)? {
            return Err(io::Error::other("settings target is missing"));
        }
        let bytes = fs::read(&target)?;
        if kind == Kind::ClaudeHooks && !settings::unambiguous_hooks(&bytes)
            || kind == Kind::TokenBlock && profile::decode(&bytes).is_err()
        {
            return Err(io::Error::other("ambiguous settings"));
        }
        return release_receipt::fingerprint(kind, path);
    }
    if release_upgrade::regular(path)? {
        release_receipt::fingerprint(kind, path)
    } else {
        Ok(None)
    }
}

fn absent<T>(error: io::Error) -> io::Result<Option<T>> {
    if error.kind() == io::ErrorKind::NotFound {
        Ok(None)
    } else {
        Err(error)
    }
}

fn remove_entry(entry: &Entry) -> Result<(), String> {
    let path = &entry.path;
    let partial = match decision(entry) {
        Decision::Absent => return Ok(()),
        Decision::Keep(reason) => {
            return Err(format!(
                "keeping {} ({reason}); preview again before retrying",
                path.display()
            ));
        }
        Decision::Remove => false,
        Decision::RemoveUneditedHooks => true,
    };
    let result = match entry.kind {
        Kind::ClaudeHooks => {
            return settings::uninstall(&entry.fingerprint.target, &entry.fingerprint, partial)
                .map_err(|e| format!("{}: {e}", path.display()));
        }
        Kind::TokenBlock => profile::uninstall(&entry.fingerprint.target),
        #[cfg(windows)]
        Kind::LoginValue | Kind::TokenValue => windows::remove_value(entry.kind, path),
        #[cfg(windows)]
        Kind::Binary => windows::remove_binary(&entry.fingerprint, path),
        _ => fs::remove_file(path),
    };
    result.map_err(|error| format!("cannot remove {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn record_hooks(path: &Path) -> Entry {
        Entry {
            kind: Kind::ClaudeHooks,
            path: path.to_owned(),
            origin: Origin::Created,
            fingerprint: current(Kind::ClaudeHooks, path).unwrap().unwrap(),
        }
    }

    #[test]
    fn removes_individual_unchanged_hooks_and_preserves_edits_and_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let other_hook = json!({"type": "command", "command": "echo user"});
        let original = json!({"hooks": {"SessionStart": [{"hooks": [other_hook]}]}, "env": {"USER": "original"}});
        fs::write(
            &path,
            settings::merge(Some(original.to_string().as_bytes()), 41937).unwrap(),
        )
        .unwrap();
        let receipt = record_hooks(&path);
        let mut current: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        current["env"]["USER"] = "later edit".into();
        current["hooks"]["SessionStart"][1]["hooks"][0]["timeout"] = 4.into();
        let duplicate = current["hooks"]["Stop"][0].clone();
        current["hooks"]["Stop"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        current["hooks"]["PreToolUse"][0]["userLabel"] = "retain this group".into();
        fs::write(&path, current.to_string()).unwrap();

        assert_eq!(decision(&receipt), Decision::RemoveUneditedHooks);
        remove_entry(&receipt).unwrap();
        let expected = json!({
            "env": {"USER": "later edit"},
            "hooks": {
                "SessionStart": current["hooks"]["SessionStart"],
                "Stop": current["hooks"]["Stop"],
                "PreToolUse": [{"matcher": "*", "hooks": [], "userLabel": "retain this group"}],
            },
        });
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap(),
            expected
        );
        assert!(matches!(decision(&receipt), Decision::Keep(_)));
    }

    #[cfg(unix)]
    #[test]
    fn a_dotfile_link_can_only_edit_the_target_recorded_during_installation() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let original = dir.path().join("original.json");
        let redirected = dir.path().join("redirected.json");
        let installed = settings::merge(None, 41937).unwrap();
        fs::write(&original, &installed).unwrap();
        fs::write(&redirected, &installed).unwrap();
        symlink(&original, &path).unwrap();
        let receipt = record_hooks(&path);

        fs::remove_file(&path).unwrap();
        symlink(&redirected, &path).unwrap();
        assert!(matches!(decision(&receipt), Decision::Keep(_)));
        assert!(remove_entry(&receipt).is_err());
        assert_eq!(fs::read(&redirected).unwrap(), installed);

        fs::remove_file(&path).unwrap();
        symlink(&original, &path).unwrap();
        remove_entry(&receipt).unwrap();
        assert_eq!(fs::read_link(&path).unwrap(), original);
        assert_eq!(fs::read_to_string(&original).unwrap(), "{}\n");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn does_not_remove_a_login_link_in_a_redirected_directory() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let wants = dir.path().join("default.target.wants");
        fs::create_dir(&wants).unwrap();
        let link = wants.join(super::super::autostart::linux::UNIT_NAME);
        let target = dir.path().join("traction-daemon.service");
        symlink(&target, &link).unwrap();
        let entry = Entry {
            kind: Kind::LoginLink,
            path: link.clone(),
            origin: Origin::Created,
            fingerprint: current(Kind::LoginLink, &link).unwrap().unwrap(),
        };
        assert_eq!(decision(&entry), Decision::Remove);
        let other = dir.path().join("different directory");
        fs::rename(&wants, &other).unwrap();
        symlink(&other, &wants).unwrap();
        assert!(matches!(decision(&entry), Decision::Keep(_)));
        assert_eq!(fs::read_link(&link).unwrap(), target);
    }
}
