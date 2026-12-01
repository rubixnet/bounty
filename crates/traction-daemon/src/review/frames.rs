//! What the `/submit` page reads and does, as blocking calls run off the
//! bus runtime. Reads open SQLite `mode=ro`; the only write, a Redaction,
//! goes through the single writer and is waited for.
//!
//! Every JSON shape here holds ids, timestamps, closed enums, counts and
//! percentages only: no titles, paths or file names.

use std::path::{Path, PathBuf};

use serde::Serialize;
use traction_core::{FrameTrigger, parse_frame_id};

use crate::audit::{self, ExportError, ExportSummary};
use crate::capture::vault::{self, VaultKey};
use crate::storage;
use crate::writer::WriterSender;

/// The export folder inside the data folder.
pub const EXPORTS_DIR: &str = "exports";
/// Frame ids one Redaction request may name.
pub const MAX_REDACT_IDS: usize = 4096;

/// A Frame's pixels as the page shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PixelsShown {
    /// In the Vault; viewable.
    Present,
    /// Gone by the user's choice (or a file gone or unreadable: spec choice
    /// B counts those as user Redactions too).
    Redacted,
    /// Retention deleted the pixels.
    Expired,
}

#[derive(Debug, Serialize)]
pub struct FrameView {
    pub frame_id: String,
    pub captured_at_ms: u64,
    pub trigger: FrameTrigger,
    pub pixels: PixelsShown,
    pub width: u32,
    pub height: u32,
}

/// The filmstrip plus its figures.
#[derive(Debug, Serialize)]
pub struct Filmstrip {
    pub project_id: String,
    pub frames: Vec<FrameView>,
    #[serde(flatten)]
    pub figures: Figures,
}

/// Counts and shares (`*_pct` in percent, 0 when there are no Frames).
#[derive(Debug, Serialize)]
pub struct Figures {
    pub frame_count: usize,
    pub redacted_user: usize,
    pub expired: usize,
    pub redacted_user_pct: f64,
    pub expired_pct: f64,
}

impl Figures {
    fn new(frame_count: usize, redacted_user: usize, expired: usize) -> Self {
        let pct = |n: usize| {
            if frame_count == 0 {
                0.0
            } else {
                n as f64 * 100.0 / frame_count as f64
            }
        };
        Self {
            frame_count,
            redacted_user,
            expired,
            redacted_user_pct: pct(redacted_user),
            expired_pct: pct(expired),
        }
    }
}

impl From<ExportSummary> for Figures {
    fn from(s: ExportSummary) -> Self {
        Self::new(s.frame_count, s.redacted_user, s.expired)
    }
}

/// Why a page action failed: a fixed code for the JSON answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    UnknownProject,
    UnknownFrame,
    NothingSealed,
    /// The writer has stopped.
    Busy,
    /// The Redaction is queued on the writer but its commit failed or took
    /// too long: it is kept and retried, so it still lands. Asking again is
    /// harmless (a Redaction is idempotent).
    RedactionPending,
    Internal,
}

impl Failure {
    pub fn code(self) -> &'static str {
        match self {
            Failure::UnknownProject => "unknown_project",
            Failure::UnknownFrame => "unknown_frame",
            Failure::NothingSealed => "nothing_sealed",
            Failure::Busy => "busy",
            Failure::RedactionPending => "redaction_pending",
            Failure::Internal => "internal_error",
        }
    }
}

impl From<ExportError> for Failure {
    fn from(error: ExportError) -> Self {
        match error {
            ExportError::UnknownProject => Failure::UnknownProject,
            ExportError::NoChains => Failure::NothingSealed,
            ExportError::UnknownFrame(_) => Failure::UnknownFrame,
            _ => Failure::Internal,
        }
    }
}

fn read_only(data_dir: &Path) -> Result<rusqlite::Connection, Failure> {
    storage::open_read_only(data_dir).map_err(|_| Failure::Internal)
}

/// The data folder knows `project_id`.
pub fn project_known(data_dir: &Path, project_id: &str) -> Result<bool, Failure> {
    audit::project_known(&read_only(data_dir)?, project_id).map_err(|_| Failure::Internal)
}

