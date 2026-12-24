//! The packaged command against real local profiles and the real bus.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use common::{BusCaller, canonical, open_db_read_only, poll_until, stored_event_count};
use serde_json::Value;
use tempfile::TempDir;
use traction_daemon::{DaemonConfig, DaemonHandle, SERVER_TOKEN_FILE, SERVER_URL_FILE, TOKEN_FILE};

const BIN: &str = env!("CARGO_BIN_EXE_traction-daemon");
const USER: &str = "private-doctor-user-sentinel";
const ACTIVITY: &str = "private-doctor-activity-sentinel";
const PAIR_TOKEN: &str = "private-doctor-pair-token-sentinel";
const PATH_SENTINEL: &str = "private-doctor-path-sentinel";
const DOCTOR: &str = "/v1/internal/doctor";

struct Profile {
    dir: TempDir,
    home: PathBuf,
    #[cfg(windows)]
    run_key: String,
}

impl Profile {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = canonical(dir.path()).join(PATH_SENTINEL);
        fs::create_dir(&home).unwrap();
        Self {
            #[cfg(windows)]
            run_key: format!(
                "Software\\TractionDoctorTest-{}",
                dir.path().file_name().unwrap().to_string_lossy()
            ),
            dir,
            home,
        }
    }

    fn data(&self) -> PathBuf {
        self.home.join(".traction")
    }

    fn codex(&self) -> PathBuf {
        self.home.join(".codex")
    }

    fn claude(&self) -> PathBuf {
        self.home.join(".claude")
    }

    fn xdg_config(&self) -> PathBuf {
        self.home.join(".config")
    }

    fn opencode_db(&self) -> PathBuf {
        self.home.join("opencode-data").join("opencode.db")
    }

    #[cfg(unix)]
    fn socket(&self) -> PathBuf {
        // Use a short path on macOS (AF_UNIX sun_path has 104 bytes).
        canonical(self.dir.path()).join("d.sock")
    }

    fn command(&self) -> Command {
        let mut command = Command::new(BIN);
        command
            .current_dir(&self.home)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("XDG_CONFIG_HOME", self.xdg_config())
            .env("CODEX_HOME", self.codex())
            .env("CLAUDE_CONFIG_DIR", self.claude())
            .env("OPENCODE_DB", self.opencode_db())
            .env("USER", USER)
            .env("USERNAME", USER)
            .env("LOGNAME", USER)
            .env("PATH", self.home.join("no-programs"))
            .env_remove("TRACTION_TOKEN")
            .env_remove("TRACTION_PORT")
            .env_remove("XDG_RUNTIME_DIR")
            .env_remove("ZDOTDIR");
        command
    }

    fn doctor(&self, data: &Path, port: u16) -> Command {
        let mut cmd = self.command();
        cmd.arg("doctor")
            .arg("--data-dir")
            .arg(data)
            .arg("--port")
            .arg(port.to_string());
        #[cfg(unix)]
        cmd.arg("--socket-path").arg(self.socket());
        #[cfg(windows)]
        cmd.args(["--windows-run-key", &self.run_key]);
        cmd
    }

    fn autostart(&self) {
        self.install_login(&self.home.join("no-tray"));
    }

    fn install_login(&self, tray: &Path) {
        let mut cmd = self.command();
        cmd.args(["install", "autostart", "--no-load", "--tray-program"])
            .arg(tray);
        // The existing installer accepts isolated locations on all OSes.
        #[cfg(target_os = "macos")]
        cmd.arg("--launch-agents-dir")
            .arg(self.home.join("Library/LaunchAgents"));
        #[cfg(windows)]
        cmd.args(["--windows-run-key", &self.run_key]);
        self.assert_installed(cmd.output().unwrap());
        #[cfg(target_os = "linux")]
        {
            let systemd = self.xdg_config().join("systemd/user");
            let wants = systemd.join("default.target.wants");
            fs::create_dir_all(&wants).unwrap();
            let link = wants.join("traction-daemon.service");
            if fs::symlink_metadata(&link).is_err() {
                std::os::unix::fs::symlink("../traction-daemon.service", link).unwrap();
            }
        }
    }

    fn assert_installed(&self, result: Output) {
        assert!(
            result.status.success(),
            "installer failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    }

    fn start(&self, data: &Path, adjust: impl FnOnce(&mut DaemonConfig)) -> DaemonHandle {
        let mut config = DaemonConfig::new(data.to_owned());
        config.http_port = 0;
        config.home_dir = Some(self.home.clone());
        config.claude_config_dir = Some(self.claude());
        config.codex_home = Some(self.codex());
        config.opencode_db = Some(self.opencode_db());
        #[cfg(unix)]
        {
            config.socket_path = self.socket();
        }
        config.writer.commit_interval = Duration::from_millis(30);
        config.finalizer.enabled = false;
        config.commits.enabled = false;
        adjust(&mut config);
        traction_daemon::start(config).unwrap()
    }

    fn settings(&self) -> PathBuf {
        self.claude().join("settings.json")
    }

    fn install_harness(&self, harness: &str, port: u16) {
        let mut cmd = self.command();
        cmd.args(["install", harness, "--port"])
            .arg(port.to_string())
            .arg("--profile")
            .arg(self.home.join("profile"));
        #[cfg(windows)]
        cmd.args(["--windows-env-key", &self.run_key]);
        self.assert_installed(cmd.output().unwrap());
    }

    fn conflict(&self) {
        #[cfg(target_os = "macos")]
        fs::write(self.home.join("Library/LaunchAgents/dev.traction.daemon.plist"),
            b"<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>Label</key><string>private-doctor-activity-sentinel</string></dict></plist>").unwrap();
        #[cfg(target_os = "linux")]
        {
            let wants = self
                .xdg_config()
                .join("systemd/user/default.target.wants/traction-daemon.service");
            fs::remove_file(&wants).unwrap();
            std::os::unix::fs::symlink(self.home.join(ACTIVITY), &wants).unwrap();
        }
        #[cfg(windows)]
        self.assert_installed(
            Command::new("reg.exe")
                .args([
                    "add",
                    &format!("HKCU\\{}", self.run_key),
                    "/v",
                    "Traction Daemon",
                    "/t",
                    "REG_SZ",
                    "/d",
                    ACTIVITY,
                    "/f",
                ])
                .output()
                .unwrap(),
        );
    }
}

#[cfg(windows)]
impl Drop for Profile {
    fn drop(&mut self) {
        let _ = Command::new("reg.exe")
            .args(["delete", &format!("HKCU\\{}", self.run_key), "/f"])
            .output();
    }
}

fn report(mut cmd: Command, code: i32, extra_redactions: &[&str]) -> Value {
    let text = cmd.output().unwrap();
    let json = cmd.arg("--json").output().unwrap();
    for output in [&text, &json] {
        assert_eq!(
            output.status.code(),
            Some(code),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(
            output.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        for sentinel in [USER, ACTIVITY, PAIR_TOKEN, PATH_SENTINEL]
            .iter()
            .copied()
            .chain(extra_redactions.iter().copied())
        {
            assert!(!stdout.contains(sentinel), "doctor echoed private input");
        }
    }
    let document: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(document["schema_version"], 1);
    let rows = document["checks"].as_array().unwrap();
    let lines = String::from_utf8_lossy(&text.stdout);
    let sources = document["codex_sources"].as_array().unwrap();
    assert_eq!(lines.lines().count(), rows.len() + sources.len());
    for (line, row) in lines.lines().zip(rows) {
        assert_eq!(
            line,
            format!(
                "{} [{}] {} — {}",
                row["check"].as_str().unwrap(),
                row["status"].as_str().unwrap(),
                row["code"].as_str().unwrap(),
                row["guidance"].as_str().unwrap()
            )
        );
    }
    document
}

fn check<'a>(report: &'a Value, name: &str) -> &'a str {
    report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["check"] == name)
        .unwrap_or_else(|| panic!("missing {name} check"))["code"]
        .as_str()
        .unwrap()
}

