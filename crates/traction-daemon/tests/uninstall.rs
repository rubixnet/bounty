#![cfg(any(target_os = "macos", target_os = "linux", windows))]

mod common;

use common::{BusCaller, open_db_read_only, stored_event_count};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use traction_daemon::{TOKEN_FILE, VaultKey};

const BIN: &str = env!("CARGO_BIN_EXE_traction-daemon");
const EXE: &str = std::env::consts::EXE_SUFFIX;

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn cli(program: &Path, home: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("XDG_CONFIG_HOME", home.join("harness settings"))
        .env("CLAUDE_CONFIG_DIR", home.join("Claude settings"))
        .env("CODEX_HOME", home.join("codex"))
        .env("OPENCODE_DB", ":memory:")
        .env_remove("XDG_RUNTIME_DIR")
        .env_remove("ZDOTDIR");
    command
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn executable(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}{EXE}"))
}

fn receipt_entry(path: &Path, kind: &str) -> Value {
    let digest = Sha256::digest(fs::read(path).unwrap());
    let hash: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    json!({
        "kind": kind, "path": path, "origin": "created",
        "fingerprint": {
            "target": path.canonicalize().unwrap(),
            "sha256": hash,
        },
    })
}

fn start(program: &Path, home: &Path, data: &Path) -> (Daemon, BusCaller) {
    let mut command = cli(program, home);
    command
        .arg("--data-dir")
        .arg(data)
        .args(["--port", "0"])
        .stderr(Stdio::piped());
    #[cfg(unix)]
    command
        .arg("--socket-path")
        .arg(data.with_extension("sock"));
    let mut process = Daemon(command.spawn().unwrap());
    use std::io::BufRead;
    let stderr = process.0.stderr.take().unwrap();
    let addr = std::io::BufReader::new(stderr)
        .lines()
        .map_while(Result::ok)
        .find_map(|line| {
            line.strip_prefix("traction-daemon: listening on ")
                .and_then(|addr| addr.parse().ok())
        })
        .expect("daemon never reached the bus");
    let token = fs::read_to_string(data.join(TOKEN_FILE)).unwrap();
    (process, BusCaller::new(addr, token.trim().to_owned()))
}

