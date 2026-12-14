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

fn receipt_path(data: &Path) -> PathBuf {
    data.join(if cfg!(windows) {
        "install-windows.json"
    } else if cfg!(target_os = "macos") {
        "install-macos.json"
    } else {
        "install-linux.json"
    })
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

    let receipt = receipt_path(&data);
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

fn purge(data: &Path, home: &Path, exports: bool) -> Command {
    let mut command = cli(Path::new(BIN), home);
    command
        .args(["uninstall", "--purge-local", "--data-dir"])
        .arg(data);
    if exports {
        command.arg("--purge-exports");
    }
    command
}

fn confirm(command: &mut Command, answer: &str) -> Output {
    use std::io::Write;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Err(e) = child.stdin.take().unwrap().write_all(answer.as_bytes()) {
        // A redirect refusal can exit before reading the prompt.
        assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe);
    }
    child.wait_with_output().unwrap()
}

#[test]
fn purge_requires_consent_before_stopping_and_waits_for_a_real_flush() {
    #[cfg(unix)]
    let root = tempfile::tempdir_in("/tmp").unwrap();
    #[cfg(windows)]
    let root = tempfile::tempdir().unwrap();
    let root = common::canonical(root.path());
    let home = root.join("home");
    let data = root.join("custom history");
    fs::create_dir(&home).unwrap();
    let daemon = executable(&home, "traction-daemon");
    let installed = executable(&home, "traction");
    for path in [&daemon, &installed] {
        fs::copy(BIN, path).unwrap();
    }
    let (mut process, bus) = start(&daemon, &home, &data);
    let receipt = receipt_path(&data);
    fs::write(
        &receipt,
        json!({
            "schema": 1, "version": env!("CARGO_PKG_VERSION"),
            "entries": [receipt_entry(&installed, "binary"), receipt_entry(&daemon, "binary")],
        })
        .to_string(),
    )
    .unwrap();
    let command = || {
        let mut cmd = purge(&data, &home, false);
        cmd.args(["--port", &bus.port().to_string()]);
        cmd
    };
    let preview = success(command().arg("--dry-run").output().unwrap());
    for text in [
        "SQLite/WAL",
        "Vault",
        "Pairing",
        "Keep exports",
        "signing.key",
        "traction.db-wal",
    ] {
        assert!(preview.contains(text), "{preview}");
    }
    assert!(!command().output().unwrap().status.success());
    assert!(!confirm(&mut command(), "no\n").status.success());
    assert!(
        !cli(Path::new(BIN), &home)
            .args(["uninstall", "--purge-exports", "--data-dir"])
            .arg(&data)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!data.join("release-install.lock").exists());
    assert!(receipt.exists() && installed.exists() && data.join("signing.key").exists());
    assert_eq!(bus.request("GET", "/v1/pause").send().status, 200);

    // A read transaction on Unix holds the WAL past daemon shutdown. The
    // purge has to verify and unlink the sidecars itself in that case.
    #[cfg(unix)]
    let _reader = {
        let db = open_db_read_only(&data);
        db.execute_batch("BEGIN").unwrap();
        stored_event_count(&db);
        db
    };
    let result = success(confirm(&mut command(), "PURGE\n"));
    assert!(result.contains("Local purge complete"));
    assert!(process.0.wait().unwrap().success());
    for path in [
        daemon,
        installed,
        receipt,
        data.join("traction.db"),
        data.join("traction.db-wal"),
        data.join("traction.db-shm"),
        data.join("signing.key"),
    ] {
        assert!(!path.exists(), "{}", path.display());
    }
}

