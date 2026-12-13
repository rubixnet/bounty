//! Per-user additions to the Homebrew package. Homebrew owns the cask and its links.

use std::process::Command;

use serde::{Deserialize, Serialize};

use super::super::autostart::run_tool;
use super::super::release_receipt::{Fingerprint, fingerprint};
use super::*;
use crate::fsutil::{replace_file, write_owner_only};

pub(super) const RECEIPT: &str = Receipt::HOMEBREW_FILE;
const TAP: &str = "rubixnet/traction/traction";
const CHANNEL: &str = "install-homebrew";
const LOG: &str = "install-macos.log";

#[derive(Serialize, Deserialize)]
pub(in crate::install) struct Package {
    pub(in crate::install) directory: PathBuf,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    binaries: Vec<Fingerprint>,
}

impl Package {
    fn snapshot(directory: PathBuf) -> Result<Self, String> {
        let directory = directory.canonicalize().map_err(|e| e.to_string())?;
        let files = EXECUTABLES.map(|name| (Kind::Binary, directory.join(name)));
        let binaries = snapshot(&files)?
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or("cannot record ownership of the Homebrew binaries")?;
        Ok(Self {
            directory,
            binaries,
        })
    }

    pub(in crate::install) fn installed(&self) -> Result<bool, String> {
        let output = Command::new("brew")
            .args(["list", "--cask"])
            .env("HOMEBREW_NO_ANALYTICS", "1")
            .env("HOMEBREW_NO_AUTO_UPDATE", "1")
            .output()
            .map_err(|error| format!("cannot inspect Homebrew's installed casks: {error}"))?;
        if !output.status.success() {
            return Err("Homebrew could not list its installed casks".into());
        }
        let installed = String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line == "traction" || line == TAP);
        if !installed {
            return Ok(false);
        }
        let room = brew_path(&["--caskroom"])?.join("traction");
        let room = room.canonicalize().map_err(|e| e.to_string())?;
        if self.directory.parent() != Some(room.as_path()) {
            return Err("the receipt points to a different Homebrew Caskroom".into());
        }
        let bin = brew_path(&["--prefix"])?.join("bin");
        for (index, name) in EXECUTABLES.into_iter().enumerate() {
            let path = bin.join(name);
            let expected = self.directory.join(name);
            match path.symlink_metadata() {
                Ok(_) if path.canonicalize().ok().as_ref() == Some(&expected) => {}
                Ok(_) => return Err(format!("keeping edited or unrecognized {}", path.display())),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("cannot inspect {}: {e}", path.display())),
            }
            match expected.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("cannot inspect {}: {e}", expected.display())),
                Ok(_) => {}
            }
            if !release_upgrade::regular(&expected).map_err(|e| e.to_string())?
                || expected.canonicalize().ok().as_ref() != Some(&expected)
                || self.binaries.get(index).is_some_and(|before| {
                    !fingerprint(Kind::Binary, &expected)
                        .is_ok_and(|after| after.as_ref() == Some(before))
                })
            {
                return Err(format!(
                    "keeping edited or unrecognized {}",
                    expected.display()
                ));
            }
        }
        Ok(true)
    }
}

pub(in crate::install) fn remove_package() -> Result<(), String> {
    run_tool("brew", &["uninstall", "--cask", TAP])
}

pub fn install() -> Result<(), String> {
    let config = user_config()?;
    let _lock = install_lock(&config.data_dir)?;
    if config
        .data_dir
        .join(Receipt::FILE)
        .try_exists()
        .map_err(|e| e.to_string())?
    {
        return Err("the macOS shell installer already owns this user's setup".into());
    }
    let directory = package_dir()?;
    for name in EXECUTABLES {
        if !fs::metadata(directory.join(name))
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        {
            return Err(format!("cannot find packaged {name}"));
        }
    }
    let mut receipt = Receipt::load_from(&config.data_dir, RECEIPT)?;
    if receipt.homebrew.is_none() && receipt.entries.is_empty() {
        receipt.homebrew = Some(Package::snapshot(directory)?);
    } else {
        check_package(&receipt, &directory)?;
    }
    let package = receipt.homebrew.as_ref().expect("checked package");
    let domain = macos::gui_domain();
    let mut daemon_registered = false;
    for (label, binary, plist) in agents()? {
        if let Some(current) = fingerprint(Kind::LoginFile, &plist).map_err(|e| e.to_string())?
            && !receipt.entries.iter().any(|entry| {
                entry.kind == Kind::LoginFile && entry.path == plist && entry.fingerprint == current
            })
        {
            return Err(format!(
                "{} already exists or has been edited",
                plist.display()
            ));
        }
        if let Some(domain) = &domain
            && registered_service(domain, label, &plist, &package.directory.join(binary))?.is_some()
        {
            daemon_registered |= label == macos::DAEMON_LABEL;
        }
    }
    if release_install_ready(&config)
        && !daemon_registered
        && !crate::install::release_process::running(&package.directory.join("traction-daemon"))?
    {
        return Err("another daemon is already answering local health".into());
    }
    let directory = package.directory.clone();
    receipt.save()?;
    setup_user(&directory, &config, &mut receipt)
}