#[test]
fn preview_flush_and_retry_preserve_a_custom_installation() {
    // Short paths keep the daemon's Unix socket below the macOS limit.
    #[cfg(unix)]
    let root = tempfile::tempdir_in("/tmp").unwrap();
    #[cfg(windows)]
    let root = tempfile::tempdir().unwrap();
    let root = common::canonical(root.path());
    let home = root.join("home");
    let data = root.join("custom data");
    let bin = home.join("custom bin");
    let daemon = executable(&bin, "traction-daemon");
    let installed_cli = executable(&bin, "traction");
    let recovery_cli = executable(&root, "recovery");
    let tray = executable(&bin, "traction-tray");

    fs::create_dir_all(&bin).unwrap();
    for target in [&daemon, &installed_cli, &recovery_cli, &tray] {
        fs::copy(BIN, target).unwrap();
    }
    let project = home.join("project");
    fs::create_dir(&project).unwrap();
    let plugin_dir = home.join("old-xdg/opencode/plugins");
    fs::create_dir_all(&plugin_dir).unwrap();
    let plugin = plugin_dir.join("traction.ts");
    fs::write(&plugin, b"managed plugin").unwrap();
    let registration = plugin_dir.with_file_name("opencode.jsonc");
    let user_registration =
        b"{\n // user added this\n \"plugin\": [\"@traction/opencode-plugin\", \"other\",],\n}\n";
    fs::write(&registration, user_registration).unwrap();
    let command = plugin_dir.join("stop-track.md");
    fs::write(&command, b"managed command").unwrap();

    let (mut child, bus) = start(&daemon, &home, &data);
    let before = open_db_read_only(&data);
    before.execute_batch("BEGIN").unwrap();
    let count = stored_event_count(&before);
    let key = fs::read(data.join("signing.key")).unwrap();
    let secret = fs::read(data.join("device.secret")).unwrap();
    VaultKey::load_or_create(&data).unwrap();
    let vault_key = fs::read(data.join("vault/vault.key")).unwrap();
    let export = home.join("saved.traction-bundle");
    fs::write(&export, b"exported bundle").unwrap();

    let receipt = data.join(if cfg!(windows) {
        "install-windows.json"
    } else if cfg!(target_os = "macos") {
        "install-macos.json"
    } else {
        "install-linux.json"
    });
    let record = json!({
        "schema": 1, "version": env!("CARGO_PKG_VERSION"),
        "entries": [
            receipt_entry(&installed_cli, "binary"), receipt_entry(&daemon, "binary"),
            receipt_entry(&tray, "binary"), receipt_entry(&plugin, "opencode_plugin"),
            receipt_entry(&command, "command"),
        ],
    });
    let record = serde_json::to_vec(&record).unwrap();
    fs::write(&receipt, &record).unwrap();
    fs::write(&command, b"user's later command edit").unwrap();
    // Model an interruption after a previous run removed one owned artifact.
    fs::remove_file(&tray).unwrap();

    let uninstall = |program: &Path, data_dir: &Path, port: u16| {
        let mut command = cli(program, &home);
        command
            .args(["uninstall", "--data-dir"])
            .arg(data_dir)
            .args(["--port", &port.to_string()]);
        command
    };
    let preview = success(
        uninstall(&installed_cli, &data, bus.port())
            .arg("--dry-run")
            .output()
            .unwrap(),
    );
    for fragment in [
        "Stop and flush daemon",
        "traction.ts",
        "stop-track.md",
        "opencode.jsonc",
        "Keep local history",
    ] {
        assert!(preview.contains(fragment), "{preview}");
    }
    assert!(child.0.try_wait().unwrap().is_none());
    assert_eq!(bus.request("GET", "/v1/pause").send().status, 200);
    assert!(!data.join("release-install.lock").exists());
    assert_eq!(fs::read(&receipt).unwrap(), record);
    assert_eq!(fs::read(&plugin).unwrap(), b"managed plugin");

    // Even with the same executable and token, the live daemon will refuse
    // another data directory's shutdown nonce.
    let other = root.join("other");
    fs::create_dir(&other).unwrap();
    fs::copy(&receipt, other.join(receipt.file_name().unwrap())).unwrap();
    fs::copy(data.join(TOKEN_FILE), other.join(TOKEN_FILE)).unwrap();
    let refused = uninstall(&recovery_cli, &other, bus.port())
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("cannot authenticate"));
    assert!(child.0.try_wait().unwrap().is_none());
    assert!(installed_cli.is_file());

    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    fs::write(data.join("server.token"), b"fixture-device-pairing").unwrap();
    fs::write(data.join("server.key_id"), b"fixture-paired-key-id").unwrap();
    fs::write(data.join("server.url"), &url).unwrap();

    let payload = json!({
        "hook_event_name": "SessionStart", "cwd": common::path_str(&project),
        "session_id": "uninstall-flush-fixture",
    });
    assert_eq!(
        bus.request("POST", "/v1/hooks/claude-code")
            .body(payload.to_string())
            .send()
            .status,
        200
    );
    // The compatible daemon entry point can also uninstall, even when a
    // distinct process is actively serving from that same executable.
    let output = uninstall(&daemon, &data, bus.port()).output().unwrap();
    #[cfg(windows)]
    let cleanup_stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let result = success(output);
    assert!(result.contains("removal complete"));
    assert!(child.0.wait().unwrap().success());
    assert!(
        [&daemon, &installed_cli, &receipt, &plugin]
            .iter()
            .all(|path| !path.exists())
    );
    assert_eq!(fs::read(&registration).unwrap(), user_registration);
    assert_eq!(fs::read(&command).unwrap(), b"user's later command edit");
    assert_eq!(fs::read(&export).unwrap(), b"exported bundle");
    assert_eq!(fs::read(data.join("vault/vault.key")).unwrap(), vault_key);
    assert_eq!(fs::read(data.join("signing.key")).unwrap(), key);
    assert_eq!(fs::read(data.join("device.secret")).unwrap(), secret);
    assert_eq!(
        fs::read(data.join("server.token")).unwrap(),
        b"fixture-device-pairing"
    );
    assert_eq!(
        fs::read(data.join("server.key_id")).unwrap(),
        b"fixture-paired-key-id"
    );
    assert_eq!(fs::read_to_string(data.join("server.url")).unwrap(), url);
    assert!(data.join("traction.db-wal").exists());
    assert!(stored_event_count(&open_db_read_only(&data)) > count);
    assert_eq!(stored_event_count(&before), count);
    drop(before);

    let repeat = success(
        uninstall(&recovery_cli, &data, bus.port())
            .output()
            .unwrap(),
    );
    assert!(repeat.contains("No packaged Traction installation receipt found"));
    assert_eq!(
        server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(fs::read_to_string(data.join("server.url")).unwrap(), url);

    fs::copy(BIN, &daemon).unwrap();
    let (mut reinstalled, resumed) = start(&daemon, &home, &data);
    assert_eq!(resumed.token(), bus.token());
    assert!(stored_event_count(&open_db_read_only(&data)) > count);
    assert_eq!(fs::read(data.join("signing.key")).unwrap(), key);
    assert!(reinstalled.0.try_wait().unwrap().is_none());
    #[cfg(windows)]
    common::poll_until(
        std::time::Duration::from_secs(10),
        &format!("Windows executable cleanup (stderr: {cleanup_stderr:?})"),
        || {
            let staged = fs::read_dir(&bin).unwrap().flatten().any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".traction-uninstall-")
            });
            (!staged).then_some(())
        },
    );
}

#[test]
fn preview_and_repeat_on_an_empty_profile_create_nothing() {
    let home = tempfile::tempdir().unwrap();
    for flags in [&["uninstall", "--dry-run"][..], &["uninstall"][..]] {
        let result = success(
            cli(Path::new(BIN), home.path())
                .args(flags)
                .output()
                .unwrap(),
        );
        assert!(result.contains("No packaged Traction installation receipt found"));
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
    }
}
