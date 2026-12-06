//! Running a program this test process has just written.
//!
//! On Linux `exec` of a file fails with `ETXTBSY` (`ExecutableFileBusy`)
//! while any process holds it open for writing. Tests run on many threads:
//! when another test thread forks a child while this one is still writing
//! (or copying) the file, the child inherits that descriptor until its own
//! `exec` closes it (`O_CLOEXEC`). The window is short, so the run is retried
//! on that one error only, for a bounded time; every other error, and the
//! program's own result, is returned unchanged.
//!
//! Include it standalone (`#[path = "common/exec.rs"] mod exec;`) from test
//! files that do not use the rest of `common`.
#![allow(dead_code)]

use std::io;
use std::path::Path;
use std::process::{Child, Command, Output};
use std::time::{Duration, Instant};

/// How long a busy executable is retried.
const BUSY_WAIT: Duration = Duration::from_secs(10);

/// [`Command::output`], retried while the program is busy being written.
pub fn output(command: &mut Command) -> io::Result<Output> {
    retry_busy(|| command.output())
}

/// [`Command::spawn`], retried while the program is busy being written.
pub fn spawn(command: &mut Command) -> io::Result<Child> {
    retry_busy(|| command.spawn())
}

/// For a just-written program that another process (an installer, the
/// daemon) will run: runs it once here with `args`, so no forked copy of the
/// write descriptor is left when that process execs it.
pub fn settle(program: &Path, args: &[&str]) {
    output(Command::new(program).args(args))
        .unwrap_or_else(|e| panic!("run {} once: {e}", program.display()));
}

fn retry_busy<T>(mut run: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let deadline = Instant::now() + BUSY_WAIT;
    loop {
        match run() {
            Err(e)
                if e.kind() == io::ErrorKind::ExecutableFileBusy && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            result => return result,
        }
    }
}