/// Called from the checksum-verified archive by the Homebrew bootstrap.
pub fn upgrade(cask: &Path) -> Result<(), String> {
    let config = user_config()?;
    let _lock = install_lock(&config.data_dir)?;
    if config.data_dir.join(Receipt::FILE).exists() {
        return Err("the macOS shell installer already owns this user's setup".into());
    }

    let brew = Brew {
        bin: brew_path(&["--prefix"])?.join("bin"),
        caskroom: brew_path(&["--caskroom"])?.join("traction"),
        definition: brew_path(&["--repository"])?
            .join("Library/Taps/rubixnet/homebrew-traction/Casks/traction.rb"),
    };
    let upgrade = Upgrade {
        config: &config,
        channel: CHANNEL,
        receipt_file: RECEIPT,
        log: LOG,
    };
    let journal = release_upgrade::journal(&config.data_dir);
    if journal.exists() {
        let previous = brew.programs(&journal_version(&journal, "previous")?)?;
        let trial = brew.programs(&journal_version(&journal, "incoming")?)?;
        recover(upgrade, &brew, &previous, &trial)?;
    }

    let source = package_dir()?;
    let installed = brew.installed()?;
    let previous = brew.programs(&installed)?;
    let incoming = brew.programs(env!("CARGO_PKG_VERSION"))?;
    if previous == incoming {
        brew.check_links(&previous)?;
        if release_upgrade::different_release(
            &source,
            Programs {
                bin: &previous,
                names: EXECUTABLES,
            },
        )? {
            return Err("this Homebrew version is already installed with different bytes".into());
        }
        drop(_lock);
        return Command::new(brew.bin.join("traction"))
            .args(["install", "homebrew"])
            .status()
            .map_err(|e| e.to_string())
            .and_then(|status| {
                if status.success() {
                    Ok(())
                } else {
                    Err(format!("Homebrew setup exited ({status})"))
                }
            });
    }
    brew.check_links(&previous)?;
    let old = Programs {
        bin: &previous,
        names: EXECUTABLES,
    };
    let new = Programs {
        bin: &incoming,
        names: EXECUTABLES,
    };
    let mut receipt = Receipt::load_from(&config.data_dir, RECEIPT)?;
    if receipt.homebrew.is_some() {
        check_package(&receipt, &previous)?;
    }
    let login = agents()?;
    let mut updated_agents = Vec::new();
    for (label, binary, plist) in &login {
        let old_program = previous.join(binary);
        if !release_upgrade::regular(plist).map_err(|e| e.to_string())?
            || !macos::agent_points_to(plist, &old_program)
        {
            return Err(format!(
                "cannot establish ownership of the {label} LaunchAgent"
            ));
        }
        let original = fs::read_to_string(plist).map_err(|e| e.to_string())?;
        let from = format!(
            "<string>{}</string>",
            macos::xml_escape(&old_program.to_string_lossy())
        );
        let to = format!(
            "<string>{}</string>",
            macos::xml_escape(&incoming.join(binary).to_string_lossy())
        );
        if original.matches(&from).count() != 1 {
            return Err(format!(
                "cannot update the program path in the {label} LaunchAgent"
            ));
        }
        updated_agents.push((original.replace(&from, &to), original));
    }
    let old_cask = fs::read(&brew.definition).map_err(|e| e.to_string())?;
    let new_cask = fs::read(cask).map_err(|e| e.to_string())?;
    // Keep the verified old archive available for a Homebrew-managed rollback.
    run_tool("brew", &["fetch", "--cask", TAP])?;
    let cache = brew_path(&["--cache", "--cask", TAP])?;
    let cache_root = brew_path(&["--cache"])?;
    let cache_relative = cache
        .strip_prefix(cache_root)
        .map_err(|_| "the previous Homebrew archive is outside its cache")?
        .to_str()
        .ok_or("the Homebrew cache filename is not UTF-8")?;
    let prepare = upgrade.prepare(old, |stage| {
        write_owner_only(stage, "previous", installed.as_bytes()).map_err(|e| e.to_string())?;
        write_owner_only(stage, "incoming", env!("CARGO_PKG_VERSION").as_bytes())
            .map_err(|e| e.to_string())?;
        write_owner_only(stage, "traction.rb", &old_cask).map_err(|e| e.to_string())?;
        write_owner_only(stage, "cache-relative", cache_relative.as_bytes())
            .map_err(|e| e.to_string())?;
        let archive = stage.join("previous-archive");
        fs::copy(&cache, &archive)
            .and_then(|_| fs::File::open(archive)?.sync_all())
            .map_err(|e| e.to_string())?;
        for ((label, _, _), (_, original)) in login.iter().zip(&updated_agents) {
            write_owner_only(stage, label, original.as_bytes()).map_err(|e| e.to_string())?;
        }
        Ok(())
    });
    if let Err(error) = prepare {
        if journal.exists() {
            recover(upgrade, &brew, &previous, &incoming)?;
        } else if !release_install_ready(&config) {
            let mut child = launch(&old.daemon(), &config.data_dir)?;
            release_upgrade::health(&config, &mut child)?;
            start_upgraded_tray(old, &config);
        }
        return Err(error);
    }
    let attempt = (|| {
        unload_agents(&previous)?;
        replace_file(&brew.definition, &new_cask).map_err(|e| e.to_string())?;
        run_tool("brew", &["upgrade", "--cask", TAP])?;
        brew.check_links(&incoming)?;
        if release_upgrade::different_release(&source, new)? {
            return Err(
                "Homebrew installed different bytes than the verified release archive".into(),
            );
        }
        let files = login
            .each_ref()
            .map(|(_, _, path)| (Kind::LoginFile, path.clone()));
        let before = snapshot(&files)?;
        for ((_, _, path), (updated, _)) in login.iter().zip(updated_agents) {
            replace_file(path, updated.as_bytes()).map_err(|e| e.to_string())?;
        }
        let mut child = upgrade.trial(new)?;
        release_upgrade::health(&config, &mut child)?;
        receipt.homebrew = Some(Package::snapshot(incoming.clone())?);
        receipt.record(&files, before)?;
        upgrade.commit()
    })();
    if let Err(error) = attempt {
        recover(upgrade, &brew, &previous, &incoming)
            .map_err(|recovery| format!("upgrade failed: {error}; recovery pending: {recovery}"))?;
        return Err(format!(
            "upgrade failed: {error}; the previous release was restored"
        ));
    }
    println!("Authenticated daemon health: ready");
    start_upgraded_tray(new, &config);
    println!("Traction upgraded through Homebrew.");
    Ok(())
}

