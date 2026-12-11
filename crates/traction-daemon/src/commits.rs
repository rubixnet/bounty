//! Commit Observations: noticing a new local commit without ever reading a
//! commit message.
//!
//! A change to the per-worktree HEAD reflog wakes the observer. Git filters
//! local commit actions and returns OIDs only. Each new commit must extend
//! its predecessor and have a fresh committer time, both read by immutable
//! OID. A stable reflog stamp brackets the batch; a race or failed query
//! leaves the old baseline for retry.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use traction_core::{CommitObservation, Ruleset};

use crate::clock::{now_ms, now_ms_i64};
use crate::device_pause::DevicePauseHandle;
use crate::git::Git;
use crate::storage::WriteOp;
use crate::writer::WriterSender;

/// Commit observer tuning. Production uses the defaults; tests shorten the
/// poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct CommitSettings {
    pub enabled: bool,
    /// How often each tracked worktree's `logs/HEAD` is `stat`ed.
    pub poll: Duration,
}

impl Default for CommitSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            poll: Duration::from_secs(2),
        }
    }
}

enum Msg {
    Watch { project_id: String, folder: PathBuf },
    ObserveHeads(Sender<String>),
    Stop,
}

/// Tells the observer about a folder in a Git Project (cheap, cloneable).
#[derive(Clone)]
pub struct CommitWatch(Sender<Msg>);

impl CommitWatch {
    /// A folder (any folder inside a worktree) of Git Project `project_id`.
    pub fn watch(&self, project_id: &str, folder: &Path) {
        let _ = self.0.send(Msg::Watch {
            project_id: project_id.to_owned(),
            folder: folder.to_owned(),
        });
    }
}

pub struct CommitObserver {
    tx: Sender<Msg>,
    handle: JoinHandle<()>,
    baselined: Arc<AtomicUsize>,
}

impl CommitObserver {
    /// How many worktrees have a baseline. A worktree's commits can be
    /// observed only once it is counted here: discovery is asynchronous and
    /// takes several Git calls.
    pub fn baselined_worktrees(&self) -> usize {
        self.baselined.load(Ordering::Acquire)
    }

    pub fn watch_handle(&self) -> CommitWatch {
        CommitWatch(self.tx.clone())
    }

    /// A test seam for HEAD changes that do not produce a Commit Observation.
    pub(crate) fn head_updates(&self) -> mpsc::Receiver<String> {
        let (tx, rx) = mpsc::channel();
        let _ = self.tx.send(Msg::ObserveHeads(tx));
        rx
    }

    /// Stops the thread and waits for it (dropping its writer sender).
    pub fn stop(self) -> thread::Result<()> {
        let _ = self.tx.send(Msg::Stop);
        self.handle.join()
    }
}

struct Tracked {
    project_id: String,
    folder: PathBuf,
    git_dir: PathBuf,
    baseline: Option<Baseline>,
    tracking_epoch: Option<usize>,
}

struct Baseline {
    logs_head: Option<(SystemTime, u64)>,
    count: u64,
    local_count: u64,
    head: Option<String>,
}