#[test]
fn purge_is_local_and_only_removes_owned_frames_and_opted_in_exports() {
    use common::http_server::{HttpServer, Response};
    use std::time::Duration;
    use traction_daemon::{LoginOptions, export_bundle, login, pin_project};

    for exports in [false, true] {
        let mut daemon = common::TestDaemon::start();
        daemon.shutdown();
        let data = common::canonical(daemon.data_dir());
        let home = daemon.home();
        let server = HttpServer::start(|request, _| match request.path.as_str() {
            "/v1/pairings" => Response::json(
                200,
                &json!({
                    "pair_code": "TEST-PAIR", "poll_secret": "a".repeat(64),
                    "login_url": "https://example.invalid/approve", "expires_in_sec": 30
                }),
            ),
            "/v1/pairings/poll" => Response::json(
                200,
                &json!({
                    "status": "approved", "device_token": "b".repeat(64), "device_id": "paired-device"
                }),
            ),
            _ => Response::json(404, &json!({})),
        });
        login(
            &LoginOptions {
                data_dir: data.clone(),
                server_url: server.url(),
                open_browser: false,
                poll_interval: Duration::from_millis(1),
                timeout: Duration::from_secs(5),
            },
            &mut Vec::new(),
            &|_| unreachable!(),
        )
        .unwrap();
        assert_eq!(server.count(), 2);
        traction_daemon::store_capture_nonce(
            &data,
            &traction_core::CaptureNonce {
                id: "fixture".into(),
                nonce: "c".repeat(64),
                issued_at_ms: 1000,
            },
            1001,
        )
        .unwrap();
        let ids = common::frames::seed_sealed_frames(&data, 2);
        let project = common::chain::ALPHA;
        pin_project(&data, project).unwrap();
        let bundle = data.join("exports/owned.traction-bundle");
        let changed = data.join("exports/edited.traction-bundle");
        for path in [&bundle, &changed] {
            export_bundle(&data, project, path, common::frames::now_ms()).unwrap();
        }
        let saved = fs::read(&bundle).unwrap();
        let project_dir = data.join("exports/Project");
        fs::create_dir(&project_dir).unwrap();
        let neighbors = [
            changed,
            data.join("exports/other.traction-bundle"),
            data.join("vault/1234-00.bin"),
            data.join("vault/notes"),
            data.join("config.toml"),
            data.join("ignored-folders"),
            project_dir.join("Cargo.toml"),
            project_dir.join("traction.db"),
            home.join("personal.traction-bundle"),
            traction_daemon::frame_path(&data, &ids[1]),
        ];
        for path in &neighbors {
            fs::write(path, b"user sentinel").unwrap();
        }
        let owned = [
            "traction.db",
            "signing.key",
            "signing.pub",
            "device.secret",
            "daemon.token",
            "vault/vault.key",
            "visual_proof.json",
            "vault_pins.json",
            "capture_nonce.json",
            "server.token",
            "server.url",
            "server.key_id",
        ];
        for path in owned {
            assert!(data.join(path).exists(), "{path}");
        }
        let command = || purge(&data, &home, exports);
        if exports {
            assert!(!confirm(&mut command(), "PURGE\n").status.success());
            assert!(bundle.exists() && data.join("traction.db").exists());
        }
        let result = success(confirm(
            &mut command(),
            if exports {
                "PURGE INCLUDING EXPORTS\n"
            } else {
                "PURGE\n"
            },
        ));
        assert!(!result.contains(&"b".repeat(64)));
        assert!(!result.contains(&server.url()));
        for path in owned {
            assert!(!data.join(path).exists(), "{path}");
        }
        assert!(!traction_daemon::frame_path(&data, &ids[0]).exists());
        for path in neighbors {
            assert_eq!(
                fs::read(&path).unwrap(),
                b"user sentinel",
                "{}",
                path.display()
            );
        }
        assert_eq!(bundle.exists(), !exports);
        if !exports {
            assert_eq!(fs::read(&bundle).unwrap(), saved);
            // The original CLI and local keys may already be gone.
            success(confirm(
                &mut purge(&data, &home, true),
                "PURGE INCLUDING EXPORTS\n",
            ));
            assert!(!bundle.exists());
        }
        assert_eq!(
            server.count(),
            2,
            "purge must not contact the paired server"
        );
    }
}

