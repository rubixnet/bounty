//! `traction-daemon install opencode` (Seam C): the real binary writes the
//! plugin and V1 command files into a temp OpenCode config folder and the
//! `TRACTION_TOKEN` block into a temp profile, with a fake `opencode`
//! program printing chosen versions.
//!
//! Nothing touches the user's real config: every run passes `--config-dir`,
//! `--opencode-program` and `--profile`, points `HOME`/`USERPROFILE`/
//! `XDG_CONFIG_HOME` at a temp home, and on Windows redirects the per-user
//! env var to a scratch `HKCU` key that is deleted afterwards.

#[path = "common/exec.rs"]
mod exec;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_traction-daemon");
const PLUGIN_SOURCE: &str = include_str!("../../../packages/opencode-plugin/src/traction.ts");
const PLUGIN_MARKER: &str = "traction-opencode-plugin: managed by traction-daemon install opencode";

struct Setup {
    dir: TempDir,
    opencode: PathBuf,
    #[cfg(windows)]
    env_key: String,
}

#[cfg(windows)]
const TEST_ENV_PARENT: &str = "Software\\TractionTest";

#[cfg(windows)]
impl Drop for Setup {
    fn drop(&mut self) {
        let _ = Command::new("reg")
            .args(["delete", &format!("HKCU\\{}", self.env_key), "/f"])
            .output();
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteKeyW};
        let parent: Vec<u16> = TEST_ENV_PARENT.encode_utf16().chain([0]).collect();
        // SAFETY: `parent` is a live, NUL-terminated UTF-16 buffer.
        let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, parent.as_ptr()) };
    }
}

impl Setup {
    fn new() -> Self {
        Self::with_opencode_output("1.19.6")
    }

    fn with_opencode_output(output: &str) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let opencode = fake_program(dir.path(), "opencode", output);
        fs::create_dir_all(dir.path().join("home")).unwrap();
        Self {
            #[cfg(windows)]
            env_key: format!(
                "{TEST_ENV_PARENT}\\{}",
                dir.path().file_name().unwrap().to_string_lossy()
            ),
            dir,
            opencode,
        }
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn config_dir(&self) -> PathBuf {
        self.dir.path().join("opencode")
    }

    fn profile(&self) -> PathBuf {
        self.home().join(".zshrc")
    }

    fn bare_command(&self) -> Command {
        let mut command = Command::new(BIN);
        command
            .args(["install", "opencode"])
            .env("HOME", self.home())
            .env("USERPROFILE", self.home())
            .env("XDG_CONFIG_HOME", self.home().join(".config"))
            .env_remove("ZDOTDIR")
            .stdin(Stdio::null());
        #[cfg(windows)]
        command.args(["--windows-env-key", &self.env_key]);
        command
    }

    fn command(&self) -> Command {
        let mut command = self.bare_command();
        command
            .arg("--config-dir")
            .arg(self.config_dir())
            .arg("--opencode-program")
            .arg(&self.opencode)
            .arg("--profile")
            .arg(self.profile());
        command
    }

    fn install(&self) -> Output {
        self.command().output().expect("run installer")
    }

    fn install_ok(&self) -> Output {
        let output = self.install();
        assert!(
            output.status.success(),
            "installer failed: {}",
            stderr(&output)
        );
        output
    }
}