fn log_stamp(dir: &Path) -> io::Result<Option<(SystemTime, u64)>> {
    match std::fs::metadata(dir.join("logs").join("HEAD")) {
        Ok(meta) => Ok(Some((meta.modified()?, meta.len()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn spawn(
    rules: &'static Ruleset,
    git: Arc<Git>,
    writer: WriterSender,
    settings: CommitSettings,
    device_pause: DevicePauseHandle,
) -> io::Result<CommitObserver> {
    let (tx, rx) = mpsc::channel();
    let baselined = Arc::new(AtomicUsize::new(0));
    let published = Arc::clone(&baselined);
    let handle = thread::Builder::new()
        .name("traction-commits".to_owned())
        .spawn(move || {
            let mut tracked: HashMap<PathBuf, Tracked> = HashMap::new();
            let mut head_updates = None;
            let mut deadline = Instant::now() + settings.poll;
            loop {
                match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(Msg::Watch { project_id, folder }) => {
                        track(
                            &git,
                            &mut tracked,
                            project_id,
                            folder,
                            device_pause.tracking_epoch(now_ms_i64()),
                        );
                        published.store(
                            tracked.values().filter(|t| t.baseline.is_some()).count(),
                            Ordering::Release,
                        );
                    }
                    Ok(Msg::ObserveHeads(tx)) => head_updates = Some(tx),
                    Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => {}
                }
                if Instant::now() >= deadline {
                    for t in tracked.values_mut() {
                        let previous = head_updates
                            .as_ref()
                            .and_then(|_| t.baseline.as_ref()?.head.clone());
                        let epoch = device_pause.tracking_epoch(now_ms_i64());
                        if t.tracking_epoch != epoch {
                            t.baseline = None;
                            t.tracking_epoch = epoch;
                        }
                        if let Some(epoch) = epoch {
                            for commit in poll(rules, &git, t, now_ms()).unwrap_or_default() {
                                loop {
                                    match device_pause.with_tracking_epoch(
                                        epoch,
                                        now_ms_i64(),
                                        || writer.try_send(WriteOp::Commit(commit.clone())),
                                    ) {
                                        Some(Ok(true)) | None => break,
                                        Some(Ok(false)) => thread::sleep(Duration::from_millis(20)),
                                        Some(Err(_)) => return,
                                    }
                                }
                            }
                        }
                        if let (Some(tx), Some(head)) = (
                            &head_updates,
                            t.baseline.as_ref().and_then(|b| b.head.as_ref()),
                        ) && previous.as_ref() != Some(head)
                            && tx.send(head.clone()).is_err()
                        {
                            head_updates = None;
                        }
                    }
                    published.store(
                        tracked.values().filter(|t| t.baseline.is_some()).count(),
                        Ordering::Release,
                    );
                    deadline = Instant::now() + settings.poll;
                }
            }
        })?;
    Ok(CommitObserver {
        tx,
        handle,
        baselined,
    })
}

/// Starts tracking `folder`'s worktree, with its current state as the
/// baseline (a commit that already exists is never observed).
fn track(
    git: &Git,
    tracked: &mut HashMap<PathBuf, Tracked>,
    project_id: String,
    folder: PathBuf,
    tracking_epoch: Option<usize>,
) {
    let Ok((folder, git_dir)) = git.worktree(&folder) else {
        return;
    };
    if tracked.contains_key(&git_dir) {
        return;
    }
    let baseline = tracking_epoch.and_then(|_| read_baseline(git, &folder, &git_dir));
    tracked.insert(
        git_dir.clone(),
        Tracked {
            project_id,
            folder,
            git_dir,
            baseline,
            tracking_epoch,
        },
    );
}

fn read_baseline(git: &Git, folder: &Path, git_dir: &Path) -> Option<Baseline> {
    let logs_head = log_stamp(git_dir).ok()?;
    let head = git.head(folder).ok()?;
    let (count, local_count) = if head.is_some() {
        (
            git.reflog_count(folder, 0, false).ok()?,
            git.reflog_count(folder, 0, true).ok()?,
        )
    } else {
        (0, 0)
    };
    if log_stamp(git_dir).ok()? != logs_head {
        return None;
    }
    Some(Baseline {
        logs_head,
        head,
        count,
        local_count,
    })
}

/// Compare counts at the same reflog position to select just the newly
/// appended local operations. Git filters the action internally. Its
/// stdout carries only counts and OIDs; commit subjects never leave Git.
fn poll(
    rules: &Ruleset,
    git: &Git,
    t: &mut Tracked,
    observed_ms: u64,
) -> Option<Vec<CommitObservation>> {
    let stamp = log_stamp(&t.git_dir).ok()?;
    if t.baseline
        .as_ref()
        .is_some_and(|old| old.logs_head == stamp)
    {
        return None;
    }
    let next = read_baseline(git, &t.folder, &t.git_dir)?;
    let Some(old) = t.baseline.as_ref() else {
        t.baseline = Some(next);
        return None;
    };
    let mut found = Vec::new();
    let mut previous = old.head.clone();
    if next.local_count > old.local_count && next.count > old.count {
        let mut remaining = next.count - old.count;
        let mut previous_locals = old.local_count;
        while remaining > 0 {
            // Keep each child's output under the wrapper's stdout cap.
            let n = remaining.min(64);
            let older = remaining - n;
            let through = if older == 0 {
                next.local_count
            } else {
                git.reflog_count(&t.folder, older, true).ok()?
            };
            let local_len = through.checked_sub(previous_locals)?;
            if local_len > n {
                return None;
            }
            let locals = if local_len == 0 {
                Vec::new()
            } else {
                git.reflog_oids(&t.folder, older, local_len, true).ok()?
            };
            let transitions = git.reflog_oids(&t.folder, older, n, false).ok()?;
            if transitions.len() as u64 != n || locals.len() as u64 != local_len {
                return None;
            }
            for (offset, oid) in transitions.iter().enumerate().rev() {
                let mut local = locals.contains(oid);
                // A checkout or reset can revisit a local commit's OID.
                // Resolve repeated OIDs by comparing adjacent reflog prefixes.
                if local && transitions.iter().filter(|other| *other == oid).count() > 1 {
                    let position = older + offset as u64;
                    let including = git.reflog_count(&t.folder, position, true).ok()?;
                    let excluding = git.reflog_count(&t.folder, position + 1, true).ok()?;
                    local = including.checked_sub(excluding)? == 1;
                }
                if local {
                    let meta = git.metadata(&t.folder, oid).ok()?;
                    if meta.first_parent == previous
                        && meta.committed_ms.abs_diff(observed_ms) <= rules.commit_freshness_ms
                    {
                        found.push(CommitObservation {
                            project_id: t.project_id.clone(),
                            commit_oid: oid.clone(),
                            observed_ms,
                        });
                    }
                }
                previous = Some(oid.clone());
            }
            remaining = older;
            previous_locals = through;
        }
        if previous != next.head {
            return None;
        }
    }
    // A racing append or failed query leaves every cursor available for retry.
    if log_stamp(&t.git_dir).ok()? != next.logs_head {
        return None;
    }
    t.baseline = Some(next);
    Some(found)
}