#[test]
fn purge_refuses_a_held_lock_and_retries_after_an_interruption() {
    let mut daemon = common::TestDaemon::start();
    let data = common::canonical(daemon.data_dir());
    let command = || purge(&data, &daemon.home(), false);
    let refused = confirm(&mut command(), "PURGE\n");
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("still holds"));
    assert!(data.join("signing.key").is_file());
    daemon.shutdown();
    let home = daemon.home();
    let command = || purge(&data, &home, false);
    // An unrelated DB at the right path cannot be authenticated.
    let db = data.join("traction.db");
    let original = data.join("original");
    fs::rename(&db, &original).unwrap();
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("CREATE TABLE personal(x)")
        .unwrap();
    let refused = confirm(&mut command(), "PURGE\n");
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("purge incomplete"));
    assert!(db.is_file() && data.join("signing.key").is_file());
    fs::remove_file(&db).unwrap();
    fs::rename(&original, &db).unwrap();
    fs::remove_file(data.join(TOKEN_FILE)).unwrap();
    fs::write(data.join("device.secret"), [7u8; 32]).unwrap();
    let output = success(confirm(&mut command(), "PURGE\n"));
    assert!(output.contains("Keep (edited or unverified): device.secret"));
    assert_eq!(fs::read(data.join("device.secret")).unwrap(), [7u8; 32]);
    assert!(!db.exists());
}