/// Include contents, symlink targets and directory names. Called with the
/// daemon stopped, so its own scheduled writes cannot muddy the comparison.
fn tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(path: &Path, root: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let kind = entry.file_type().unwrap();
            let contents = if kind.is_dir() {
                walk(&path, root, files);
                Vec::new()
            } else if kind.is_symlink() {
                fs::read_link(&path)
                    .unwrap()
                    .as_os_str()
                    .as_encoded_bytes()
                    .to_vec()
            } else {
                fs::read(&path).unwrap()
            };
            files.insert(path.strip_prefix(root).unwrap().to_owned(), contents);
        }
    }
    let mut files = BTreeMap::new();
    walk(root, root, &mut files);
    files
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn fresh_profile_and_bad_invocation_are_read_only_and_shareable() {
    let profile = Profile::new();
    let before = tree(profile.dir.path());
    let fresh = report(profile.doctor(&profile.data(), free_port()), 1, &[]);
    assert_eq!(check(&fresh, "daemon_bus"), "daemon_token_missing");
    assert_eq!(check(&fresh, "auto_start"), "login_entry_missing");
    assert_eq!(check(&fresh, "pairing"), "device_unpaired");
    assert_eq!(check(&fresh, "visual_proof"), "visual_proof_off");
    let mut bad = profile.command();
    bad.args(["doctor", "--unknown", ACTIVITY]);
    assert_eq!(check(&report(bad, 2, &[]), "invocation"), "bad_invocation");
    assert_eq!(tree(profile.dir.path()), before);
}

