//! `traction-daemon install autostart` / `uninstall autostart` (ticket 05):
//! the real binary writes login-item entries into temp roots (a throwaway
//! `HKCU` key on Windows) and never loads them (`--no-load`).
//!
//! Nothing touches the user's real login items: every run passes the root
//! overrides and `--no-load`, and points `HOME`/`USERPROFILE`/
//! `XDG_CONFIG_HOME` at a temp home.

#[path = "common/exec.rs"]
mod exec;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_traction-daemon");

struct Setup {
    dir: TempDir,
    #[cfg(windows)]
    run_key: String,
}

#[cfg(windows)]
const TEST_RUN_PARENT: &str = "Software\\TractionTest";

#[cfg(windows)]
impl Drop for Setup {
    fn drop(&mut self) {
        let _ = Command::new("reg")
            .args(["delete", &format!("HKCU\\{}", self.run_key), "/f"])
            .output();
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteKeyW};
        let parent: Vec<u16> = TEST_RUN_PARENT.encode_utf16().chain([0]).collect();
        // SAFETY: `parent` is a live, NUL-terminated UTF-16 buffer.
        let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, parent.as_ptr()) };
    }
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        fs::create_dir_all(dir.path().join("home")).unwrap();
        Self {
            #[cfg(windows)]
            run_key: format!(
                "{TEST_RUN_PARENT}\\{}",
                dir.path().file_name().unwrap().to_string_lossy()
            ),
            dir,
        }
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    #[cfg(target_os = "macos")]
    fn agents_dir(&self) -> PathBuf {
        self.dir.path().join("LaunchAgents")
    }

    fn config_home(&self) -> PathBuf {
        self.dir.path().join("config")
    }

    /// A fake tray program in a folder whose name has a space.
    fn tray(&self) -> PathBuf {
        let dir = self.dir.path().join("My Apps");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(if cfg!(windows) {
            "traction-tray.exe"
        } else {
            "traction-tray"
        });
        fs::write(&path, b"fake tray").unwrap();
        path
    }

    fn cmd(&self, verb: &str, program: &str) -> Command {
        let mut command = Command::new(program);
        command
            .args([verb, "autostart", "--no-load"])
            .env("HOME", self.home())
            .env("USERPROFILE", self.home())
            .env("XDG_CONFIG_HOME", self.config_home())
            .env_remove("ZDOTDIR")
            .stdin(Stdio::null());
        #[cfg(target_os = "macos")]
        command.arg("--launch-agents-dir").arg(self.agents_dir());
        #[cfg(target_os = "linux")]
        command.arg("--config-home").arg(self.config_home());
        #[cfg(windows)]
        command.args(["--windows-run-key", &self.run_key]);
        command
    }

    fn install(&self, extra: &[&Path]) -> Output {
        let mut command = self.cmd("install", BIN);
        for path in extra {
            command.arg("--tray-program").arg(path);
        }
        command.output().expect("run installer")
    }

    fn uninstall(&self) -> Output {
        self.cmd("uninstall", BIN)
            .output()
            .expect("run uninstaller")
    }
}

fn ok(output: &Output) -> &Output {
    assert!(
        output.status.success(),
        "failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The daemon path the installer records: the running binary, canonical.
fn daemon_path() -> String {
    canonical(Path::new(BIN))
}

/// The OS-canonical path; on Windows without the `\\?\` verbatim prefix,
/// as the installer writes it.
fn canonical(path: &Path) -> String {
    let text = fs::canonicalize(path).unwrap().to_str().unwrap().to_owned();
    text.strip_prefix("\\\\?\\")
        .map(str::to_owned)
        .unwrap_or(text)
}

// ---- no Screen Recording path (every OS) ----

#[test]
fn autostart_sources_never_reference_capture() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/install");
    let mut files = vec![root.join("autostart.rs"), root.join("unix_release.rs")];
    for entry in fs::read_dir(root.join("autostart")).unwrap() {
        files.push(entry.unwrap().path());
    }
    assert!(files.len() >= 2);
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        // Only non-test code counts: the scan itself names the words.
        let code = text.split("#[cfg(test)]").next().unwrap();
        for forbidden in ["capture", "visual_proof", "visual-proof", "Screen"] {
            assert!(
                !code.contains(forbidden),
                "{} mentions `{forbidden}`",
                file.display()
            );
        }
    }
}

