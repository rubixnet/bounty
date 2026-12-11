//! Seam: Commit Observations through a real daemon watching real Git repos
//! (real `git`, real worktrees). A commit is recorded only for a new local
//! commit; checkout, switch, a fast-forward pull, a reset and an amend are
//! not commits. The commit message is never read.

mod common;

use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::time::Duration;

use common::fixtures::{self, git, git_output};
use common::{TestDaemon, poll_until, routed_event};
use rusqlite::Connection;
use traction_daemon::DaemonConfig;

const CANARY: &str = "CANARY-commit-message-7f3a91c2";

fn watching_daemon() -> TestDaemon {
    watching_daemon_with(|_| {})
}

fn watching_daemon_with(adjust: impl FnOnce(&mut DaemonConfig)) -> TestDaemon {
    TestDaemon::start_with(|config| {
        config.presence.enabled = false;
        config.commits.poll = Duration::from_millis(25);
        config.writer.commit_interval = Duration::from_millis(25);
        adjust(config);
    })
}

fn observed(db: &Connection) -> Vec<(String, String)> {
    let mut stmt = db
        .prepare("SELECT project_id, commit_oid FROM commit_observation ORDER BY observed_ms")
        .expect("prepare");
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query")
        .map(|row| row.expect("row"))
        .collect()
}

fn register(daemon: &TestDaemon, repo: &Path) -> String {
    let response = daemon.caller().register_project(repo);
    assert_eq!(response.status, 200, "{response:?}");
    daemon.await_commit_baselines(1);
    fixtures::git_id(repo, None)
}

fn commit(repo: &Path, message: &str) -> String {
    git(repo, &["commit", "-q", "--allow-empty", "-m", message]);
    git_output(repo, &["rev-parse", "HEAD"])
}

#[test]
fn a_git_commit_is_one_observation_and_the_message_never_reaches_sqlite() {
    let mut daemon = watching_daemon();
    let repo = fixtures::repo(&daemon.home().join("code").join("alpha"), None);
    let project = register(&daemon, &repo);

    let oid = commit(&repo, CANARY);
    let db = daemon.live_db();
    let rows = poll_until(Duration::from_secs(10), "the commit observation", || {
        let rows = observed(&db);
        (!rows.is_empty()).then_some(rows)
    });
    assert_eq!(rows, [(project, oid)]);
    let dir = daemon.data_dir().to_owned();
    let scan = |name: &str, allow_absent: bool| match std::fs::read(dir.join(name)) {
        Ok(bytes) => {
            assert!(!bytes.is_empty());
            assert!(
                !bytes.windows(CANARY.len()).any(|w| w == CANARY.as_bytes()),
                "commit message reached {name}"
            );
        }
        Err(e) if allow_absent && e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => panic!("reading {name}: {e}"),
    };
    scan("traction.db", false);
    scan("traction.db-wal", false);
    drop(db);
    daemon.shutdown();
    scan("traction.db", false);
    scan("traction.db-wal", true);
}

#[test]
fn device_pause_discards_git_activity_and_resumes_with_a_new_baseline() {
    let daemon = watching_daemon();
    let repo = fixtures::repo(&daemon.home().join("code").join("alpha"), None);
    let project = register(&daemon, &repo);

    daemon.pause_device(None);
    commit(&repo, "paused work");
    std::thread::sleep(Duration::from_millis(150));
    let db = daemon.live_db();
    assert!(observed(&db).is_empty());
    daemon.resume_device();
    daemon.await_commit_baselines(1);

    let after_resume = commit(&repo, "active work");
    let rows = poll_until(Duration::from_secs(10), "the active commit", || {
        let rows = observed(&db);
        (!rows.is_empty()).then_some(rows)
    });
    assert_eq!(rows, [(project, after_resume)]);
}