#[test]
fn codex_only_profile_uses_real_worker_health_without_recording_events() {
    let profile = Profile::new();
    profile.autostart();
    let sessions = profile.codex().join("sessions/2026/12/02");
    fs::create_dir_all(&sessions).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/codex/normal-multi-tool/rollouts");
    let fixture = fs::read_dir(fixture)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let path = sessions.join(fixture.file_name().unwrap());
    let project = profile.home.join("codex-project");
    fs::create_dir(&project).unwrap();
    let daemon = profile.start(&profile.data(), |_| {});
    // Append a captured rollout after startup. Replace placeholders in JSON
    // strings using their JSON-escaped forms on all OSes.
    let escaped = |path: &Path| {
        serde_json::to_string(path.to_str().unwrap())
            .unwrap()
            .trim_matches('"')
            .to_owned()
    };
    let transcript = fs::read_to_string(&fixture)
        .unwrap()
        .replace("<REPO>", &escaped(&project))
        .replace("<HOME>", &escaped(&profile.home))
        .replace("<CODEX_HOME>", &escaped(&profile.codex()))
        .replace("<TMP>", &escaped(&profile.home.join("tmp")))
        .replace("<HOST>", ACTIVITY)
        .replace("<USER>", USER);
    fs::write(path, format!("{transcript}\n")).unwrap();
    fs::write(profile.codex().join("state_5.sqlite"), ACTIVITY).unwrap();
    let db = open_db_read_only(&profile.data());
    let expected_offset = i64::try_from(transcript.len() + 1).unwrap();
    poll_until(Duration::from_secs(15), "the whole Codex fixture", || {
        db.query_row("SELECT EXISTS(SELECT 1 FROM transcript_offset WHERE harness_id = 'codex-cli' AND offset = ?1)", [expected_offset], |r| r.get::<_, bool>(0))
            .ok().filter(|complete| *complete)
    });
    let before = stored_event_count(&db);
    assert!(before > 0);
    let token = fs::read_to_string(profile.data().join(TOKEN_FILE)).unwrap();
    let ok = report(
        profile.doctor(&profile.data(), daemon.local_addr().port()),
        0,
        &[&token],
    );
    assert_eq!(check(&ok, "daemon_bus"), "bus_authenticated");
    #[cfg(unix)]
    assert_eq!(check(&ok, "unix_bus"), "bus_authenticated");
    assert_eq!(check(&ok, "auto_start"), "login_enabled");
    assert_eq!(check(&ok, "tray_helper"), "tray_not_configured");
    assert_eq!(check(&ok, "claude_hooks"), "optional_harness_absent");
    assert_eq!(check(&ok, "opencode_plugin"), "optional_harness_absent");
    assert_eq!(check(&ok, "codex_tailer"), "tailer_ready");
    assert_eq!(ok["codex_sources"][0]["watch"], "ready");
    assert_eq!(ok["codex_sources"][0]["evidence"], "processed");
    assert!(ok["codex_sources"][0]["last_processed_ms"].is_i64());
    assert_eq!(check(&ok, "visual_proof"), "visual_proof_off");
    assert_eq!(check(&ok, "pairing"), "device_unpaired");
    #[cfg(any(target_os = "macos", windows))]
    assert_eq!(check(&ok, "telemetry"), "telemetry_reduced");
    assert_eq!(stored_event_count(&db), before);

    let bus = BusCaller::new(daemon.local_addr(), token.clone());
    for (status, header, value) in [
        (403, "Host", "foreign.test"),
        (403, "Origin", "https://foreign.test"),
        (401, "Authorization", ACTIVITY),
    ] {
        let response = bus.request("GET", DOCTOR).header(header, value).send();
        assert_eq!(response.status, status, "{}", response.body);
        assert!(!response.body.contains(ACTIVITY));
    }
    let post = bus.request("POST", DOCTOR).send();
    assert_eq!(post.status, 405);
    assert_eq!(post.header("allow"), Some("GET"));

    let false_token = if token == "a".repeat(64) {
        "b".repeat(64)
    } else {
        "a".repeat(64)
    };
    fs::write(profile.data().join(TOKEN_FILE), &false_token).unwrap();
    let broken = report(
        profile.doctor(&profile.data(), daemon.local_addr().port()),
        1,
        &[&token, &false_token],
    );
    assert_eq!(check(&broken, "daemon_bus"), "bus_token_rejected");
    fs::write(profile.data().join(TOKEN_FILE), &token).unwrap();
    drop(db);
    let port = daemon.local_addr().port();
    daemon.shutdown().unwrap();
    let before = tree(profile.dir.path());
    let stopped = report(profile.doctor(&profile.data(), port), 1, &[&token]);
    assert_eq!(check(&stopped, "daemon_bus"), "bus_unreachable");
    assert_eq!(check(&stopped, "codex_tailer"), "tailer_unchecked");
    assert_eq!(tree(profile.dir.path()), before);
}

