//! The bus client against a REAL `traction-daemon` (binary named by
//! `TRACTION_DAEMON_BIN`). Unset: an explicit reason-coded skip, unless
//! `TRACTION_REQUIRE_DAEMON_BIN=1` (the `budget` CI job), which fails.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use traction_tray::client::{Client, Offline, PauseFor};
use traction_tray::menu::Status;
use traction_tray::settings::Settings;
use traction_tray::worker::{self, Command as Cmd};

struct Daemon {
    child: Child,
    dir: tempfile::TempDir,
    port: u16,
}

impl Daemon {
    fn spawn(bin: &Path) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let data = dir.path().join("data");
        let mut command = Command::new(bin);
        command
            .arg("--data-dir")
            .arg(&data)
            .args(["--port", "0"])
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        command.arg("--socket-path").arg(data.join("d.sock"));
        let mut child = command.spawn().expect("spawn the daemon");
        let stderr = child.stderr.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut tx = Some(tx);
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Some(addr) = line.split("listening on ").nth(1)
                    && let Some(tx) = tx.take()
                {
                    let _ = tx.send(addr.trim().to_owned());
                }
            }
        });
        let addr = rx
            .recv_timeout(Duration::from_secs(30))
            .expect("the daemon reports its address");
        let port = addr.rsplit(':').next().unwrap().parse().unwrap();
        Self { child, dir, port }
    }

    fn settings(&self) -> Settings {
        Settings {
            data_dir: self.dir.path().join("data"),
            port: self.port,
            #[cfg(unix)]
            socket_path: self.dir.path().join("data").join("d.sock"),
        }
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The daemon binary, or `None` after printing the reason-coded skip.
fn daemon_bin() -> Option<PathBuf> {
    match std::env::var_os("TRACTION_DAEMON_BIN") {
        Some(path) => Some(PathBuf::from(path)),
        None if std::env::var_os("TRACTION_REQUIRE_DAEMON_BIN").is_some_and(|v| v == "1") => {
            panic!("TRACTION_REQUIRE_DAEMON_BIN=1 but TRACTION_DAEMON_BIN is unset")
        }
        None => {
            println!("SKIPPED (traction-tray daemon client): reason=no_daemon_bin");
            None
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

#[test]
fn pause_status_resume_round_trip() {
    let Some(bin) = daemon_bin() else { return };
    let daemon = Daemon::spawn(&bin);
    let client = Client::new(daemon.settings());

    assert_eq!(client.status(), Ok(Status::Tracking));

    let Ok(Status::Paused {
        until_ms: Some(until),
    }) = client.pause(PauseFor::Minutes30)
    else {
        panic!("a 30m pause names its end");
    };
    let thirty = 30 * 60 * 1000;
    assert!((now_ms() + thirty - 60_000..=now_ms() + thirty + 60_000).contains(&until));
    assert_eq!(
        client.status(),
        Ok(Status::Paused {
            until_ms: Some(until)
        })
    );

    assert_eq!(
        client.pause(PauseFor::UntilResume),
        Ok(Status::Paused { until_ms: None })
    );
    let Ok(Status::Paused {
        until_ms: Some(two_h),
    }) = client.pause(PauseFor::Hours2)
    else {
        panic!("2h names its end");
    };
    assert!(two_h > until);

    assert_eq!(client.resume(), Ok(Status::Tracking));
    assert_eq!(client.status(), Ok(Status::Tracking));
    assert_eq!(client.resume(), Ok(Status::Tracking), "idempotent");
}

#[cfg(unix)]
#[test]
fn loopback_http_works_when_there_is_no_socket() {
    let Some(bin) = daemon_bin() else { return };
    let daemon = Daemon::spawn(&bin);
    let mut settings = daemon.settings();
    settings.socket_path = daemon.dir.path().join("no-such.sock");
    let client = Client::new(settings);
    assert_eq!(client.status(), Ok(Status::Tracking));
    assert!(matches!(
        client.pause(PauseFor::Minutes30),
        Ok(Status::Paused { .. })
    ));
}

#[test]
fn a_wrong_token_is_offline_not_a_panic() {
    let Some(bin) = daemon_bin() else { return };
    let daemon = Daemon::spawn(&bin);
    std::fs::write(daemon.settings().data_dir.join("daemon.token"), "wrong\n").unwrap();
    assert_eq!(
        Client::new(daemon.settings()).status(),
        Err(Offline("rejected_401"))
    );
    std::fs::remove_file(daemon.settings().data_dir.join("daemon.token")).unwrap();
    assert_eq!(
        Client::new(daemon.settings()).status(),
        Err(Offline("token_unreadable"))
    );
}

#[test]
fn pause_and_resume_replies_update_the_state_without_a_poll() {
    let Some(bin) = daemon_bin() else { return };
    let daemon = Daemon::spawn(&bin);
    let client = Arc::new(Client::new(daemon.settings()));
    let (tx, rx) = mpsc::channel();
    let commands = worker::spawn(Arc::clone(&client), move |status| {
        let _ = tx.send(status);
    })
    .expect("start the worker");
    let next = || rx.recv_timeout(Duration::from_secs(10)).expect("an answer");

    commands.send(Cmd::Refresh).unwrap();
    assert_eq!(next(), Ok(Status::Tracking));
    assert_eq!(client.attempts(), 1);

    commands.send(Cmd::Pause(PauseFor::Hours2)).unwrap();
    assert!(matches!(next(), Ok(Status::Paused { until_ms: Some(_) })));
    commands.send(Cmd::Resume).unwrap();
    assert_eq!(next(), Ok(Status::Tracking));
    // One request per command: the replies themselves carried the state.
    assert_eq!(client.attempts(), 3);
}

#[test]
fn a_stopped_daemon_is_offline_quickly_and_is_not_retried() {
    let Some(bin) = daemon_bin() else { return };
    let mut daemon = Daemon::spawn(&bin);
    let client = Arc::new(Client::new(daemon.settings()));
    let (tx, rx) = mpsc::channel();
    let commands = worker::spawn(Arc::clone(&client), move |status| {
        let _ = tx.send(status);
    })
    .expect("start the worker");
    commands.send(Cmd::Refresh).unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(10)).unwrap(),
        Ok(Status::Tracking)
    );

    daemon.stop();
    let before = client.attempts();
    let started = Instant::now();
    commands.send(Cmd::Refresh).unwrap();
    let answer = rx
        .recv_timeout(traction_tray::client::IO_TIMEOUT + Duration::from_secs(2))
        .expect("Offline within the client timeout");
    assert!(matches!(answer, Err(Offline(_))), "{answer:?}");
    assert!(started.elapsed() < traction_tray::client::IO_TIMEOUT + Duration::from_secs(2));

    // No retry storm: with no further command or tick, nothing more is sent.
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(client.attempts(), before + 1);
    assert!(rx.try_recv().is_err(), "no unsolicited answer");

    // A direct call also answers Offline at once (connection refused).
    let started = Instant::now();
    assert!(client.status().is_err());
    assert!(started.elapsed() < traction_tray::client::IO_TIMEOUT);
}
