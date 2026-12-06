//! Vault retention (spec S2, Q11).
//!
//! A daily job deletes Frame pixels older than `VAULT_RETENTION` (45 days)
//! and sets `pixels_state = expired`, and enforces `vault_max_bytes`
//! oldest-first. Frame Records are never deleted: they are sealed in the
//! chain. The job only *plans* here (read-only); the state change and the
//! file deletion are one [`WriteOp::ExpireFrames`] on the single writer,
//! which removes each file only after its row is committed.
//!
//! Two kinds of Project are skipped by age and by the cap alike:
//! - **pinned** (`traction-daemon vault pin|unpin <project_id>`, stored in
//!   `vault_pins.json`), and
//! - with a **pending submission** (`submit` holds a marker file under
//!   `pending-submissions/` while it runs, so the Frames it is about to send
//!   are not expired under it; a marker older than [`PENDING_MAX_AGE`] is a
//!   crashed submit and is ignored).
//!
//! A Frame belongs to every Project that had work (a Work Bucket or a stored
//! event) in the Frame's 2-minute window.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use traction_core::TRACTION_RULES_1;
use traction_core::sync::validate_project_id;

use super::vault::frame_path;
use crate::audit::Outcome;
use crate::fsutil::write_atomically;
use crate::storage::{DB_FILE, ExpireFrames, WriteOp};
use crate::writer::WriterSender;

/// The pinned Projects, in the data folder.
pub const PINS_FILE: &str = "vault_pins.json";
/// One marker file per submission in flight.
pub const PENDING_DIR: &str = "pending-submissions";
/// A pending-submission marker older than this is ignored.
pub const PENDING_MAX_AGE: Duration = Duration::from_secs(6 * 60 * 60);

const USAGE: &str =
    "usage: traction-daemon vault pin|unpin|pins [<project_id>] [--data-dir <path>]";

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pins {
    projects: BTreeSet<String>,
}

/// The pinned Project ids. Missing or unreadable is none pinned.
pub fn pinned(data_dir: &Path) -> BTreeSet<String> {
    std::fs::read(data_dir.join(PINS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Pins>(&bytes).ok())
        .map(|p| p.projects)
        .unwrap_or_default()
}

fn store_pins(data_dir: &Path, projects: BTreeSet<String>) -> io::Result<()> {
    let text = serde_json::to_vec(&Pins { projects }).map_err(io::Error::other)?;
    std::fs::create_dir_all(data_dir)?;
    write_atomically(data_dir, PINS_FILE, &text)
}

/// Pins a Project: its Frames' pixels never expire.
pub fn pin(data_dir: &Path, project_id: &str) -> io::Result<()> {
    let mut projects = pinned(data_dir);
    projects.insert(project_id.to_owned());
    store_pins(data_dir, projects)
}

/// Unpins a Project (its Frames expire by the normal rules again).
pub fn unpin(data_dir: &Path, project_id: &str) -> io::Result<()> {
    let mut projects = pinned(data_dir);
    projects.remove(project_id);
    store_pins(data_dir, projects)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    project_id: String,
    since_ms: u64,
}

fn pending_marker(data_dir: &Path, project_id: &str) -> PathBuf {
    let digest = Sha256::digest(project_id.as_bytes());
    let name: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    data_dir.join(PENDING_DIR).join(format!("{name}.json"))
}

/// Marks a submission of `project_id` as pending until dropped.
pub struct PendingSubmission {
    marker: PathBuf,
}

impl PendingSubmission {
    pub fn begin(data_dir: &Path, project_id: &str, now_ms: u64) -> io::Result<Self> {
        let marker = pending_marker(data_dir, project_id);
        let text = serde_json::to_vec(&Pending {
            project_id: project_id.to_owned(),
            since_ms: now_ms,
        })
        .map_err(io::Error::other)?;
        std::fs::create_dir_all(data_dir.join(PENDING_DIR))?;
        write_atomically(
            &data_dir.join(PENDING_DIR),
            marker
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("x.json"),
            &text,
        )?;
        Ok(Self { marker })
    }
}

impl Drop for PendingSubmission {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.marker);
    }
}