#[test]
fn reports_a_missing_configured_hook_login_conflict_and_plugin_damage_without_repair() {
    let profile = Profile::new();
    profile.autostart();
    let tray = profile.home.join(if cfg!(windows) {
        "traction-tray.exe"
    } else {
        "traction-tray"
    });
    fs::copy(BIN, &tray).unwrap();
    profile.install_login(&tray);
    fs::remove_file(tray).unwrap();
    fs::create_dir_all(profile.claude().join("projects")).unwrap();
    let daemon = profile.start(&profile.data(), |_| {});
    let port = daemon.local_addr().port();
    profile.install_harness("claude-code", port);
    profile.install_harness("opencode", port);
    let mut cmd = profile.doctor(&profile.data(), port);
    cmd.env("TRACTION_PORT", port.to_string());
    let installed = report(cmd, 1, &[]);
    assert_eq!(check(&installed, "tray_helper"), "tray_entry_missing");
    assert_eq!(check(&installed, "claude_hooks"), "claude_hooks_ready");
    assert_eq!(check(&installed, "claude_fallback"), "tailer_ready");
    assert_eq!(
        check(&installed, "opencode_plugin"),
        "opencode_plugin_ready"
    );
    assert_eq!(check(&installed, "opencode_fallback"), "tailer_waiting");

    let mut settings: Value =
        serde_json::from_slice(&fs::read(profile.settings()).unwrap()).unwrap();
    settings["hooks"]
        .as_object_mut()
        .unwrap()
        .remove("StopFailure");
    settings["other"] = Value::String(ACTIVITY.into());
    fs::write(profile.settings(), serde_json::to_vec(&settings).unwrap()).unwrap();
    fs::remove_file(profile.xdg_config().join("opencode/plugins/traction.ts")).unwrap();
    profile.conflict();
    daemon.shutdown().unwrap();
    let before = tree(profile.dir.path());
    let broken = report(profile.doctor(&profile.data(), port), 1, &[]);
    assert_eq!(check(&broken, "auto_start"), "login_entry_conflict");
    assert_eq!(check(&broken, "claude_hooks"), "claude_hook_missing");
    assert_eq!(check(&broken, "opencode_plugin"), "opencode_plugin_missing");
    assert_eq!(tree(profile.dir.path()), before);
}