#[test]
fn install_leaves_visual_proof_off_and_adds_no_capture_arguments() {
    let setup = Setup::new();
    let tray = setup.tray();
    ok(&setup.install(&[&tray]));
    let data_dir = setup.dir.path().join("data");
    let status = Command::new(BIN)
        .args(["visual-proof", "status", "--data-dir"])
        .arg(&data_dir)
        .output()
        .unwrap();
    assert!(
        stdout(&status).contains("visual proof: off"),
        "{}",
        stdout(&status)
    );
    assert!(!data_dir.join("visual_proof.json").exists());
    for text in installed_texts(&setup) {
        for forbidden in ["visual-proof", "capture", "--data-dir"] {
            assert!(!text.contains(forbidden), "{text}");
        }
    }
}

// ---- file based OSes ----

#[cfg(unix)]
fn installed_texts(setup: &Setup) -> Vec<String> {
    entry_paths(setup)
        .iter()
        .filter_map(|path| fs::read_to_string(path).ok())
        .collect()
}

#[cfg(unix)]
fn entry_paths(setup: &Setup) -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        vec![
            setup.agents_dir().join("dev.traction.daemon.plist"),
            setup.agents_dir().join("dev.traction.tray.plist"),
        ]
    }
    #[cfg(target_os = "linux")]
    {
        vec![
            setup
                .config_home()
                .join("systemd/user/traction-daemon.service"),
            setup.config_home().join("autostart/traction-tray.desktop"),
        ]
    }
}

#[cfg(unix)]
fn expected_daemon(program: &str) -> String {
    #[cfg(target_os = "macos")]
    return format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
\t<key>Label</key>\n\t<string>dev.traction.daemon</string>\n\
\t<key>dev.traction.managed</key>\n\t<true/>\n\
\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{program}</string>\n\t</array>\n\
\t<key>RunAtLoad</key>\n\t<true/>\n\
\t<key>KeepAlive</key>\n\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<false/>\n\t</dict>\n\
\t<key>ProcessType</key>\n\t<string>Background</string>\n\
</dict>\n\
</plist>\n"
    );
    #[cfg(target_os = "linux")]
    return format!(
        "# traction: managed by `traction-daemon install autostart`; rerunning it rewrites this file\n\
[Unit]\nDescription=Traction daemon (passive time tracking)\n\n\
[Service]\nType=simple\nExecStart={program}\nRestart=on-failure\n\n\
[Install]\nWantedBy=default.target\n"
    );
}

#[cfg(unix)]
fn expected_tray(program: &str) -> String {
    #[cfg(target_os = "macos")]
    return format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
\t<key>Label</key>\n\t<string>dev.traction.tray</string>\n\
\t<key>dev.traction.managed</key>\n\t<true/>\n\
\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{program}</string>\n\t</array>\n\
\t<key>RunAtLoad</key>\n\t<true/>\n\
\t<key>LimitLoadToSessionType</key>\n\t<string>Aqua</string>\n\
\t<key>ProcessType</key>\n\t<string>Interactive</string>\n\
</dict>\n\
</plist>\n"
    );
    #[cfg(target_os = "linux")]
    return format!(
        "[Desktop Entry]\nType=Application\nName=Traction Tray\n\
Comment=Traction pause and resume menu\nExec={program}\nTerminal=false\n\
X-GNOME-Autostart-enabled=true\nX-Traction-Managed=true\n"
    );
}

/// How a program path with a space is written in each format.
#[cfg(unix)]
fn spaced(path: &str) -> String {
    #[cfg(target_os = "macos")]
    return path.to_owned(); // XML text: spaces need no quoting
    #[cfg(target_os = "linux")]
    return format!("\"{path}\"");
}

