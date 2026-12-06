//! Seam 2: `traction-daemon pause|resume|pause-status` (the real binary)
//! against a real daemon: round trip, a CLI pause making a hand edit go
//! unrecorded, and an unreachable daemon.

mod common;

use std::fs;
use std::process::{Command, Output};
use std::thread::sleep;
use std::time::{Duration, Instant};

use common::{TestDaemon, fast_watcher, fixtures, path_str};

const BIN: &str = env!("CARGO_BIN_EXE_traction-daemon");

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Runs the CLI against `daemon`, over loopback HTTP or (Unix) its socket.
fn cli(daemon: &TestDaemon, args: &[&str], over_socket: bool) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .arg("--data-dir")
        .arg(daemon.data_dir())
        .arg("--port")
        .arg(daemon.addr().port().to_string());
    #[cfg(unix)]
    {
        // Over HTTP the socket path points nowhere, so only HTTP can answer.
        let socket = if over_socket {
            daemon.socket_path()
        } else {
            daemon.data_dir().join("no-such.sock")
        };
        command.arg("--socket-path").arg(socket);
    }
    #[cfg(not(unix))]
    let _ = over_socket;
    command.output().expect("run traction-daemon")
}

fn one_line(output: &Output) -> String {
    let text = stdout(output);
    assert_eq!(text.lines().count(), 1, "one line expected: {text:?}");
    text.trim_end().to_owned()
}

fn transports() -> Vec<bool> {
    if cfg!(unix) {
        vec![true, false]
    } else {
        vec![false]
    }
}

#[test]
fn pause_status_resume_round_trip_on_every_transport() {
    let daemon = TestDaemon::start();
    for over_socket in transports() {
        let at = if over_socket { "socket" } else { "http" };
        let idle = cli(&daemon, &["pause-status"], over_socket);
        assert_eq!(idle.status.code(), Some(0), "{at}: {}", stderr(&idle));
        assert!(one_line(&idle).starts_with("Tracking"), "{at}");

        let paused = cli(&daemon, &["pause", "30m"], over_socket);
        assert_eq!(paused.status.code(), Some(0), "{at}: {}", stderr(&paused));
        let line = one_line(&paused);
        assert!(line.starts_with("Paused until 20"), "{at}: {line}");
        assert!(daemon.device_status().paused, "{at}");

        let seen = cli(&daemon, &["pause-status"], over_socket);
        assert_eq!(seen.status.code(), Some(0), "{at}");
        assert_eq!(one_line(&seen), line, "{at}: status says what pause said");

        let resumed = cli(&daemon, &["resume"], over_socket);
        assert_eq!(resumed.status.code(), Some(0), "{at}: {}", stderr(&resumed));
        assert!(one_line(&resumed).starts_with("Tracking"), "{at}");
        assert!(!daemon.device_status().paused, "{at}");

        // 2h and no duration (until Resume).
        let two = cli(&daemon, &["pause", "2h"], over_socket);
        assert!(one_line(&two).starts_with("Paused until 20"), "{at}");
        let open = cli(&daemon, &["pause"], over_socket);
        assert_eq!(one_line(&open), "Paused until Resume", "{at}");
        assert_eq!(
            one_line(&cli(&daemon, &["pause-status"], over_socket)),
            "Paused until Resume"
        );
        cli(&daemon, &["resume"], over_socket);
        // Resume when tracking is a success, too.
        let again = cli(&daemon, &["resume"], over_socket);
        assert_eq!(again.status.code(), Some(0), "{at}");
    }
}

#[test]
fn a_bad_duration_or_flag_exits_1_with_a_usage_line_and_pauses_nothing() {
    let daemon = TestDaemon::start();
    for args in [
        vec!["pause", "1h"],
        vec!["pause", "30m", "2h"],
        vec!["pause", "--bogus"],
        vec!["resume", "30m"],
        vec!["pause-status", "now"],
    ] {
        let output = cli(&daemon, &args, true);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(stdout(&output).is_empty(), "{args:?}");
        assert!(
            stderr(&output).contains("usage"),
            "{args:?}: {}",
            stderr(&output)
        );
    }
    assert!(!daemon.device_status().paused);
}