/// The Projects with a submission in flight at `now_ms`.
pub fn pending(data_dir: &Path, now_ms: u64) -> BTreeSet<String> {
    let max_age = u64::try_from(PENDING_MAX_AGE.as_millis()).unwrap_or(u64::MAX);
    let Ok(entries) = std::fs::read_dir(data_dir.join(PENDING_DIR)) else {
        return BTreeSet::new();
    };
    entries
        .flatten()
        .filter_map(|e| std::fs::read(e.path()).ok())
        .filter_map(|bytes| serde_json::from_slice::<Pending>(&bytes).ok())
        .filter(|p| now_ms.saturating_sub(p.since_ms) < max_age)
        .map(|p| p.project_id)
        .collect()
}

/// What retention would do: the `frame_id`s whose pixels to delete, oldest
/// first. Read-only.
pub fn plan(
    data_dir: &Path,
    now_ms: u64,
    retention: Duration,
    max_bytes: u64,
) -> rusqlite::Result<Vec<String>> {
    let conn = Connection::open_with_flags(
        data_dir.join(DB_FILE),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_secs(2))?;
    let protected_projects: BTreeSet<String> = pinned(data_dir)
        .into_iter()
        .chain(pending(data_dir, now_ms))
        .collect();
    let width = i64::try_from(TRACTION_RULES_1.activity_rollup_ms).unwrap_or(i64::MAX);
    let mut stmt = conn.prepare(
        "SELECT frame_id, captured_at_ms, window_start_ms FROM frame
         WHERE pixels_state = 'present' ORDER BY captured_at_ms, frame_id",
    )?;
    let frames: Vec<(String, i64, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut projects_in_window = conn.prepare(
        "SELECT project_id FROM work_bucket
             WHERE minute_start_ms >= ?1 AND minute_start_ms < ?1 + ?2
         UNION
         SELECT project_id FROM traction_event
             WHERE timestamp_ms >= ?1 AND timestamp_ms < ?1 + ?2 AND project_id IS NOT NULL",
    )?;
    let retention_ms = i64::try_from(retention.as_millis()).unwrap_or(i64::MAX);
    let cutoff = i64::try_from(now_ms)
        .unwrap_or(i64::MAX)
        .saturating_sub(retention_ms);
    // (frame_id, bytes, expired by age)
    let mut candidates: Vec<(String, u64, bool)> = Vec::new();
    let mut total: u64 = 0;
    for (frame_id, captured_at, window) in frames {
        let size = std::fs::metadata(frame_path(data_dir, &frame_id)).map_or(0, |m| m.len());
        total = total.saturating_add(size);
        let protected = !protected_projects.is_empty()
            && projects_in_window
                .query_map([window, width], |r| r.get::<_, String>(0))?
                .flatten()
                .any(|p| protected_projects.contains(&p));
        if !protected {
            candidates.push((frame_id, size, captured_at <= cutoff));
        }
    }
    let mut expire: Vec<String> = Vec::new();
    let mut rest: Vec<(String, u64)> = Vec::new();
    for (frame_id, size, old) in candidates {
        if old {
            total = total.saturating_sub(size);
            expire.push(frame_id);
        } else {
            rest.push((frame_id, size));
        }
    }
    // The cap: oldest first among what is left (protected Frames count
    // toward the total but are never removed).
    for (frame_id, size) in rest {
        if total <= max_bytes {
            break;
        }
        total = total.saturating_sub(size);
        expire.push(frame_id);
    }
    Ok(expire)
}

/// Plans and queues one retention pass on the writer. Returns how many
/// Frames it expired.
pub fn run(
    data_dir: &Path,
    writer: &WriterSender,
    now_ms: u64,
    retention: Duration,
    max_bytes: u64,
) -> usize {
    let ids = match plan(data_dir, now_ms, retention, max_bytes) {
        Ok(ids) => ids,
        Err(error) => {
            crate::log::error("vault retention could not read the Frame records", &error);
            return 0;
        }
    };
    if ids.is_empty() {
        return 0;
    }
    let count = ids.len();
    let files = ids
        .into_iter()
        .map(|id| {
            let path = frame_path(data_dir, &id);
            (id, path)
        })
        .collect();
    let _ = writer.send(WriteOp::ExpireFrames(ExpireFrames { files }));
    count
}

/// `traction-daemon vault pin|unpin <project_id>` and `vault pins`.
pub fn run_vault(mut args: impl Iterator<Item = OsString>) -> Result<Outcome, String> {
    let action = args
        .next()
        .and_then(|a| a.into_string().ok())
        .ok_or(USAGE)?;
    let (mut project, mut data_dir) = (None::<String>, None::<PathBuf>);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--data-dir") => data_dir = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            Some(id) if project.is_none() && !id.starts_with("--") => {
                project = Some(id.to_owned());
            }
            _ => return Err(USAGE.to_owned()),
        }
    }
    let data_dir = match data_dir {
        Some(dir) => dir,
        None => {
            crate::DaemonConfig::default_for_user()
                .map_err(|e| e.to_string())?
                .data_dir
        }
    };
    let fail = |e: io::Error| format!("cannot update {PINS_FILE}: {e}");
    let valid = |p: Option<String>| -> Result<String, String> {
        let p = p.ok_or(USAGE)?;
        validate_project_id(&p).map_err(|_| "that is not a Project id".to_owned())?;
        Ok(p)
    };
    let stdout = match action.as_str() {
        "pin" => {
            let p = valid(project)?;
            pin(&data_dir, &p).map_err(fail)?;
            format!("pinned {p}: its Frames never expire\n")
        }
        "unpin" => {
            let p = valid(project)?;
            unpin(&data_dir, &p).map_err(fail)?;
            format!("unpinned {p}\n")
        }
        "pins" if project.is_none() => pinned(&data_dir)
            .into_iter()
            .map(|p| format!("{p}\n"))
            .collect(),
        _ => return Err(USAGE.to_owned()),
    };
    Ok(Outcome { stdout, code: 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_round_trip_and_unpinning_an_unpinned_project_is_fine() {
        let dir = tempfile::tempdir().unwrap();
        assert!(pinned(dir.path()).is_empty());
        pin(dir.path(), "dir:a").unwrap();
        pin(dir.path(), "dir:b").unwrap();
        pin(dir.path(), "dir:a").unwrap();
        assert_eq!(pinned(dir.path()).len(), 2);
        unpin(dir.path(), "dir:a").unwrap();
        unpin(dir.path(), "dir:zzz").unwrap();
        assert_eq!(pinned(dir.path()), BTreeSet::from(["dir:b".to_owned()]));
    }

    #[test]
    fn a_pending_marker_lasts_while_the_guard_lives_and_a_stale_one_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let now = 1_000_000_000;
        {
            let _guard = PendingSubmission::begin(dir.path(), "dir:a", now).unwrap();
            assert_eq!(
                pending(dir.path(), now + 1_000),
                BTreeSet::from(["dir:a".to_owned()])
            );
            assert!(
                pending(dir.path(), now + 7 * 3_600_000).is_empty(),
                "a crashed submit's marker goes stale"
            );
        }
        assert!(pending(dir.path(), now + 1_000).is_empty(), "dropped");
    }

    #[test]
    fn the_cli_validates_the_project_id() {
        let dir = tempfile::tempdir().unwrap();
        let args = |list: &[&str]| {
            list.iter()
                .map(OsString::from)
                .collect::<Vec<_>>()
                .into_iter()
        };
        let d = dir.path().to_str().unwrap();
        assert!(run_vault(args(&["pin", "not an id", "--data-dir", d])).is_err());
        assert!(run_vault(args(&["pin"])).is_err());
        assert!(run_vault(args(&["bogus"])).is_err());
        let id = format!("dir:{}", "a".repeat(64));
        let out = run_vault(args(&["pin", &id, "--data-dir", d])).unwrap();
        assert!(out.stdout.contains("pinned"));
        let out = run_vault(args(&["pins", "--data-dir", d])).unwrap();
        assert_eq!(out.stdout, format!("{id}\n"));
    }
}