#[cfg(unix)]
#[test]
fn writes_exact_entries_with_spaces_in_the_tray_path() {
    let setup = Setup::new();
    let tray = setup.tray();
    let output = setup.install(&[&tray]);
    ok(&output);
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
    let [daemon_file, tray_file] = entry_paths(&setup).try_into().unwrap();
    assert_eq!(
        fs::read_to_string(daemon_file).unwrap(),
        expected_daemon(&daemon_path())
    );
    assert_eq!(
        fs::read_to_string(tray_file).unwrap(),
        expected_tray(&spaced(&canonical(&tray)))
    );
}

#[cfg(unix)]
#[test]
fn install_twice_is_identical() {
    let setup = Setup::new();
    let tray = setup.tray();
    ok(&setup.install(&[&tray]));
    let first = installed_texts(&setup);
    ok(&setup.install(&[&tray]));
    assert_eq!(installed_texts(&setup), first);
    assert_eq!(first.len(), 2);
    #[cfg(target_os = "macos")]
    assert_eq!(fs::read_dir(setup.agents_dir()).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn uninstall_removes_only_marked_entries_and_reports_foreign_ones() {
    let setup = Setup::new();
    let tray = setup.tray();
    ok(&setup.install(&[&tray]));
    let [daemon_file, tray_file] = entry_paths(&setup).try_into().unwrap();
    // The user replaces the tray entry with their own.
    fs::write(&tray_file, "my own entry\n").unwrap();
    let output = setup.uninstall();
    ok(&output);
    assert!(!daemon_file.exists());
    assert_eq!(fs::read_to_string(&tray_file).unwrap(), "my own entry\n");
    assert!(
        stderr(&output).contains(tray_file.to_str().unwrap()),
        "{}",
        stderr(&output)
    );
    // A second run finds nothing of ours and still succeeds.
    ok(&setup.uninstall());
    assert_eq!(fs::read_to_string(&tray_file).unwrap(), "my own entry\n");
}

#[cfg(unix)]
#[test]
fn install_refuses_to_overwrite_a_foreign_entry_and_writes_nothing() {
    let setup = Setup::new();
    let tray = setup.tray();
    let [daemon_file, tray_file] = entry_paths(&setup).try_into().unwrap();
    fs::create_dir_all(tray_file.parent().unwrap()).unwrap();
    fs::write(&tray_file, "my own entry\n").unwrap();
    let output = setup.install(&[&tray]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("not written by Traction"));
    assert!(stderr(&output).contains(tray_file.to_str().unwrap()));
    assert_eq!(fs::read_to_string(&tray_file).unwrap(), "my own entry\n");
    assert!(!daemon_file.exists());
}

#[cfg(unix)]
#[test]
fn missing_tray_program_installs_the_daemon_entry_only_with_a_warning() {
    let setup = Setup::new();
    let missing = setup.dir.path().join("nowhere/traction-tray");
    let output = setup.install(&[&missing]);
    ok(&output);
    assert!(stderr(&output).contains("warning"), "{}", stderr(&output));
    assert!(stderr(&output).contains("traction-tray"));
    let [daemon_file, tray_file] = entry_paths(&setup).try_into().unwrap();
    assert!(daemon_file.exists());
    assert!(!tray_file.exists());
}

#[cfg(unix)]
#[test]
fn default_tray_is_the_helper_next_to_the_daemon_binary() {
    let setup = Setup::new();
    let bin_dir = setup.dir.path().join("Trac tion bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let daemon = bin_dir.join("traction-daemon");
    fs::copy(BIN, &daemon).unwrap();
    fs::write(bin_dir.join("traction-tray"), b"fake tray").unwrap();
    // The copy was just written: run it through the busy-retry.
    let output = exec::output(&mut setup.cmd("install", daemon.to_str().unwrap())).unwrap();
    ok(&output);
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
    let [daemon_file, tray_file] = entry_paths(&setup).try_into().unwrap();
    assert_eq!(
        fs::read_to_string(daemon_file).unwrap(),
        expected_daemon(&spaced(&canonical(&daemon)))
    );
    assert_eq!(
        fs::read_to_string(tray_file).unwrap(),
        expected_tray(&spaced(&canonical(&bin_dir.join("traction-tray"))))
    );
}

#[cfg(target_os = "macos")]
#[test]
fn generated_plists_pass_plutil_lint() {
    let setup = Setup::new();
    let tray = setup.tray();
    ok(&setup.install(&[&tray]));
    for path in entry_paths(&setup) {
        let output = Command::new("plutil")
            .arg("-lint")
            .arg(&path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", stdout(&output));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn generated_unit_passes_systemd_analyze_verify() {
    let setup = Setup::new();
    let tray = setup.tray();
    ok(&setup.install(&[&tray]));
    let unit = &entry_paths(&setup)[0];
    match Command::new("systemd-analyze")
        .args(["--user", "verify"])
        .arg(unit)
        .output()
    {
        Ok(output) => assert!(
            output.status.success(),
            "{}{}",
            stdout(&output),
            stderr(&output)
        ),
        Err(error) => eprintln!("SKIP systemd-analyze verify: tool_unavailable ({error})"),
    }
}

// ---- Windows ----

#[cfg(windows)]
fn installed_texts(setup: &Setup) -> Vec<String> {
    ["Traction Daemon", "Traction Tray"]
        .iter()
        .filter_map(|name| reg_query(&setup.run_key, name))
        .collect()
}

#[cfg(windows)]
fn reg_query(key: &str, name: &str) -> Option<String> {
    let output = Command::new("reg")
        .args(["query", &format!("HKCU\\{key}"), "/v", name])
        .output()
        .unwrap();
    if !output.status.success() {
        return None;
    }
    let text = stdout(&output);
    let line = text.lines().find(|l| l.trim_start().starts_with(name))?;
    let (_, rest) = line.split_once("REG_SZ")?;
    Some(rest.trim().to_owned())
}

#[cfg(windows)]
#[test]
fn windows_run_values_are_quoted_idempotent_and_removed_by_uninstall() {
    let setup = Setup::new();
    let tray = setup.tray();
    ok(&setup.install(&[&tray]));
    let daemon_expected = format!("\"{}\"", daemon_path());
    let tray_expected = format!("\"{}\"", canonical(&tray));
    assert_eq!(
        reg_query(&setup.run_key, "Traction Daemon").as_deref(),
        Some(daemon_expected.as_str())
    );
    assert_eq!(
        reg_query(&setup.run_key, "Traction Tray").as_deref(),
        Some(tray_expected.as_str())
    );
    ok(&setup.install(&[&tray]));
    assert_eq!(
        reg_query(&setup.run_key, "Traction Daemon").as_deref(),
        Some(daemon_expected.as_str())
    );
    ok(&setup.uninstall());
    assert_eq!(reg_query(&setup.run_key, "Traction Daemon"), None);
    assert_eq!(reg_query(&setup.run_key, "Traction Tray"), None);
}

#[cfg(windows)]
#[test]
fn windows_foreign_values_are_refused_then_reported_and_kept() {
    let setup = Setup::new();
    let tray = setup.tray();
    let status = Command::new("reg")
        .args([
            "add",
            &format!("HKCU\\{}", setup.run_key),
            "/v",
            "Traction Tray",
            "/d",
            "C:\\mine\\other.exe --flag",
            "/f",
        ])
        .output()
        .unwrap();
    assert!(status.status.success());
    let output = setup.install(&[&tray]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("not written by Traction"));
    assert_eq!(reg_query(&setup.run_key, "Traction Daemon"), None);
    let output = setup.uninstall();
    ok(&output);
    assert!(stderr(&output).contains("Traction Tray"));
    assert_eq!(
        reg_query(&setup.run_key, "Traction Tray").as_deref(),
        Some("C:\\mine\\other.exe --flag")
    );
}

#[cfg(windows)]
#[test]
fn windows_missing_tray_installs_the_daemon_value_only() {
    let setup = Setup::new();
    let missing = setup.dir.path().join("nowhere\\traction-tray.exe");
    let output = setup.install(&[&missing]);
    ok(&output);
    assert!(stderr(&output).contains("warning"));
    assert!(reg_query(&setup.run_key, "Traction Daemon").is_some());
    assert_eq!(reg_query(&setup.run_key, "Traction Tray"), None);
}