/// The Frames an export of `project_id` carries, oldest first. Frames are
/// device-wide (a Frame Record has no Project, and every bundle carries the
/// Frames of every sealed window, spec S3), so this is the same list for
/// every Project; the session's Project names the bundle that is exported. A Frame
/// whose Vault file is gone counts as a user Redaction (spec choice B); its
/// file is checked for existence only, never decrypted here.
pub fn filmstrip(data_dir: &Path, project_id: &str) -> Result<Filmstrip, Failure> {
    let conn = read_only(data_dir)?;
    let records = match audit::exported_records(&conn) {
        Ok(records) => records,
        Err(ExportError::NoChains) => Vec::new(),
        Err(error) => return Err(error.into()),
    };
    let mut local = conn
        .prepare("SELECT pixels_state, width, height FROM frame WHERE frame_id = ?1")
        .map_err(|_| Failure::Internal)?;
    let mut frames = Vec::with_capacity(records.len());
    for record in records {
        let (state, width, height): (String, u32, u32) = local
            .query_row([&record.frame_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .map_err(|_| Failure::Internal)?;
        let pixels = match state.as_str() {
            "expired" => PixelsShown::Expired,
            "present" if vault::frame_path(data_dir, &record.frame_id).is_file() => {
                PixelsShown::Present
            }
            _ => PixelsShown::Redacted,
        };
        frames.push(FrameView {
            frame_id: record.frame_id,
            captured_at_ms: record.captured_at_ms,
            trigger: record.trigger,
            pixels,
            width,
            height,
        });
    }
    let count = |shown| frames.iter().filter(|f| f.pixels == shown).count();
    let figures = Figures::new(
        frames.len(),
        count(PixelsShown::Redacted),
        count(PixelsShown::Expired),
    );
    Ok(Filmstrip {
        project_id: project_id.to_owned(),
        frames,
        figures,
    })
}

/// One Frame's WebP bytes, decrypted now and verified against its record.
/// `None` when it has no viewable pixels. Nothing is kept afterwards.
pub fn frame_webp(data_dir: &Path, frame_id: &str) -> Result<Option<Vec<u8>>, Failure> {
    if parse_frame_id(frame_id).is_none() {
        return Ok(None);
    }
    let conn = read_only(data_dir)?;
    let hash: Option<String> = conn
        .query_row(
            "SELECT frame_hash FROM frame WHERE frame_id = ?1 AND pixels_state = 'present'",
            [frame_id],
            |r| r.get(0),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            _ => Err(Failure::Internal),
        })?;
    let Some(hash) = hash else { return Ok(None) };
    let Some(key) = VaultKey::load(data_dir).map_err(|_| Failure::Internal)? else {
        return Ok(None);
    };
    Ok(audit::read_verified(data_dir, &key, frame_id, &hash).map(|(webp, _salt)| webp))
}

/// Redacts `frame_ids` for good through the single writer and waits for
/// the commit (after which their Vault files are deleted). Every id must
/// name a recorded Frame, or nothing is redacted.
pub fn redact(
    data_dir: &Path,
    writer: &WriterSender,
    frame_ids: &[String],
    at_ms: u64,
) -> Result<(), Failure> {
    {
        let conn = read_only(data_dir)?;
        let mut known = conn
            .prepare("SELECT 1 FROM frame WHERE frame_id = ?1")
            .map_err(|_| Failure::Internal)?;
        for id in frame_ids {
            let ok = parse_frame_id(id).is_some()
                && known.exists([id]).map_err(|_| Failure::Internal)?;
            if !ok {
                return Err(Failure::UnknownFrame);
            }
        }
    }
    match audit::commit_redaction(writer, data_dir, frame_ids, at_ms) {
        Ok(true) => Ok(()),
        Ok(false) => Err(Failure::RedactionPending),
        Err(_) => Err(Failure::Busy),
    }
}

/// `<project_id>-<ts>` with every character a file name may not hold on any
/// OS (the `:` of `dir:`/`git:`) turned into `-`.
pub fn export_id(project_id: &str, at_ms: u64) -> String {
    let stem: String = project_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    format!("{stem}-{at_ms}")
}

/// `<data-dir>/exports/<export_id>.traction-bundle`.
pub fn export_path(data_dir: &Path, export_id: &str) -> PathBuf {
    data_dir
        .join(EXPORTS_DIR)
        .join(format!("{export_id}.traction-bundle"))
}

/// Writes the archive to [`export_path`]; returns its id and figures.
pub fn export(data_dir: &Path, project_id: &str, at_ms: u64) -> Result<(String, Figures), Failure> {
    std::fs::create_dir_all(data_dir.join(EXPORTS_DIR)).map_err(|_| Failure::Internal)?;
    let id = export_id(project_id, at_ms);
    let summary = audit::export_bundle(data_dir, project_id, &export_path(data_dir, &id), at_ms)?;
    Ok((id, summary.into()))
}

/// The exported archive `export_id` of `project_id`, or `None` when the id
/// is not one of its exports.
pub fn read_export(data_dir: &Path, project_id: &str, export_id: &str) -> Option<Vec<u8>> {
    let (stem, ts) = export_id.rsplit_once('-')?;
    let ts: u64 = ts.parse().ok()?;
    if export_id != self::export_id(project_id, ts) || !stem.is_ascii() {
        return None;
    }
    std::fs::read(export_path(data_dir, export_id)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_export_id_is_a_safe_file_name_on_every_os() {
        assert_eq!(
            export_id("git:0a1b", 1_800_000_000_000),
            "git-0a1b-1800000000000"
        );
    }

    #[test]
    fn only_this_projects_export_ids_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let id = export_id("dir:ab", 7);
        std::fs::create_dir_all(dir.path().join(EXPORTS_DIR)).unwrap();
        std::fs::write(export_path(dir.path(), &id), b"x").unwrap();
        assert_eq!(read_export(dir.path(), "dir:ab", &id), Some(b"x".to_vec()));
        for bad in ["dir-ab-x", "../dir-ab-7", "dir-cd-7", "dir-ab-7/..", ""] {
            assert_eq!(read_export(dir.path(), "dir:ab", bad), None, "{bad}");
        }
        assert_eq!(read_export(dir.path(), "dir:cd", &id), None);
    }

    #[test]
    fn shares_are_percentages_and_zero_without_frames() {
        let f = Figures::new(6, 3, 1);
        assert_eq!(f.redacted_user_pct, 50.0);
        assert!((f.expired_pct - 100.0 / 6.0).abs() < 1e-9);
        assert_eq!(Figures::new(0, 0, 0).redacted_user_pct, 0.0);
    }
}
