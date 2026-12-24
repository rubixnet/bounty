//! macOS: LaunchAgents under `~/Library/LaunchAgents`.
//!
//! The daemon agent restarts only after a crash (`KeepAlive` with
//! `SuccessfulExit` false), so a clean exit stays exited. The tray agent is
//! limited to the `Aqua` (logged-in GUI) session. Marker: the custom key
//! `dev.traction.managed` set to true.

// The format builders compile and are unit-tested on every OS; only the
// matching OS calls them.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use std::path::Path;

use super::{
    AutostartInstall, AutostartReport, InstallError, Plan, refuse_foreign, remove_ours, run_tool,
    write_if_changed,
};

pub const DAEMON_LABEL: &str = "dev.traction.daemon";
pub const TRAY_LABEL: &str = "dev.traction.tray";
/// Text that marks a plist as Traction's.
pub const MARKER: &str = "dev.traction.managed";

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n";

/// Escapes text for an XML element body.
pub fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn plist(label: &str, program: &Path, rest: &str, environment: &str) -> String {
    format!(
        "{HEAD}\t<key>Label</key>\n\t<string>{label}</string>\n\
\t<key>{MARKER}</key>\n\t<true/>\n\
\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{}</string>\n\t</array>\n\
\t<key>RunAtLoad</key>\n\t<true/>\n{rest}{environment}</dict>\n</plist>\n",
        xml_escape(&program.to_string_lossy())
    )
}

/// The daemon's agent: start at login, restart on crash only.
fn daemon_plist(program: &Path, environment: &str) -> String {
    plist(
        DAEMON_LABEL,
        program,
        "\t<key>KeepAlive</key>\n\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<false/>\n\t</dict>\n\
\t<key>ProcessType</key>\n\t<string>Background</string>\n",
        environment,
    )
}

/// The tray's agent: start at login, GUI session only.
fn tray_plist(program: &Path, environment: &str) -> String {
    plist(
        TRAY_LABEL,
        program,
        "\t<key>LimitLoadToSessionType</key>\n\t<string>Aqua</string>\n\
\t<key>ProcessType</key>\n\t<string>Interactive</string>\n",
        environment,
    )
}

fn domain() -> Result<String, String> {
    let output = std::process::Command::new("id")
        .arg("-u")
        .output()
        .map_err(|error| format!("`id -u` could not run: {error}"))?;
    Ok(format!(
        "gui/{}",
        String::from_utf8_lossy(&output.stdout).trim()
    ))
}

pub fn install(
    cfg: &AutostartInstall,
    plan: &Plan,
    report: &mut AutostartReport,
) -> Result<(), InstallError> {
    install_with_env(cfg, plan, report, "")
}

#[cfg(target_os = "macos")]
pub(super) fn install_release_agents(
    cfg: &AutostartInstall,
    plan: &Plan,
    report: &mut AutostartReport,
    config: &crate::config::DaemonConfig,
) -> Result<(), InstallError> {
    use std::fmt::Write;

    // launchd does not inherit the shell's environment. Pass only the
    // settings that locate the data folder, Harness logs, and local socket.
    let mut environment = String::from("\t<key>EnvironmentVariables</key>\n\t<dict>\n");
    let home = config.home_dir.as_deref();
    let opencode_db = config
        .opencode_db
        .as_deref()
        .or(Some(Path::new(":memory:")));
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR");
    // A home from codex-homes.json must be read at each launch, so it can
    // be edited without making a stale copy in the LaunchAgent.
    let codex_override =
        std::env::var_os(crate::codex::CODEX_HOME_ENV).filter(|value| !value.is_empty());
    let values = [
        ("HOME", home),
        ("CLAUDE_CONFIG_DIR", config.claude_config_dir.as_deref()),
        (
            crate::codex::CODEX_HOME_ENV,
            codex_override.as_deref().map(Path::new),
        ),
        ("OPENCODE_DB", opencode_db),
        ("XDG_RUNTIME_DIR", runtime_dir.as_deref().map(Path::new)),
    ];
    for (key, path) in values {
        if let Some(path) = path {
            let value = path
                .to_str()
                .filter(|value| !value.chars().any(char::is_control))
                .ok_or_else(|| InstallError::Write {
                    path: path.to_path_buf(),
                    error: std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "invalid LaunchAgent environment path",
                    ),
                })?;
            writeln!(
                environment,
                "\t\t<key>{key}</key>\n\t\t<string>{}</string>",
                xml_escape(value)
            )
            .expect("writing to a string");
        }
    }
    environment.push_str("\t</dict>\n");
    install_with_env(cfg, plan, report, &environment)
}