#[test]
fn open_code_jsonc_registration_is_checked_without_loading_a_plugin() {
    let profile = Profile::new();
    let script = profile.home.join("traction.ts");
    fs::write(
        &script,
        include_str!("../../../packages/opencode-plugin/src/traction.ts"),
    )
    .unwrap();
    let config = profile.home.join("opencode.jsonc");
    let port = free_port();
    for (key, spelling) in [
        ("plugin", r#""./traction.ts""#),
        ("plugins", r#"["./traction.ts", {"example":"ignored"}]"#),
    ] {
        fs::write(
            &config,
            format!("{{\n// OpenCode registration\n\"{key}\": [{spelling},],\n}}"),
        )
        .unwrap();
        let before = tree(profile.dir.path());
        let mut cmd = profile.doctor(&profile.data(), port);
        cmd.env("TRACTION_PORT", port.to_string());
        let report = report(cmd, 1, &[]);
        assert_eq!(check(&report, "opencode_plugin"), "opencode_plugin_ready");
        assert_eq!(tree(profile.dir.path()), before);
    }
    fs::remove_file(&script).unwrap();
    let missing = report(profile.doctor(&profile.data(), port), 1, &[]);
    assert_eq!(
        check(&missing, "opencode_plugin"),
        "opencode_plugin_missing"
    );
    #[cfg(unix)]
    {
        fs::create_dir_all(profile.codex()).unwrap();
        let db = profile.codex().join("state_5.sqlite");
        fs::write(
            &db,
            include_str!("../../../packages/opencode-plugin/src/traction.ts"),
        )
        .unwrap();
        std::os::unix::fs::symlink(db, script).unwrap();
        assert_eq!(
            check(
                &report(profile.doctor(&profile.data(), port), 1, &[]),
                "opencode_plugin"
            ),
            "opencode_plugin_invalid"
        );
    }
}

#[test]
fn a_paired_backlog_stays_local_with_no_server_and_the_local_probe_is_bounded() {
    let profile = Profile::new();
    profile.autostart();
    let device = common::chain::Device::sealed(1);
    let data = device.dir();
    // The peer cannot respond. The daemon's normal sync pass times out and
    // marks the upload buffered. Doctor itself never connects to this server.
    let offline = TcpListener::bind("127.0.0.1:0").unwrap();
    offline.set_nonblocking(true).unwrap();
    fs::write(
        data.join(SERVER_URL_FILE),
        format!("http://{}", offline.local_addr().unwrap()),
    )
    .unwrap();
    fs::write(data.join(SERVER_TOKEN_FILE), PAIR_TOKEN).unwrap();
    let daemon = profile.start(data, |cfg| {
        cfg.sync.request_timeout = Duration::from_millis(100);
        cfg.sync.backoff_base = Duration::from_secs(20);
        cfg.sync.backoff_max = Duration::from_secs(20);
    });
    let port = daemon.local_addr().port();
    poll_until(Duration::from_secs(15), "offline queue", || {
        let output = profile.doctor(data, port).arg("--json").output().unwrap();
        let report = serde_json::from_slice(&output.stdout).unwrap();
        (check(&report, "sync") == "sync_buffered").then_some(())
    });
    drop(offline.accept().expect("normal sync tried once"));
    let ok = report(profile.doctor(data, port), 0, &[]);
    assert_eq!(check(&ok, "pairing"), "device_paired");
    assert_eq!(check(&ok, "sync"), "sync_buffered");
    assert!(offline.accept().is_err(), "doctor caused an upload");
    daemon.shutdown().unwrap();
    let before = tree(data);
    let endpoint = TcpListener::bind("127.0.0.1:0").unwrap();
    let start = Instant::now();
    let stopped = report(
        profile.doctor(data, endpoint.local_addr().unwrap().port()),
        1,
        &[],
    );
    assert!(start.elapsed() < Duration::from_secs(6));
    assert_eq!(check(&stopped, "daemon_bus"), "bus_unreachable");
    assert_eq!(check(&stopped, "pairing"), "device_paired");
    assert_eq!(check(&stopped, "sync"), "sync_unchecked");
    assert_eq!(tree(data), before);
    assert!(
        offline.accept().is_err(),
        "offline doctor contacted the paired server"
    );
}
