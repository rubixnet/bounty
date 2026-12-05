//! A second `traction-tray` for the same data folder exits 0 with one line;
//! the first (here: this test holding the OS lock) is untouched.

use std::process::Command;

use traction_tray::lock::TrayLock;

#[test]
fn a_second_helper_exits_zero_with_one_line() {
    let dir = tempfile::tempdir().unwrap();
    let held = TrayLock::acquire(dir.path()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_traction-tray"))
        .arg("--data-dir")
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    // The Windows build is a GUI-subsystem program; its stdout may be closed.
    if cfg!(not(windows)) {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(stdout.lines().count(), 1, "{stdout:?}");
        assert!(stdout.contains("already running"), "{stdout:?}");
    }
    drop(held);
}

#[test]
fn bad_arguments_exit_two_without_a_lock_or_a_window() {
    let output = Command::new(env!("CARGO_BIN_EXE_traction-tray"))
        .arg("--bogus")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}