struct Brew {
    bin: PathBuf,
    caskroom: PathBuf,
    definition: PathBuf,
}

impl Brew {
    fn installed(&self) -> Result<String, String> {
        let directory = self
            .bin
            .join("traction")
            .canonicalize()
            .map_err(|e| e.to_string())?;
        directory
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .filter(|version| {
                self.programs(version)
                    .is_ok_and(|expected| directory == expected.join("traction"))
            })
            .map(str::to_owned)
            .ok_or_else(|| "the installed command is outside Homebrew's Traction Caskroom".into())
    }

    fn programs(&self, version: &str) -> Result<PathBuf, String> {
        if !version.starts_with(|c: char| c.is_ascii_digit())
            || !version
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".+-".contains(&c))
        {
            return Err("invalid Homebrew release version".into());
        }
        Ok(self.caskroom.join(version))
    }

    fn check_links(&self, directory: &Path) -> Result<(), String> {
        for name in EXECUTABLES {
            let path = self.bin.join(name);
            if path.canonicalize().ok() != Some(directory.join(name)) {
                return Err(format!(
                    "Homebrew's {name} link does not match the expected package"
                ));
            }
        }
        Ok(())
    }
}

fn brew_path(args: &[&str]) -> Result<PathBuf, String> {
    let output = Command::new("brew")
        .args(args)
        .env("HOMEBREW_NO_ANALYTICS", "1")
        .env("HOMEBREW_NO_AUTO_UPDATE", "1")
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success()
        && let Some(path) = String::from_utf8_lossy(&output.stdout)
            .lines()
            .rev()
            .map(Path::new)
            .find(|path| path.is_absolute())
    {
        return Ok(path.to_owned());
    }
    let detail = String::from_utf8_lossy(&output.stderr);
    Err(format!(
        "cannot resolve Homebrew's {} path: {}",
        args.join(" "),
        detail.trim_end()
    ))
}

fn journal_version(journal: &Path, name: &str) -> Result<String, String> {
    fs::read_to_string(journal.join(name))
        .map_err(|e| format!("cannot read the Homebrew upgrade journal: {e}"))
}

