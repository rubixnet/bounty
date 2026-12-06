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

fn plist(label: &str, program: &Path, rest: &str) -> String {
    format!(
        "{HEAD}\t<key>Label</key>\n\t<string>{label}</string>\n\
\t<key>{MARKER}</key>\n\t<true/>\n\
\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{}</string>\n\t</array>\n\
\t<key>RunAtLoad</key>\n\t<true/>\n{rest}</dict>\n</plist>\n",
        xml_escape(&program.to_string_lossy())
    )
}

/// The daemon's agent: start at login, restart on crash only.
pub fn daemon_plist(program: &Path) -> String {
    plist(
        DAEMON_LABEL,
        program,
        "\t<key>KeepAlive</key>\n\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<false/>\n\t</dict>\n\
\t<key>ProcessType</key>\n\t<string>Background</string>\n",
    )
}

/// The tray's agent: start at login, GUI session only.
pub fn tray_plist(program: &Path) -> String {
    plist(
        TRAY_LABEL,
        program,
        "\t<key>LimitLoadToSessionType</key>\n\t<string>Aqua</string>\n\
\t<key>ProcessType</key>\n\t<string>Interactive</string>\n",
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
    let dir = &cfg.launch_agents_dir;
    let daemon_path = dir.join(format!("{DAEMON_LABEL}.plist"));
    let tray_path = dir.join(format!("{TRAY_LABEL}.plist"));
    let mut entries = vec![(daemon_path.as_path(), MARKER)];
    if plan.tray.is_some() {
        entries.push((tray_path.as_path(), MARKER));
    }
    refuse_foreign(&entries)?;

    let mut agents = vec![(daemon_path.clone(), daemon_plist(&plan.daemon))];
    if let Some(tray) = &plan.tray {
        agents.push((tray_path.clone(), tray_plist(tray)));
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
        let text = daemon_plist(Path::new("/Apps/A&B <x>/traction-daemon"));
        assert!(text.contains("<string>/Apps/A&amp;B &lt;x&gt;/traction-daemon</string>"));
    }
}