fn install_with_env(
    cfg: &AutostartInstall,
    plan: &Plan,
    report: &mut AutostartReport,
    environment: &str,
) -> Result<(), InstallError> {
    let dir = &cfg.launch_agents_dir;
    let daemon_path = dir.join(format!("{DAEMON_LABEL}.plist"));
    let tray_path = dir.join(format!("{TRAY_LABEL}.plist"));
    let mut entries = vec![(daemon_path.as_path(), MARKER)];
    if plan.tray.is_some() {
        entries.push((tray_path.as_path(), MARKER));
    }
    refuse_foreign(&entries)?;

    let mut agents = vec![(daemon_path, daemon_plist(&plan.daemon, environment))];
    if let Some(tray) = &plan.tray {
        agents.push((tray_path, tray_plist(tray, environment)));
    }
    for (path, content) in agents {
        let changed = write_if_changed(&path, &content).map_err(|error| InstallError::Write {
            path: path.clone(),
            error,
        })?;
        let state = if changed {
            "written"
        } else {
            "already up to date"
        };
        report.lines.push(format!("{state}: {}", path.display()));
        // An unchanged agent is already loaded (or was loaded by the user's
        // choice); only a new or changed one is (re)loaded.
        if changed
            && cfg.load
            && let Err(why) = reload(&path)
        {
            report.warnings.push(format!(
                "{why}; the entry is on disk and starts at next login"
            ));
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn gui_domain() -> Option<String> {
    let domain = domain().ok()?;
    run_tool("/bin/launchctl", &["print", &domain]).ok()?;
    Some(domain)
}

#[cfg(target_os = "macos")]
pub(crate) fn start_agent(domain: &str, label: &str, plist: &Path) -> Result<(), String> {
    const LAUNCHCTL: &str = "/bin/launchctl";
    let service = format!("{domain}/{label}");
    let output = std::process::Command::new(LAUNCHCTL)
        .args(["print", &service])
        .output()
        .map_err(|error| format!("could not inspect LaunchAgent {label}: {error}"))?;
    if !output.status.success() {
        let path = plist.to_str().ok_or("LaunchAgent path is not UTF-8")?;
        return run_tool(LAUNCHCTL, &["bootstrap", domain, path]);
    }
    // A label may belong to an agent loaded from somewhere else. Require
    // the registered plist path before asking launchd to start it.
    let description = String::from_utf8_lossy(&output.stdout);
    let registered = description
        .lines()
        .find_map(|line| line.trim().strip_prefix("path = "));
    if !registered.is_some_and(|path| {
        crate::paths::canonicalize(Path::new(path))
            .is_some_and(|path| Some(path) == crate::paths::canonicalize(plist))
    }) {
        return Err(format!(
            "LaunchAgent {label} is loaded from a different plist"
        ));
    }
    run_tool(LAUNCHCTL, &["kickstart", &service])
}

#[cfg(target_os = "macos")]
pub(crate) fn agent_points_to(path: &Path, program: &Path) -> bool {
    let value = |key| {
        let result = std::process::Command::new("/usr/libexec/PlistBuddy")
            .args(["-c", key])
            .arg(path)
            .output()
            .ok()?;
        result.status.success().then(|| {
            String::from_utf8_lossy(&result.stdout)
                .trim_end_matches('\n')
                .to_owned()
        })
    };
    value("Print :dev.traction.managed").as_deref() == Some("true")
        && value("Print :ProgramArguments:0").is_some_and(|actual| {
            crate::paths::canonical_or_lexical(Path::new(&actual))
                == crate::paths::canonical_or_lexical(program)
        })
}

fn reload(plist: &Path) -> Result<(), String> {
    let domain = domain()?;
    let path = plist.to_string_lossy();
    // A stale copy may be loaded; failing to unload one that is not is fine.
    let _ = run_tool("launchctl", &["bootout", &domain, &path]);
    run_tool("launchctl", &["bootstrap", &domain, &path])
}

pub fn uninstall(cfg: &AutostartInstall, report: &mut AutostartReport) -> Result<(), InstallError> {
    for label in [DAEMON_LABEL, TRAY_LABEL] {
        let path = cfg.launch_agents_dir.join(format!("{label}.plist"));
        // Unload first, while the file still proves the entry is ours.
        let ours = super::inspect(&path, MARKER).is_ok_and(|e| e == super::Existing::Ours);
        if ours && cfg.load {
            let unloaded = domain().and_then(|domain| {
                run_tool("launchctl", &["bootout", &domain, &path.to_string_lossy()])
            });
            if let Err(why) = unloaded {
                report.warnings.push(why);
            }
        }
        remove_ours(&path, MARKER, report)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_paths_are_xml_escaped() {
        let text = daemon_plist(Path::new("/Apps/A&B <x>/traction-daemon"), "");
        assert!(text.contains("<string>/Apps/A&amp;B &lt;x&gt;/traction-daemon</string>"));
    }
}