fn unload_agents(directory: &Path) -> Result<(), String> {
    if let Some(domain) = macos::gui_domain() {
        for (label, binary, plist) in agents()? {
            if let Some(service) =
                registered_service(&domain, label, &plist, &directory.join(binary))?
            {
                run_tool("/bin/launchctl", &["bootout", &service])?;
            }
        }
    }
    Ok(())
}

fn recover(upgrade: Upgrade<'_>, brew: &Brew, previous: &Path, trial: &Path) -> Result<(), String> {
    let old = Programs {
        bin: previous,
        names: EXECUTABLES,
    };
    let new = Programs {
        bin: trial,
        names: EXECUTABLES,
    };
    upgrade.recover(
        old,
        new,
        |journal| {
            let original = fs::read(journal.join("traction.rb")).map_err(|e| e.to_string())?;
            if brew.check_links(previous).is_err() {
                run_tool("brew", &["uninstall", "--cask", "--force", TAP])?;
                replace_file(&brew.definition, &original).map_err(|e| e.to_string())?;
                let relative = fs::read_to_string(journal.join("cache-relative"))
                    .map_err(|e| e.to_string())?;
                let relative = Path::new(&relative);
                if !relative
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
                {
                    return Err(
                        "invalid Homebrew archive cache path in the recovery journal".into(),
                    );
                }
                let cache = brew_path(&["--cache"])?.join(relative);
                let archive =
                    fs::read(journal.join("previous-archive")).map_err(|e| e.to_string())?;
                replace_file(&cache, &archive).map_err(|e| e.to_string())?;
                run_tool("brew", &["install", "--cask", TAP])?;
                brew.check_links(previous)?;
            } else {
                replace_file(&brew.definition, &original).map_err(|e| e.to_string())?;
            }
            for (label, _, plist) in agents()? {
                let saved = fs::read(journal.join(label)).map_err(|e| e.to_string())?;
                replace_file(&plist, &saved).map_err(|e| e.to_string())?;
            }
            Ok(())
        },
        |permit| {
            let mut child = release_upgrade::launch(
                &old.daemon(),
                &upgrade.config.data_dir,
                LOG,
                Some(permit),
            )?;
            release_upgrade::health(upgrade.config, &mut child)?;
            start_upgraded_tray(old, upgrade.config);
            Ok(())
        },
    )
}

pub fn uninstall() -> Result<(), String> {
    let config = user_config()?;
    let path = config.data_dir.join(RECEIPT);
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(());
    }
    check_package(
        &Receipt::load_from(&config.data_dir, RECEIPT)?,
        &package_dir()?,
    )?;
    crate::install::removal::homebrew_setup(config)
}

fn package_dir() -> Result<PathBuf, String> {
    std::env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|e| e.to_string())?
        .parent()
        .map(Path::to_owned)
        .ok_or_else(|| "cannot find the Homebrew package directory".into())
}

fn check_package<'a>(receipt: &'a Receipt, directory: &Path) -> Result<&'a Package, String> {
    receipt
        .homebrew
        .as_ref()
        .filter(|package| package.directory == directory)
        .ok_or_else(|| "the per-user setup belongs to a different Homebrew package".into())
}

fn agents() -> Result<[(&'static str, &'static str, PathBuf); 2], String> {
    let dir = AutostartInstall::for_user()
        .map_err(|e| e.to_string())?
        .launch_agents_dir;
    Ok([
        (macos::TRAY_LABEL, TRAY_FILE),
        (macos::DAEMON_LABEL, "traction-daemon"),
    ]
    .map(|(label, binary)| (label, binary, dir.join(format!("{label}.plist")))))
}

pub(in crate::install) fn registered_service(
    domain: &str,
    label: &str,
    plist: &Path,
    binary: &Path,
) -> Result<Option<String>, String> {
    let service = format!("{domain}/{label}");
    let result = Command::new("/bin/launchctl")
        .args(["print", &service])
        .output()
        .map_err(|e| format!("cannot inspect {service}: {e}"))?;
    if !result.status.success() {
        return Ok(None);
    }
    let description = String::from_utf8_lossy(&result.stdout);
    let value = |key| {
        description
            .lines()
            .find_map(|line| line.trim().strip_prefix(key))
            .map(Path::new)
    };
    if !value("path = ").is_some_and(|path| {
        crate::paths::canonical_or_lexical(path) == crate::paths::canonical_or_lexical(plist)
    }) || !value("program = ").is_some_and(|path| {
        crate::paths::canonical_or_lexical(path) == crate::paths::canonical_or_lexical(binary)
    }) {
        return Err(format!("{service} is loaded from a different installation"));
    }
    Ok(Some(service))
}