#[test]
fn branch_switches_pulls_resets_and_amends_are_not_commits() {
    let mut daemon = watching_daemon();
    let home = daemon.home();
    let code = home.join("code");

    // A remote, the watched clone, and a second clone that will push.
    let remote = code.join("remote.git");
    std::fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    let seed = fixtures::repo(&code.join("seed"), None);
    git(&seed, &["branch", "-M", "main"]);
    git(
        &seed,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&seed, &["push", "-q", "origin", "main"]);
    let watched = code.join("watched");
    git(&code, &["clone", "-q", remote.to_str().unwrap(), "watched"]);
    let other = code.join("other");
    git(&code, &["clone", "-q", remote.to_str().unwrap(), "other"]);

    // A side branch with one extra commit, made before watching starts.
    git(&watched, &["checkout", "-q", "-b", "side"]);
    commit(&watched, "side work");
    git(&watched, &["checkout", "-q", "main"]);
    // The second clone pushes a new commit the watched clone will pull.
    commit(&other, "pushed from the other clone");
    git(&other, &["push", "-q", "origin", "main"]);

    let head_updates = daemon.commit_head_updates();
    register(&daemon, &watched);

    let step = |args: &[&str]| {
        git(&watched, args);
        let expected = git_output(&watched, &["rev-parse", "HEAD"]);
        let processed = head_updates
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|error| panic!("waiting for HEAD {expected} after {args:?}: {error}"));
        assert_eq!(processed, expected, "HEAD after {args:?}");
    };
    step(&["checkout", "-q", "side"]);
    step(&["switch", "-q", "main"]);
    step(&["pull", "-q", "--ff-only"]);
    step(&["checkout", "-q", "side"]);
    step(&["reset", "-q", "--hard", "HEAD~1"]);
    step(&["switch", "-q", "main"]);
    step(&["commit", "-q", "--amend", "--allow-empty", "-m", "amended"]);

    // The observer is alive and counting: one real commit is exactly one row.
    let oid = commit(&watched, "a real new commit");
    let db = daemon.live_db();
    let rows = poll_until(Duration::from_secs(10), "the real commit", || {
        let rows = observed(&db);
        rows.iter().any(|(_, seen)| *seen == oid).then_some(rows)
    });
    // The real commit comes after every operation above and the observer
    // handles them in order, so anything wrongly counted is already stored.
    assert_eq!(rows.len(), 1, "only the real commit counts: {rows:?}");
    assert_eq!(rows[0].1, oid);
    drop(db);
    daemon.shutdown();
}

#[test]
fn a_commit_in_a_linked_worktree_is_observed_for_that_worktree_only() {
    linked_worktree_scenario(watching_daemon());
}

/// Guards the Windows failure on every Unix: where starting `git` is slow,
/// discovering a worktree outlasts any fixed sleep.
#[cfg(unix)]
#[test]
fn a_linked_worktree_commit_is_observed_when_git_is_slow() {
    let bin = tempfile::tempdir().expect("temp bin folder");
    let slow_git = slow_git(bin.path());
    linked_worktree_scenario(watching_daemon_with(|config| {
        config.git_program = slow_git;
    }));
}

/// A `git` that waits before running the real one.
#[cfg(unix)]
fn slow_git(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("git");
    std::fs::write(&path, "#!/bin/sh\nsleep 0.08\nexec git \"$@\"\n").expect("write script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    // Another test thread's fork can briefly hold the script open for
    // writing (ETXTBSY); once it has run, that can no longer happen.
    common::exec::settle(&path, &["--version"]);
    path
}

fn linked_worktree_scenario(mut daemon: TestDaemon) {
    let code = daemon.home().join("code");
    let main = fixtures::repo(&code.join("alpha"), None);
    let linked = fixtures::worktree(&main, &code.join("alpha-feature"), "feature");
    let project = register(&daemon, &main);

    // An event from inside the linked worktree makes the Router resolve it,
    // which is how the observer learns that worktree.
    let sub = linked.join("ephemeral");
    std::fs::create_dir(&sub).unwrap();
    let response = daemon
        .caller()
        .post_event(&routed_event(1, "TOOL_POST", "s1", Some(&sub)));
    assert_eq!(response.status, 202, "{response:?}");
    // `202` only means queued: wait for the second worktree's baseline.
    daemon.await_commit_baselines(2);
    std::fs::remove_dir(sub).unwrap();

    let linked_oid = commit(&linked, "in the linked worktree");
    let db = daemon.live_db();
    poll_until(Duration::from_secs(10), "the linked commit", || {
        (!observed(&db).is_empty()).then_some(())
    });

    // Later known commits in the main worktree: once they are observed, a
    // double count of the linked commit would already be stored too.
    let first_main = commit(&main, "in the main worktree");
    let second_main = commit(&main, "and again");
    let rows = poll_until(Duration::from_secs(10), "the main commits", || {
        let rows = observed(&db);
        (rows.len() >= 3).then_some(rows)
    });
    // Two commits can have the same real observation timestamp.
    let mut rows = rows;
    rows.sort();
    let mut expected = [
        (project.clone(), linked_oid),
        (project.clone(), first_main),
        (project, second_main),
    ];
    expected.sort();
    assert_eq!(
        rows, expected,
        "each commit is counted once in its own worktree"
    );
    drop(db);
    daemon.shutdown();
}