fn fake_program(dir: &Path, name: &str, output: &str) -> PathBuf {
    let dir = dir.join("bin");
    fs::create_dir_all(&dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        fs::write(&path, format!("#!/bin/sh\necho '{output}'\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        // The installer runs it; never while a fork still holds it open.
        exec::settle(&path, &[]);
        path
    }
    #[cfg(windows)]
    {
        let path = dir.join(format!("{name}.cmd"));
        fs::write(&path, format!("@echo off\r\necho {output}\r\n")).unwrap();
        path
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

const COMMANDS: [(&str, &str); 2] = [("stop-track.md", "paused"), ("resume-track.md", "resumed")];

#[test]
fn the_plugin_and_command_files_are_written() {
    let setup = Setup::new();

    let output = setup.install_ok();

    let plugin = fs::read(setup.config_dir().join("plugins").join("traction.ts")).unwrap();
    assert_eq!(
        plugin,
        PLUGIN_SOURCE.as_bytes(),
        "bytes equal the package source"
    );
    assert!(
        PLUGIN_SOURCE
            .lines()
            .next()
            .unwrap()
            .contains(PLUGIN_MARKER)
    );
    for (file, verb) in COMMANDS {
        let text = fs::read_to_string(setup.config_dir().join("command").join(file)).unwrap();
        assert!(text.starts_with("---\ndescription: "), "{text}");
        assert!(text.contains("traction-daemon install opencode"), "{text}");
        assert!(
            text.ends_with(&format!(
                "---\nTraction isn't running; tracking was not {verb}.\n"
            )),
            "{text}"
        );
    }
    let profile = fs::read_to_string(setup.profile()).unwrap();
    assert!(profile.contains("TRACTION_TOKEN"), "{profile}");
    assert!(
        stderr(&output).is_empty(),
        "no warnings: {}",
        stderr(&output)
    );
}

#[test]
fn opencode_json_is_never_modified() {
    let setup = Setup::new();
    fs::create_dir_all(setup.config_dir()).unwrap();
    let config = setup.config_dir().join("opencode.json");
    let text = "{\n  \"model\": \"x\",\n  \"plugin\": [\"other-plugin\"]\n}\n";
    fs::write(&config, text).unwrap();
    let before = fs::metadata(&config).unwrap().modified().unwrap();

    let output = setup.install_ok();

    assert_eq!(fs::read_to_string(&config).unwrap(), text);
    assert_eq!(fs::metadata(&config).unwrap().modified().unwrap(), before);
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
    assert!(!setup.config_dir().join("opencode.jsonc").exists());
}

#[test]
fn rerunning_is_idempotent() {
    let setup = Setup::new();
    setup.install_ok();
    let snapshot = |setup: &Setup| {
        let mut all = vec![fs::read(setup.profile()).unwrap()];
        all.push(fs::read(setup.config_dir().join("plugins").join("traction.ts")).unwrap());
        for (file, _) in COMMANDS {
            all.push(fs::read(setup.config_dir().join("command").join(file)).unwrap());
        }
        all
    };
    let first = snapshot(&setup);

    let output = setup.install_ok();

    assert_eq!(snapshot(&setup), first);
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
}

#[test]
fn an_edited_traction_file_is_rewritten() {
    let setup = Setup::new();
    setup.install_ok();
    let plugin = setup.config_dir().join("plugins").join("traction.ts");
    fs::write(&plugin, format!("// {PLUGIN_MARKER}\n// stale\n")).unwrap();

    setup.install_ok();

    assert_eq!(fs::read(&plugin).unwrap(), PLUGIN_SOURCE.as_bytes());
}

#[test]
fn a_same_named_file_without_the_marker_is_refused_and_nothing_is_written() {
    for foreign in ["plugins/traction.ts", "command/resume-track.md"] {
        let setup = Setup::new();
        let path = setup.config_dir().join(foreign);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "mine\n").unwrap();

        let output = setup.install();

        assert!(!output.status.success(), "{foreign}");
        assert!(
            stderr(&output).contains("not written by Traction"),
            "{}",
            stderr(&output)
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "mine\n");
        for other in [
            "plugins/traction.ts",
            "command/stop-track.md",
            "command/resume-track.md",
        ] {
            if other != foreign {
                assert!(
                    !setup.config_dir().join(other).exists(),
                    "{foreign}: {other}"
                );
            }
        }
        assert!(!setup.profile().exists(), "no profile written either");
    }
}

#[test]
fn a_missing_opencode_warns_but_installs() {
    let setup = Setup::new();
    let output = setup
        .command()
        .arg("--opencode-program")
        .arg(setup.dir.path().join("no-opencode"))
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("could not check the OpenCode version"),
        "{}",
        stderr(&output)
    );
    assert!(
        setup
            .config_dir()
            .join("plugins")
            .join("traction.ts")
            .exists()
    );
}

#[test]
fn an_unsupported_major_warns_and_both_supported_majors_do_not() {
    let setup = Setup::with_opencode_output("3.0.1");
    let output = setup.install_ok();
    assert!(
        stderr(&output).contains("OpenCode 3.0.1 is not major 1 or 2"),
        "{}",
        stderr(&output)
    );
    assert!(
        setup
            .config_dir()
            .join("plugins")
            .join("traction.ts")
            .exists()
    );

    let setup = Setup::with_opencode_output("2.4.3");
    assert!(stderr(&setup.install_ok()).is_empty());
}

#[test]
fn a_registration_in_opencode_json_warns() {
    for (name, text) in [
        ("opencode.json", r#"{"plugin": ["@acme/Traction-plugin"]}"#),
        (
            "opencode.jsonc",
            "{\n  // mine\n  \"plugins\": [\n    [\"./x\", {}], \"file:///c/traction.ts\",\n  ],\n}\n",
        ),
    ] {
        let setup = Setup::new();
        fs::create_dir_all(setup.config_dir()).unwrap();
        fs::write(setup.config_dir().join(name), text).unwrap();

        let output = setup.install_ok();

        assert!(
            stderr(&output).contains(name),
            "{name}: {}",
            stderr(&output)
        );
        assert!(
            setup
                .config_dir()
                .join("plugins")
                .join("traction.ts")
                .exists()
        );
    }
}

#[test]
fn traction_outside_the_plugin_key_is_not_a_registration() {
    let setup = Setup::new();
    fs::create_dir_all(setup.config_dir()).unwrap();
    fs::write(
        setup.config_dir().join("opencode.json"),
        r#"{"instructions": ["traction.md"], "plugin": ["other"], "share": "traction"}"#,
    )
    .unwrap();

    assert!(stderr(&setup.install_ok()).is_empty());
}

#[test]
fn another_marked_plugin_file_warns() {
    let setup = Setup::new();
    let other = setup.config_dir().join("plugin").join("old-traction.js");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, format!("// {PLUGIN_MARKER}\n")).unwrap();
    let unrelated = setup.config_dir().join("plugins").join("mine.ts");
    fs::create_dir_all(unrelated.parent().unwrap()).unwrap();
    fs::write(&unrelated, "export default {}\n").unwrap();

    let output = setup.install_ok();

    let err = stderr(&output);
    assert!(err.contains("old-traction.js"), "{err}");
    assert!(!err.contains("mine.ts"), "{err}");
}

#[test]
fn a_non_default_port_warns_to_export_traction_port() {
    let setup = Setup::new();
    let output = setup.command().args(["--port", "5000"]).output().unwrap();
    assert!(output.status.success());
    assert!(
        stderr(&output).contains("TRACTION_PORT=5000"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn the_default_config_dir_follows_xdg_config_home() {
    let setup = Setup::new();
    let xdg = setup.dir.path().join("xdg");
    let output = setup
        .bare_command()
        .env("XDG_CONFIG_HOME", &xdg)
        .arg("--opencode-program")
        .arg(&setup.opencode)
        .arg("--profile")
        .arg(setup.profile())
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        xdg.join("opencode")
            .join("plugins")
            .join("traction.ts")
            .exists()
    );

    let output = setup
        .bare_command()
        .env_remove("XDG_CONFIG_HOME")
        .arg("--opencode-program")
        .arg(&setup.opencode)
        .arg("--profile")
        .arg(setup.profile())
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(
        setup
            .home()
            .join(".config/opencode/plugins/traction.ts")
            .exists()
    );
}

#[test]
fn a_user_plugin_mentioning_the_marker_later_is_refused() {
    let setup = Setup::new();
    let path = setup.config_dir().join("plugins").join("traction.ts");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mine = format!("export default {{}}\n// see {PLUGIN_MARKER}\n");
    fs::write(&path, &mine).unwrap();

    let output = setup.install();

    assert!(!output.status.success());
    assert!(stderr(&output).contains("not written by Traction"));
    assert_eq!(fs::read_to_string(&path).unwrap(), mine);
}

#[test]
fn a_command_file_with_the_marker_only_in_its_body_is_refused() {
    let setup = Setup::new();
    let path = setup.config_dir().join("command").join("stop-track.md");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mine = "---\ndescription: mine\n---\n# traction: managed by `traction-daemon install opencode`; rerunning it rewrites this file\n";
    fs::write(&path, mine).unwrap();

    assert!(!setup.install().status.success());
    assert_eq!(fs::read_to_string(&path).unwrap(), mine);
}

#[test]
fn flags_of_the_other_harness_get_a_specific_error() {
    let setup = Setup::new();
    for (harness, flag, only) in [
        ("opencode", "--settings", "claude-code"),
        ("opencode", "--claude-program", "claude-code"),
        ("claude-code", "--config-dir", "opencode"),
        ("claude-code", "--opencode-program", "opencode"),
    ] {
        let mut command = Command::new(BIN);
        command
            .args(["install", harness, flag, "x"])
            .env("HOME", setup.home())
            .env("USERPROFILE", setup.home())
            .env("XDG_CONFIG_HOME", setup.home().join(".config"));
        let output = command.output().unwrap();
        assert!(!output.status.success());
        assert!(
            stderr(&output).contains(&format!("`{flag}` is only for `install {only}`")),
            "{}",
            stderr(&output)
        );
    }
}

#[test]
fn the_missing_opencode_warning_names_the_program_flag() {
    let setup = Setup::new();
    let output = setup
        .command()
        .arg("--opencode-program")
        .arg(setup.dir.path().join("no-opencode"))
        .output()
        .unwrap();
    assert!(
        stderr(&output).contains("--opencode-program <path>"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn a_huge_opencode_json_skips_the_scan_with_a_warning() {
    let setup = Setup::new();
    fs::create_dir_all(setup.config_dir()).unwrap();
    let mut text = String::from("{\"plugin\": [\"traction\"], \"pad\": \"");
    text.push_str(&"x".repeat(300 * 1024));
    text.push_str("\"}");
    fs::write(setup.config_dir().join("opencode.json"), text).unwrap();

    let output = setup.install_ok();

    assert!(
        stderr(&output).contains("skipped the duplicate-registration check"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn malformed_opencode_json_never_panics_or_stops_the_install() {
    let cases: [&[u8]; 4] = [
        b"{\"plugin\": [\"a\", ",
        b"{\"plugin\": [\"a\\",
        b"{\"plugin\": [\"a\\\"",
        b"{\"plugin\": [\"\xff\xfe traction \xff\"]}",
    ];
    for (i, bytes) in cases.iter().enumerate() {
        let setup = Setup::new();
        fs::create_dir_all(setup.config_dir()).unwrap();
        fs::write(setup.config_dir().join("opencode.json"), bytes).unwrap();

        let output = setup.install();

        assert!(output.status.success(), "case {i}: {}", stderr(&output));
        assert!(!stderr(&output).contains("panicked"), "case {i}");
    }
}

#[test]
fn only_script_files_in_the_plugin_dirs_are_scanned() {
    let setup = Setup::new();
    let notes = setup.config_dir().join("plugins").join("notes.md");
    fs::create_dir_all(notes.parent().unwrap()).unwrap();
    fs::write(&notes, format!("// {PLUGIN_MARKER}\n")).unwrap();

    assert!(stderr(&setup.install_ok()).is_empty());
}

#[test]
fn major_2_writes_the_plugin_but_no_command_files() {
    // On 2.4.3 a `command/*.md` file wins over the plugin's own command of
    // the same name (fixture `command-collision`), so none is written.
    let setup = Setup::with_opencode_output("2.4.3");
    let output = setup.install_ok();
    assert!(
        setup
            .config_dir()
            .join("plugins")
            .join("traction.ts")
            .exists()
    );
    for (file, _) in COMMANDS {
        assert!(!setup.config_dir().join("command").join(file).exists());
    }
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
}

#[test]
fn major_2_removes_traction_command_files_but_not_foreign_ones() {
    let mut setup = Setup::new();
    setup.install_ok();
    let (own, _) = COMMANDS[0];
    let (other, _) = COMMANDS[1];
    fs::write(setup.config_dir().join("command").join(other), "mine\n").unwrap();

    setup.opencode = fake_program(setup.dir.path(), "opencode2", "2.4.3");
    let v2 = setup;
    let output = v2.install_ok();

    assert!(!v2.config_dir().join("command").join(own).exists());
    assert_eq!(
        fs::read_to_string(v2.config_dir().join("command").join(other)).unwrap(),
        "mine\n",
        "a file without the Traction marker is left alone"
    );
    assert!(stderr(&output).contains("removed"), "{}", stderr(&output));
}
