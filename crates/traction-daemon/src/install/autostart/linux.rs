//! Linux: a `systemd --user` unit for the daemon and an XDG autostart
//! `.desktop` entry for the tray (graphical sessions only).
//!
//! Markers: a first-line comment in the unit, the `X-Traction-Managed=true`
//! key in the `.desktop` file.

// The format builders compile and are unit-tested on every OS; only the
// matching OS calls them.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::Path;

use super::{
    AutostartInstall, AutostartReport, InstallError, Plan, refuse_foreign, remove_ours, run_tool,
    write_if_changed,
};

pub const UNIT_NAME: &str = "traction-daemon.service";
pub const DESKTOP_NAME: &str = "traction-tray.desktop";
/// Text that marks the unit as Traction's.
pub const UNIT_MARKER: &str = "# traction: managed by `traction-daemon install autostart`";
/// Text that marks the `.desktop` file as Traction's.
pub const DESKTOP_MARKER: &str = "X-Traction-Managed=true";

/// `ExecStart` text for an absolute program path: `%` and `$` doubled
/// (systemd expands both), double-quoted when the path holds a space, quote,
/// backslash or semicolon.
pub fn exec_start(program: &str) -> String {
    let escaped = program.replace('%', "%%").replace('$', "$$");
    if escaped.contains(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | ';')) {
        let inner = escaped.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{inner}\"")
    } else {
        escaped
    }
}

/// `Exec` text for a `.desktop` file: the Desktop Entry quoting rules for
/// reserved characters, `%` doubled (field codes), then the string-value
/// escape that doubles every backslash.
pub fn desktop_exec(program: &str) -> String {
    const RESERVED: &str = " \t\n\"'\\><~|&;$*?#()`";
    let program = program.replace('%', "%%");
    let quoted = if program.contains(|c| RESERVED.contains(c)) {
        let mut inner = String::new();
        for c in program.chars() {
            if matches!(c, '"' | '`' | '$' | '\\') {
                inner.push('\\');
            }
            inner.push(c);
        }
        format!("\"{inner}\"")
    } else {
        program
    };
    quoted.replace('\\', "\\\\")
}

/// The daemon's user unit.
pub fn unit_file(program: &Path) -> String {
    format!(
        "{UNIT_MARKER}; rerunning it rewrites this file\n\
[Unit]\nDescription=Traction daemon (passive time tracking)\n\n\
[Service]\nType=simple\nExecStart={}\nRestart=on-failure\n\n\
[Install]\nWantedBy=default.target\n",
        exec_start(&program.to_string_lossy())
    )
}

/// The tray's autostart entry.
pub fn desktop_file(program: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Traction Tray\n\
Comment=Traction pause and resume menu\nExec={}\nTerminal=false\n\
X-GNOME-Autostart-enabled=true\n{DESKTOP_MARKER}\n",
        desktop_exec(&program.to_string_lossy())
    )
}

pub fn install(
    cfg: &AutostartInstall,
    plan: &Plan,
    report: &mut AutostartReport,
) -> Result<(), InstallError> {
    let unit_path = cfg.config_home.join("systemd/user").join(UNIT_NAME);
    let desktop_path = cfg.config_home.join("autostart").join(DESKTOP_NAME);
    let mut entries = vec![(unit_path.as_path(), UNIT_MARKER)];
    if plan.tray.is_some() {
        entries.push((desktop_path.as_path(), DESKTOP_MARKER));
    }
    refuse_foreign(&entries)?;

    let mut files = vec![(unit_path.clone(), unit_file(&plan.daemon))];
    if let Some(tray) = &plan.tray {
        files.push((desktop_path.clone(), desktop_file(tray)));
    }
    for (path, content) in files {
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
    }
    if cfg.load {
        // Idempotent: enabling an enabled unit and starting a running one
        // are no-ops.
        if let Err(why) = enable(true) {
            report.warnings.push(format!(
                "{why}; the unit is on disk, run `systemctl --user enable --now {UNIT_NAME}` \
                 from your session"
            ));
        }
    }
    Ok(())
}

pub(crate) fn enable(start: bool) -> Result<(), String> {
    let mut args = vec!["--user", "enable"];
    if start {
        args.push("--now");
    }
    args.push(UNIT_NAME);
    run_tool("systemctl", &args)
}

pub fn uninstall(cfg: &AutostartInstall, report: &mut AutostartReport) -> Result<(), InstallError> {
    let unit_path = cfg.config_home.join("systemd/user").join(UNIT_NAME);
    let desktop_path = cfg.config_home.join("autostart").join(DESKTOP_NAME);
    let unit_ours = super::inspect(&unit_path, UNIT_MARKER)
        .is_ok_and(|existing| existing == super::Existing::Ours);
    if unit_ours
        && cfg.load
        && let Err(why) = run_tool("systemctl", &["--user", "disable", "--now", UNIT_NAME])
    {
        report.warnings.push(why);
    }
    let removed = remove_ours(&unit_path, UNIT_MARKER, report)?;
    if removed && cfg.load {
        let _ = run_tool("systemctl", &["--user", "daemon-reload"]);
    }
    remove_ours(&desktop_path, DESKTOP_MARKER, report)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_start_quotes_and_escapes() {
        assert_eq!(
            exec_start("/usr/bin/traction-daemon"),
            "/usr/bin/traction-daemon"
        );
        assert_eq!(
            exec_start("/My Apps/traction-daemon"),
            "\"/My Apps/traction-daemon\""
        );
        assert_eq!(exec_start("/a\"b c"), "\"/a\\\"b c\"");
        assert_eq!(exec_start("/50%/$x"), "/50%%/$$x");
        assert_eq!(exec_start("/a\\b"), "\"/a\\\\b\"");
    }

    #[test]
    fn desktop_exec_quotes_and_escapes() {
        assert_eq!(
            desktop_exec("/usr/bin/traction-tray"),
            "/usr/bin/traction-tray"
        );
        assert_eq!(
            desktop_exec("/My Apps/traction-tray"),
            "\"/My Apps/traction-tray\""
        );
        assert_eq!(desktop_exec("/50%/x"), "/50%%/x");
        // `$` is escaped for the Exec quoting, then the backslash doubled.
        assert_eq!(desktop_exec("/a b/$x"), "\"/a b/\\\\$x\"");
    }
}