#[test]
fn a_cli_pause_makes_a_hand_edit_go_unrecorded_and_resume_records_it() {
    let daemon = TestDaemon::start_with(fast_watcher);
    let root = fixtures::folder(&daemon.home().join("game"), &[]);
    let registered = daemon.caller().register_project(&root);
    assert_eq!(registered.status, 200, "{}", registered.body);
    sleep(Duration::from_millis(500));

    let paused = cli(&daemon, &["pause", "2h"], true);
    assert_eq!(paused.status.code(), Some(0), "{}", stderr(&paused));
    sleep(Duration::from_millis(15));
    fs::write(root.join("paused.txt"), "written while paused").unwrap();
    sleep(Duration::from_millis(2_500));
    let stored = common::stored_mutations(&daemon.live_db());
    assert_eq!(stored.len(), 0, "a paused edit was stored: {stored:?}");

    let resumed = cli(&daemon, &["resume"], true);
    assert_eq!(resumed.status.code(), Some(0), "{}", stderr(&resumed));
    sleep(Duration::from_millis(300));
    fs::write(root.join("after.txt"), "written after resume").unwrap();
    let rows = daemon.wait_for_mutations(1);
    assert_eq!(rows[0].network_class, "manual", "{rows:?}");
    sleep(Duration::from_millis(1_500));
    assert_eq!(
        daemon.wait_for_mutations(1).len(),
        1,
        "the paused edit turned up late"
    );
}

#[test]
fn an_unreachable_daemon_exits_3_with_a_clear_message_within_the_timeout() {
    let dir = tempfile::tempdir().unwrap();
    // A token exists (so the failure is the connection), but nothing listens.
    fs::write(dir.path().join("daemon.token"), "a".repeat(64)).unwrap();
    // A port that was just free.
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    for args in [vec!["pause", "30m"], vec!["resume"], vec!["pause-status"]] {
        let started = Instant::now();
        let output = Command::new(BIN)
            .args(&args)
            .arg("--data-dir")
            .arg(dir.path())
            .arg("--port")
            .arg(port.to_string())
            .args(if cfg!(unix) {
                vec![
                    "--socket-path".to_owned(),
                    path_str(&dir.path().join("none.sock")).to_owned(),
                ]
            } else {
                vec![]
            })
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(3),
            "{args:?}: {}",
            stderr(&output)
        );
        assert!(started.elapsed() < Duration::from_secs(8), "{args:?} hung");
        assert!(stdout(&output).is_empty());
        let message = stderr(&output);
        assert!(
            message.contains("not running") || message.contains("not answering"),
            "{message}"
        );
        assert_eq!(message.lines().count(), 1, "{message}");
    }
}

#[test]
fn a_missing_or_wrong_token_is_a_clear_exit_1_not_an_unreachable_exit() {
    let daemon = TestDaemon::start();
    let other = tempfile::tempdir().unwrap();
    // No token file at all.
    let mut missing = Command::new(BIN);
    missing
        .args(["pause-status", "--data-dir"])
        .arg(other.path())
        .arg("--port")
        .arg(daemon.addr().port().to_string());
    // Never a real user daemon's socket.
    #[cfg(unix)]
    missing
        .arg("--socket-path")
        .arg(other.path().join("no.sock"));
    let missing = missing.output().unwrap();
    assert_eq!(missing.status.code(), Some(1), "{}", stderr(&missing));
    assert!(stderr(&missing).contains("token"), "{}", stderr(&missing));
    // A token the daemon does not know.
    fs::write(other.path().join("daemon.token"), "b".repeat(64)).unwrap();
    let mut wrong = Command::new(BIN);
    wrong
        .args(["pause-status", "--data-dir"])
        .arg(other.path())
        .arg("--port")
        .arg(daemon.addr().port().to_string());
    #[cfg(unix)]
    wrong.arg("--socket-path").arg(other.path().join("no.sock"));
    let wrong = wrong.output().unwrap();
    assert_eq!(wrong.status.code(), Some(1), "{}", stderr(&wrong));
    assert!(stderr(&wrong).contains("token"), "{}", stderr(&wrong));
}