#[cfg(unix)]
fn redirect_directory(link: &Path, target: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[cfg(windows)]
fn redirect_directory(link: &Path, target: &Path) {
    assert!(
        Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn purge_never_follows_a_redirected_root_vault_or_export_directory() {
    let mut daemon = common::TestDaemon::start();
    daemon.shutdown();
    let data = common::canonical(daemon.data_dir());
    let home = daemon.home();
    let marker = data.join(".traction-project");
    fs::write(&marker, b"project").unwrap();
    assert!(
        !confirm(&mut purge(&data, &home, false), "PURGE\n")
            .status
            .success()
    );
    fs::remove_file(marker).unwrap();
    let other = home.join("hard-link");
    fs::hard_link(data.join("signing.pub"), &other).unwrap();
    assert!(
        !confirm(&mut purge(&data, &home, false), "PURGE\n")
            .status
            .success()
    );
    assert!(other.exists() && data.join("signing.pub").exists());
    fs::remove_file(other).unwrap();
    let alias = home.join("alias");
    redirect_directory(&alias, &data);
    assert!(
        !confirm(&mut purge(&alias, &home, false), "PURGE\n")
            .status
            .success()
    );
    let project = home.join("Project");
    fs::create_dir(&project).unwrap();
    for name in [
        "vault.key",
        "123-00.bin",
        "sentinel.traction-bundle",
        "Cargo.toml",
    ] {
        fs::write(project.join(name), b"project").unwrap();
    }
    for name in ["exports", "vault"] {
        let link = data.join(name);
        redirect_directory(&link, &project);
        assert!(
            !confirm(&mut purge(&data, &home, true), "PURGE INCLUDING EXPORTS\n")
                .status
                .success()
        );
        #[cfg(unix)]
        fs::remove_file(link).unwrap();
        #[cfg(windows)]
        fs::remove_dir(link).unwrap();
    }
    #[cfg(unix)]
    {
        let key = data.join("signing.key");
        fs::remove_file(&key).unwrap();
        std::os::unix::fs::symlink(project.join("vault.key"), &key).unwrap();
        assert!(
            !confirm(&mut purge(&data, &home, false), "PURGE\n")
                .status
                .success()
        );
        assert!(key.is_symlink());
    }
    assert!(data.join("traction.db").is_file());
    for entry in fs::read_dir(project).unwrap() {
        assert_eq!(fs::read(entry.unwrap().path()).unwrap(), b"project");
    }
}

#[test]
fn purge_rechecks_files_after_the_confirmation_prompt() {
    let mut daemon = common::TestDaemon::start();
    daemon.shutdown();
    let data = common::canonical(daemon.data_dir());
    let result = during_confirmation(&mut purge(&data, &daemon.home(), false), || {
        fs::write(data.join("device.secret"), [8u8; 32]).unwrap();
    });
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("changed"));
    assert_eq!(fs::read(data.join("device.secret")).unwrap(), [8u8; 32]);
    assert!(data.join("traction.db").exists());
    assert!(data.join("signing.key").exists());
}

#[test]
fn partial_purge_preserves_the_installed_command_and_can_finish_on_retry() {
    let mut daemon = common::TestDaemon::start();
    daemon.shutdown();
    let data = common::canonical(daemon.data_dir());
    let home = daemon.home();
    let installed = executable(&home, "traction");
    fs::copy(BIN, &installed).unwrap();
    let receipt = receipt_path(&data);
    fs::write(
        &receipt,
        json!({
            "schema": 1, "version": env!("CARGO_PKG_VERSION"),
            "entries": [receipt_entry(&installed, "binary")],
        })
        .to_string(),
    )
    .unwrap();

    common::frames::seed_sealed_frames(&data, 1);
    let bundle = data.join("exports/partial.traction-bundle");
    traction_daemon::export_bundle(
        &data,
        common::chain::ALPHA,
        &bundle,
        common::frames::now_ms(),
    )
    .unwrap();
    #[cfg(unix)]
    let protected = bundle.parent().unwrap();
    #[cfg(windows)]
    let protected = bundle.as_path();
    let original = fs::metadata(protected).unwrap().permissions();
    let mut permissions = original.clone();
    permissions.set_readonly(true);
    fs::set_permissions(protected, permissions).unwrap();
    let run = || confirm(&mut purge(&data, &home, true), "PURGE INCLUDING EXPORTS\n");
    let first = run();
    fs::set_permissions(protected, original).unwrap();
    assert!(!first.status.success());
    let error = String::from_utf8_lossy(&first.stderr);
    assert!(
        error.contains("purge incomplete") && error.contains("retry"),
        "{error}"
    );
    assert!(installed.is_file() && receipt.is_file() && bundle.is_file());
    assert!(!data.join("traction.db").exists());
    let result = success(run());
    assert!(result.contains("removal complete"));
    assert!(!installed.exists() && !receipt.exists() && !bundle.exists());
}

fn during_confirmation(command: &mut Command, change: impl FnOnce()) -> Output {
    use std::io::{BufRead, BufReader, Write};
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let output = BufReader::new(child.stdout.as_mut().unwrap());
    assert!(
        output
            .lines()
            .any(|line| line.unwrap().contains("Type PURGE"))
    );
    change();
    child.stdin.take().unwrap().write_all(b"PURGE\n").unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn purge_refuses_an_upgrade_interrupted_during_confirmation_without_a_receipt() {
    let mut daemon = common::TestDaemon::start();
    daemon.shutdown();
    let data = common::canonical(daemon.data_dir());
    let journal = data.join("release-upgrade");
    assert!(!receipt_path(&data).exists());
    let result = during_confirmation(&mut purge(&data, &daemon.home(), false), || {
        fs::create_dir(&journal).unwrap();
        fs::write(journal.join("sentinel"), b"recovery").unwrap();
    });
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("pending upgrade"));
    assert_eq!(fs::read(journal.join("sentinel")).unwrap(), b"recovery");
    assert!(data.join("traction.db").is_file() && data.join("signing.key").is_file());
}

#[test]
fn purge_keeps_an_unrelated_real_sqlite_index_beside_an_owned_checkpoint() {
    let mut daemon = common::TestDaemon::start();
    daemon.shutdown();
    let data = common::canonical(daemon.data_dir());
    let home = daemon.home();
    let db = rusqlite::Connection::open(home.join("personal.db")).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL; CREATE TABLE personal(x); INSERT INTO personal VALUES (1);",
    )
    .unwrap();
    let unrelated = fs::read(home.join("personal.db-shm")).unwrap();
    assert!(!unrelated.is_empty());
    assert!(!data.join("traction.db-wal").exists());
    let index = data.join("traction.db-shm");
    fs::write(&index, &unrelated).unwrap();
    let result = success(confirm(&mut purge(&data, &home, false), "PURGE\n"));
    assert!(result.contains("unverified") && result.contains("traction.db-shm"));
    assert_eq!(fs::read(index).unwrap(), unrelated);
    assert!(!data.join("traction.db").exists());
}

#[test]
fn purge_refuses_a_matching_wal_and_index_from_another_database() {
    let mut daemon = common::TestDaemon::start();
    daemon.shutdown();
    let data = common::canonical(daemon.data_dir());
    let home = daemon.home();
    let personal = rusqlite::Connection::open(home.join("personal.db")).unwrap();
    personal
        .execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE personal(x); INSERT INTO personal VALUES (1);",
        )
        .unwrap();
    for suffix in ["-wal", "-shm"] {
        fs::copy(
            home.join(format!("personal.db{suffix}")),
            data.join(format!("traction.db{suffix}")),
        )
        .unwrap();
    }
    let result = confirm(&mut purge(&data, &home, false), "PURGE\n");
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("unverified SQLite sidecars"));
    for suffix in ["-wal", "-shm"] {
        assert_eq!(
            fs::read(data.join(format!("traction.db{suffix}"))).unwrap(),
            fs::read(home.join(format!("personal.db{suffix}"))).unwrap()
        );
    }
    assert!(data.join("traction.db").exists() && data.join("signing.key").exists());
}

#[test]
fn purge_keeps_the_vault_recoverable_when_the_database_is_missing() {
    let mut daemon = common::TestDaemon::start();
    daemon.shutdown();
    let data = common::canonical(daemon.data_dir());
    let id = common::frames::seed_sealed_frames(&data, 1).remove(0);
    let frame = traction_daemon::frame_path(&data, &id);
    let saved = fs::read(&frame).unwrap();
    let original = data.join("original");
    let db = data.join("traction.db");
    fs::rename(&db, &original).unwrap();
    let result = confirm(&mut purge(&data, &daemon.home(), false), "PURGE\n");
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stdout).contains(&id));
    assert!(String::from_utf8_lossy(&result.stderr).contains("Kept the Vault key"));
    assert_eq!(fs::read(&frame).unwrap(), saved);
    fs::rename(original, db).unwrap();
    assert!(!common::frames::pixels(&data, &id).0.is_empty());
    success(confirm(&mut purge(&data, &daemon.home(), false), "PURGE\n"));
    assert!(!frame.exists() && !data.join("vault/vault.key").exists());
}

#[test]
fn purge_checks_project_markers_at_and_above_home_for_a_custom_root() {
    let mut daemon = common::TestDaemon::start();
    daemon.shutdown();
    let outer = daemon.home();
    let home = outer.join("home");
    let data = home.join("custom");
    fs::create_dir(&home).unwrap();
    fs::rename(common::canonical(daemon.data_dir()), &data).unwrap();
    let sentinel = data.join("traction.db");
    let saved = fs::read(&sentinel).unwrap();
    for marker in [home.join(".traction-project"), outer.join("Cargo.toml")] {
        fs::write(&marker, b"Project").unwrap();
        let result = confirm(&mut purge(&data, &home, false), "PURGE\n");
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("Project folder"));
        assert_eq!(fs::read(&sentinel).unwrap(), saved);
        assert!(data.join("signing.key").is_file());
        fs::remove_file(marker).unwrap();
    }
    success(
        purge(&data, &home, false)
            .arg("--dry-run")
            .output()
            .unwrap(),
    );
}

#[test]
fn purge_can_retry_binary_removal_after_local_erasure() {
    let mut daemon = common::TestDaemon::start();
    daemon.shutdown();
    let data = common::canonical(daemon.data_dir());
    let home = daemon.home();
    let bin = home.join("bin");
    fs::create_dir(&bin).unwrap();
    let installed = executable(&bin, "traction");
    fs::copy(BIN, &installed).unwrap();
    let receipt = receipt_path(&data);
    fs::write(
        &receipt,
        json!({
            "schema": 1, "version": env!("CARGO_PKG_VERSION"),
            "entries": [receipt_entry(&installed, "binary")],
        })
        .to_string(),
    )
    .unwrap();

    #[cfg(unix)]
    let protected = &bin;
    #[cfg(windows)]
    let protected = &installed;
    let original = fs::metadata(protected).unwrap().permissions();
    let mut permissions = original.clone();
    permissions.set_readonly(true);
    fs::set_permissions(protected, permissions).unwrap();
    let first = confirm(&mut purge(&data, &home, false), "PURGE\n");
    fs::set_permissions(protected, original).unwrap();
    assert!(!first.status.success());
    assert!(String::from_utf8_lossy(&first.stderr).contains("Retry"));
    assert!(!String::from_utf8_lossy(&first.stdout).contains("purge complete"));
    assert!(!data.join("traction.db").exists() && !data.join("signing.key").exists());
    let record = data.join("local-ownership.json");
    assert!(record.is_file() && receipt.is_file() && installed.is_file());
    success(
        purge(&data, &home, false)
            .arg("--dry-run")
            .output()
            .unwrap(),
    );
    let result = success(confirm(&mut purge(&data, &home, false), "PURGE\n"));
    assert!(result.contains("removal complete"));
    assert!(!record.exists() && !receipt.exists() && !installed.exists());
}
