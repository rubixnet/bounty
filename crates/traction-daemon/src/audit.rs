//! The offline half of Steps 3a/3c: `export-bundle` writes one Project's
//! Audit Bundle (the `.traction-bundle` archive, or bare JSON for a `.json`
//! path) and `verify` checks a bundle or a local data folder with the same
//! `traction-core` verifier the server uses. Neither needs the daemon to run
//! or a network.
//!
//! Both open SQLite `mode=ro` with `PRAGMA query_only = ON`. The only write
//! is `export-bundle --redact`, which needs the daemon stopped: it takes the
//! single-instance lock, so it is the only writer (see
//! [`storage::redact_frames_stopped`]).
//!
//! **Before export, the daemon decides** (spec choice B): a Frame of an
//! exported window whose Vault file is gone, unreadable or does not hash to
//! its record ships as `redacted: true` with no files, `reason: "expired"`
//! when retention deleted it and `"user"` otherwise.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use traction_core::{
    ArchiveLimits, BundleChain, BundleError, BundleInput, BundlePolicy, BundleReport, ChainError,
    ChainReport, FrameEntry, FrameRecord, KeyId, PayloadPart, RedactionReason, TRACTION_RULES_1,
    VerifyPolicy, VerifyingKeyHex, build_bundle, frame_hash_hex, open_bundle, verify_opened,
    write_archive,
};

use crate::capture::vault::{self, VaultKey};

use crate::clock::now_ms;
use crate::storage::{self, VerifyDatabaseError};
use crate::{fsutil, signing_key};

/// Why a bundle could not be exported. Each message is one line.
#[derive(Debug)]
pub enum ExportError {
    UnknownProject,
    NoChains,
    SigningKey(io::Error),
    KeyIsNotCurrent,
    Database(rusqlite::Error),
    Write(io::Error),
    /// `--redact` named a Frame the data folder does not hold.
    UnknownFrame(String),
    /// `--redact` while the daemon runs (it is the only writer then).
    DaemonRunning,
    /// The single-instance lock could not be checked.
    Lock(io::Error),
    /// A redacted Frame's Vault file could not be deleted.
    Redact(io::Error),
    Vault(io::Error),
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExportError::UnknownProject => f.write_str("unknown project id"),
            ExportError::NoChains => {
                f.write_str("nothing is sealed yet: the data folder holds no Chain Link")
            }
            ExportError::SigningKey(e) => write!(f, "cannot read signing.key: {e}"),
            ExportError::KeyIsNotCurrent => f.write_str(
                "signing.key is not the key of the newest chain; start the daemon once so it \
                 seals a first link, then export again",
            ),
            ExportError::Database(e) => write!(f, "cannot read the database: {e}"),
            ExportError::Write(e) => write!(f, "cannot write the bundle: {e}"),
            ExportError::UnknownFrame(id) => write!(f, "unknown frame id {id}"),
            ExportError::DaemonRunning => f.write_str(
                "the daemon is running; stop it before `--redact` (it is the only writer \
                 while it runs)",
            ),
            ExportError::Vault(e) => write!(f, "cannot read the Vault: {e}"),
            ExportError::Lock(e) => write!(f, "cannot check the daemon lock: {e}"),
            ExportError::Redact(e) => write!(
                f,
                "the redaction is recorded but a Vault file could not be deleted ({e}); \
                 run the same command again"
            ),
        }
    }
}

impl std::error::Error for ExportError {}

/// Which container `export-bundle` writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    /// The `.traction-bundle` archive (`tar.zst`), with Frame files.
    Archive,
    /// Bare canonical JSON (`.traction-bundle.json`): Frame entries, no
    /// files.
    Json,
}

impl Container {
    /// JSON for a path ending in `.json`, the archive otherwise.
    pub fn for_path(out: &Path) -> Self {
        if out
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            Container::Json
        } else {
            Container::Archive
        }
    }
}

/// What an export contained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportSummary {
    pub frame_count: usize,
    pub redacted_user: usize,
    pub expired: usize,
}

/// Writes `project_id`'s bundle to `out` (container from the extension),
/// stamped `exported_at_ms`.
pub fn export_bundle(
    data_dir: &Path,
    project_id: &str,
    out: &Path,
    exported_at_ms: u64,
) -> Result<ExportSummary, ExportError> {
    let (bytes, summary) = export_bundle_bytes(
        data_dir,
        project_id,
        Container::for_path(out),
        exported_at_ms,
    )?;
    fsutil::replace_file(out, &bytes).map_err(ExportError::Write)?;
    let exports = data_dir.join(crate::review::frames::EXPORTS_DIR);
    if out.parent() == Some(exports.as_path())
        && let Ok(relative) = out.strip_prefix(data_dir)
    {
        crate::local_state::record(data_dir, relative, &bytes);
    }
    Ok(summary)
}

/// The bundle's bytes in `container`.
pub fn export_bundle_bytes(
    data_dir: &Path,
    project_id: &str,
    container: Container,
    exported_at_ms: u64,
) -> Result<(Vec<u8>, ExportSummary), ExportError> {
    let mut db = storage::open_read_only(data_dir).map_err(ExportError::Database)?;
    // The finalizer can seal more rows while the export is being assembled.
    let conn = db.transaction().map_err(ExportError::Database)?;
    if !project_known(&conn, project_id).map_err(ExportError::Database)? {
        return Err(ExportError::UnknownProject);
    }
    let Sealed {
        stored,
        rows,
        records,
    } = load_sealed(&conn)?;
    let key = signing_key::load_existing(data_dir).map_err(ExportError::SigningKey)?;
    let disclosed: BTreeSet<u64> = stored
        .chains
        .iter()
        .flat_map(|c| &c.links)
        .filter(|l| l.payload.discloses_frames_to(project_id))
        .map(|l| l.header.window_start_ms)
        .collect();
    let (frames, files) = decide_frames(&conn, data_dir, records, &disclosed)?;
    drop(conn);
    let summary = ExportSummary {
        frame_count: frames
            .iter()
            .filter(|f| f.reason != Some(RedactionReason::OutOfScope))
            .count(),
        redacted_user: frames
            .iter()
            .filter(|f| f.reason == Some(RedactionReason::User))
            .count(),
        expired: frames
            .iter()
            .filter(|f| f.reason == Some(RedactionReason::Expired))
            .count(),
    };
    let chains = stored
        .chains
        .into_iter()
        .map(|chain| BundleChain {
            public_key: chain.key.to_hex(),
            links: chain.links,
        })
        .collect();
    let bundle = build_bundle(
        &key,
        BundleInput {
            project_id: project_id.to_owned(),
            chains,
            work_buckets: rows.work_buckets,
            commits: rows.commits,
            rollups: rows.rollups,
            frames,
            exported_at_ms,
        },
    )
    .map_err(|e| match e {
        traction_core::BundleBuildError::NoChains => ExportError::NoChains,
        _ => ExportError::KeyIsNotCurrent,
    })?;
    let json = bundle.to_canonical_bytes();
    let bytes = match container {
        Container::Json => json,
        Container::Archive => {
            let files: Vec<(String, Vec<u8>, Vec<u8>)> = files
                .into_iter()
                .map(|(id, (webp, salt))| (id, webp, salt))
                .collect();
            write_archive(&json, &files)
        }
    };
    Ok((bytes, summary))
}

/// The data folder knows `project_id` (a registered Project, or one with
/// Work Buckets).
pub(crate) fn project_known(
    conn: &rusqlite::Connection,
    project_id: &str,
) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM project WHERE project_id = ?1)
             OR EXISTS (SELECT 1 FROM work_bucket WHERE project_id = ?1)",
        [project_id],
        |row| row.get(0),
    )
}

/// Everything sealed, plus the Frame Records an export carries.
struct Sealed {
    stored: storage::StoredChains,
    rows: traction_core::RowSet,
    /// The Frames of every sealed window: each link's `frame_digest` needs
    /// all of its window's records.
    records: Vec<FrameRecord>,
}

fn load_sealed(conn: &rusqlite::Connection) -> Result<Sealed, ExportError> {
    let stored = storage::load_chains(conn).map_err(ExportError::Database)?;
    let first_window = stored
        .chains
        .first()
        .and_then(|chain| chain.links.first())
        .map(|link| link.header.window_start_ms)
        .ok_or(ExportError::NoChains)?;
    let mut rows =
        storage::load_sealed_rows(conn, first_window, u64::try_from(i64::MAX).unwrap_or(0))
            .map_err(ExportError::Database)?;
    let link_windows: BTreeSet<u64> = stored
        .chains
        .iter()
        .flat_map(|c| c.links.iter().map(|l| l.header.window_start_ms))
        .collect();
    let width = TRACTION_RULES_1.activity_rollup_ms;
    let records: Vec<FrameRecord> = rows
        .frames
        .take()
        .unwrap_or_default()
        .into_iter()
        .filter(|f| link_windows.contains(&(f.captured_at_ms / width * width)))
        .collect();
    Ok(Sealed {
        stored,
        rows,
        records,
    })
}

/// Whether the Frame's actual capture time is covered by a window belonging
/// exclusively to this Project. Used for direct pixel reads and Redactions.
pub(crate) fn project_frame(
    conn: &rusqlite::Connection,
    project_id: &str,
    frame_id: &str,
) -> rusqlite::Result<bool> {
    use rusqlite::OptionalExtension;
    let Some((at, _)) = traction_core::parse_frame_id(frame_id) else {
        return Ok(false);
    };
    let Ok(at) = i64::try_from(at) else {
        return Ok(false);
    };
    let width = TRACTION_RULES_1.activity_rollup_ms as i64;
    let payload: Option<String> = conn
        .prepare_cached(
            "SELECT l.payload_json FROM frame f JOIN chain_link l ON l.window_start_ms = ?3
         WHERE f.frame_id = ?1 AND f.captured_at_ms = ?2 AND f.window_start_ms = ?3",
        )?
        .query_row(rusqlite::params![frame_id, at, at / width * width], |row| {
            row.get(0)
        })
        .optional()?;
    match payload {
        None => Ok(false),
        Some(json) => {
            let link: traction_core::LinkPayload = serde_json::from_str(&json)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            Ok(link.discloses_frames_to(project_id))
        }
    }
}

/// Decrypted `(webp, salt)` per unredacted `frame_id`.
type FrameBytes = BTreeMap<String, (Vec<u8>, Vec<u8>)>;

/// Spec choice B, before export: a Frame ships unredacted only when its
/// Vault file decrypts and hashes to its record.
fn decide_frames(
    conn: &rusqlite::Connection,
    data_dir: &Path,
    records: Vec<FrameRecord>,
    disclosed: &BTreeSet<u64>,
) -> Result<(Vec<FrameEntry>, FrameBytes), ExportError> {
    let vault_key = if !records
        .iter()
        .any(|f| disclosed.contains(&f.window_start_ms()))
    {
        None
    } else {
        VaultKey::load(data_dir).map_err(ExportError::Vault)?
    };
    let mut state = conn
        .prepare("SELECT pixels_state FROM frame WHERE frame_id = ?1")
        .map_err(ExportError::Database)?;
    let mut entries = Vec::with_capacity(records.len());
    let mut files = FrameBytes::new();
    for record in records {
        if !disclosed.contains(&record.window_start_ms()) {
            entries.push(FrameEntry {
                record,
                redacted: true,
                reason: Some(RedactionReason::OutOfScope),
            });
            continue;
        }
        let pixels: String = state
            .query_row([&record.frame_id], |row| row.get(0))
            .map_err(ExportError::Database)?;
        let readable = match (&vault_key, pixels.as_str()) {
            (Some(key), "present") => {
                read_verified(data_dir, key, &record.frame_id, &record.frame_hash)
            }
            _ => None,
        };
        let reason = match (&readable, pixels.as_str()) {
            (Some(_), _) => None,
            (None, "expired") => Some(RedactionReason::Expired),
            (None, _) => Some(RedactionReason::User),
        };
        if let Some(bytes) = readable {
            files.insert(record.frame_id.clone(), bytes);
        }
        entries.push(FrameEntry {
            record,
            redacted: reason.is_some(),
            reason,
        });
    }
    Ok((entries, files))
}

/// `(webp, salt)` when the Vault file decrypts and hashes to `frame_hash`.
pub(crate) fn read_verified(
    data_dir: &Path,
    key: &VaultKey,
    frame_id: &str,
    frame_hash: &str,
) -> Option<(Vec<u8>, Vec<u8>)> {
    let hash = decode_hash(frame_hash)?;
    let (salt, webp) = vault::read_frame(data_dir, key, frame_id, &hash).ok()?;
    (frame_hash_hex(&webp, &salt) == frame_hash).then(|| (webp, salt.to_vec()))
}

pub(crate) fn decode_hash(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Redaction in a **running** daemon (the S4 `/submit` page): queues one
/// [`storage::RedactFrames`] on the single writer, which records it and then
/// permanently deletes each Vault file.
pub fn queue_redaction(
    writer: &crate::writer::WriterSender,
    data_dir: &Path,
    frame_ids: &[String],
    at_ms: u64,
) -> Result<(), crate::writer::WriterGone> {
    writer.send(storage::WriteOp::RedactFrames(redaction(
        data_dir, frame_ids, at_ms,
    )))
}

/// [`queue_redaction`], waiting for the commit (and so the Vault deletes):
/// `Ok(true)` once done. Blocks; see [`crate::writer::WriterSender::send_committed`].
pub(crate) fn commit_redaction(
    writer: &crate::writer::WriterSender,
    data_dir: &Path,
    frame_ids: &[String],
    at_ms: u64,
) -> Result<bool, crate::writer::WriterGone> {
    writer.send_committed(storage::WriteOp::RedactFrames(redaction(
        data_dir, frame_ids, at_ms,
    )))
}

fn redaction(data_dir: &Path, frame_ids: &[String], at_ms: u64) -> storage::RedactFrames {
    storage::RedactFrames {
        files: frame_ids
            .iter()
            .filter(|id| traction_core::parse_frame_id(id).is_some())
            .map(|id| (id.clone(), vault::frame_path(data_dir, id)))
            .collect(),
        redacted_at_ms: at_ms,
    }
}

/// `--redact`: permanently deletes each Frame's Vault file and records the
/// Redaction. Needs the daemon stopped (it takes the single-instance lock).
pub fn redact_frames(data_dir: &Path, frame_ids: &[String], at_ms: u64) -> Result<(), ExportError> {
    redact_selected_frames(data_dir, None, frame_ids, at_ms)
}

fn redact_selected_frames(
    data_dir: &Path,
    project_id: Option<&str>,
    frame_ids: &[String],
    at_ms: u64,
) -> Result<(), ExportError> {
    if frame_ids.is_empty() {
        return Ok(());
    }
    let _lock = crate::lock::InstanceLock::acquire(data_dir).map_err(|e| match e {
        crate::lock::LockError::AlreadyRunning => ExportError::DaemonRunning,
        crate::lock::LockError::Io(e) => ExportError::Lock(e),
    })?;
    {
        let conn = storage::open_read_only(data_dir).map_err(ExportError::Database)?;
        let mut known = conn
            .prepare("SELECT 1 FROM frame WHERE frame_id = ?1")
            .map_err(ExportError::Database)?;
        for id in frame_ids {
            let allowed = match project_id {
                Some(project) => project_frame(&conn, project, id),
                None => known.exists([id]),
            }
            .map_err(ExportError::Database)?;
            if traction_core::parse_frame_id(id).is_none() || !allowed {
                return Err(ExportError::UnknownFrame(id.clone()));
            }
        }
    }
    storage::redact_frames_stopped(data_dir, &redaction(data_dir, frame_ids, at_ms))
        .map_err(ExportError::Redact)
}

/// What a CLI run prints and exits with.
#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    pub stdout: String,
    pub code: u8,
}

const EXPORT_USAGE: &str = "usage: traction-daemon export-bundle --project <project_id> \
    --out <file.traction-bundle | file.traction-bundle.json> [--redact <frame_id>]... \
    [--data-dir <path>]\n  --redact <frame_id>  PERMANENTLY deletes that Frame's pixels and salt from \
    the Vault before exporting (it cannot be undone; the Frame Record stays). Needs the daemon \
    stopped.";
const VERIFY_USAGE: &str = "usage: traction-daemon verify <bundle> [--trusted-key <hex>]... \
    [--expect-tip <key_id>:<seq>:<entry_hash>]\n       traction-daemon verify --data-dir <path> \
    [--trusted-key <hex>]... [--expect-tip <key_id>:<seq>:<entry_hash>]";

fn text(arg: Option<OsString>, usage: &'static str) -> Result<String, String> {
    arg.and_then(|a| a.into_string().ok())
        .ok_or_else(|| usage.to_owned())
}

/// `export-bundle --project <id> --out <file> [--redact <frame_id>]...
/// [--data-dir <path>]`.
pub fn run_export(mut args: impl Iterator<Item = OsString>) -> Result<Outcome, String> {
    let (mut project, mut out, mut data_dir) = (None, None, None);
    let mut redact: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--project") => project = Some(text(args.next(), EXPORT_USAGE)?),
            Some("--redact") => {
                let id = text(args.next(), EXPORT_USAGE)?;
                if traction_core::parse_frame_id(&id).is_none() {
                    return Err(format!("--redact {id} is not a frame id"));
                }
                redact.push(id);
            }
            Some("--out") => out = Some(PathBuf::from(args.next().ok_or(EXPORT_USAGE)?)),
            Some("--data-dir") => data_dir = Some(PathBuf::from(args.next().ok_or(EXPORT_USAGE)?)),
            _ => return Err(EXPORT_USAGE.to_owned()),
        }
    }
    let (Some(project), Some(out)) = (project, out) else {
        return Err(EXPORT_USAGE.to_owned());
    };
    let data_dir = resolve_data_dir(data_dir)?;
    redact_selected_frames(&data_dir, Some(&project), &redact, now_ms())
        .map_err(|e| e.to_string())?;
    let summary = export_bundle(&data_dir, &project, &out, now_ms()).map_err(|e| e.to_string())?;
    let mut stdout = String::new();
    if !redact.is_empty() {
        stdout.push_str(&format!("redacted {} frame(s) permanently\n", redact.len()));
    }
    stdout.push_str(&format!(
        "exported {project} to {} (frames={} redacted_user={} expired={})\n",
        out.display(),
        summary.frame_count,
        summary.redacted_user,
        summary.expired
    ));
    Ok(Outcome { stdout, code: 0 })
}

fn resolve_data_dir(data_dir: Option<PathBuf>) -> Result<PathBuf, String> {
    match data_dir {
        Some(dir) => Ok(dir),
        None => crate::DaemonConfig::default_for_user()
            .map(|config| config.data_dir)
            .map_err(|e| e.to_string()),
    }
}

/// `verify <bundle> | --data-dir <path>` with optional pins.
pub fn run_verify(mut args: impl Iterator<Item = OsString>) -> Result<Outcome, String> {
    let (mut bundle, mut data_dir) = (None::<PathBuf>, None::<PathBuf>);
    let mut trusted: Vec<VerifyingKeyHex> = Vec::new();
    let mut expect_tip: Option<(KeyId, u64, String)> = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--data-dir") => data_dir = Some(PathBuf::from(args.next().ok_or(VERIFY_USAGE)?)),
            Some("--trusted-key") => {
                let key = text(args.next(), VERIFY_USAGE)?;
                trusted.push(
                    VerifyingKeyHex::parse(&key)
                        .map_err(|_| "--trusted-key is not a valid public key".to_owned())?,
                );
            }
            Some("--expect-tip") => {
                expect_tip = Some(parse_tip(&text(args.next(), VERIFY_USAGE)?)?);
            }
            Some(flag) if flag.starts_with("--") => return Err(VERIFY_USAGE.to_owned()),
            _ if bundle.is_none() => bundle = Some(PathBuf::from(arg)),
            _ => return Err(VERIFY_USAGE.to_owned()),
        }
    }
    let trusted_keys = (!trusted.is_empty()).then_some(trusted);
    match (bundle, data_dir) {
        (Some(path), None) => {
            let bytes =
                std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            Ok(verify_bundle_bytes(&bytes, trusted_keys, expect_tip))
        }
        (None, Some(dir)) => Ok(verify_data_dir(&dir, trusted_keys, expect_tip)?),
        _ => Err(VERIFY_USAGE.to_owned()),
    }
}

fn parse_tip(text: &str) -> Result<(KeyId, u64, String), String> {
    let bad = || "--expect-tip is <key_id>:<seq>:<entry_hash>".to_owned();
    // A key id itself holds a colon (`ed25519:<hex>`), so split from the right.
    let (rest, hash) = text.rsplit_once(':').ok_or_else(bad)?;
    let (key_id, seq) = rest.rsplit_once(':').ok_or_else(bad)?;
    let seq: u64 = seq.parse().map_err(|_| bad())?;
    let key_id: KeyId =
        serde_json::from_value(serde_json::Value::String(key_id.to_owned())).map_err(|_| bad())?;
    Ok((key_id, seq, hash.to_owned()))
}

fn verify_bundle_bytes(
    bytes: &[u8],
    trusted_keys: Option<Vec<VerifyingKeyHex>>,
    expect_tip: Option<(KeyId, u64, String)>,
) -> Outcome {
    let policy = BundlePolicy {
        trusted_keys,
        expected_tip: expect_tip,
        verified_at_ms: Some(now_ms()),
        limits: ArchiveLimits::default(),
    };
    let opened = match open_bundle(bytes, &policy.limits) {
        Ok(opened) => opened,
        Err(error) => return failure_line(error.code(), "-", None, ""),
    };
    match verify_opened(&opened, &policy) {
        Ok(report) => render_bundle_report(&report),
        Err(error) => {
            let links: Vec<(KeyId, u64)> = opened
                .bundle
                .chains
                .iter()
                .flat_map(|c| {
                    c.links
                        .iter()
                        .map(|l| (l.header.key_id.clone(), l.header.seq))
                })
                .collect();
            match &error {
                BundleError::Chain(error) => render_failure(error, &links),
                _ => {
                    let extra = error
                        .frame_id()
                        .map(|id| format!(" frame={id}"))
                        .unwrap_or_default();
                    failure_line(error.code(), "-", None, &extra)
                }
            }
        }
    }
}

fn verify_data_dir(
    data_dir: &Path,
    trusted_keys: Option<Vec<VerifyingKeyHex>>,
    expect_tip: Option<(KeyId, u64, String)>,
) -> Result<Outcome, String> {
    let policy = VerifyPolicy {
        trusted_keys,
        expected_tip: expect_tip
            .as_ref()
            .map(|(_, seq, hash)| (*seq, hash.clone())),
        ..VerifyPolicy::default()
    };
    match storage::verify_database_with(data_dir, &policy) {
        Ok((report, _)) => {
            if let (Some((key_id, seq, hash)), Some(last)) = (&expect_tip, report.chains.last())
                && (*key_id != last.key_id || *seq != last.tip.0 || *hash != last.tip.1)
            {
                let error = ChainError::TipMismatch {
                    expected_seq: *seq,
                    found_seq: last.tip.0,
                };
                return Ok(render_failure(&error, &[]));
            }
            Ok(render_report(&report))
        }
        Err((VerifyDatabaseError::Chain(error), stored)) => {
            let links: Vec<(KeyId, u64)> = stored
                .iter()
                .flat_map(|s| s.chains.iter().map(|c| &c.links))
                .flatten()
                .map(|l| (l.header.key_id.clone(), l.header.seq))
                .collect();
            Ok(render_failure(&error, &links))
        }
        Err((VerifyDatabaseError::Database(error), _)) => {
            Err(format!("cannot read the database: {error}"))
        }
    }
}

/// `OK ...`, the discontinuity warnings and the trust note; exit 0 for one
/// chain, 2 for more.
fn render_report(report: &ChainReport) -> Outcome {
    let mut out = String::new();
    let links: usize = report.chains.iter().map(|c| c.links).sum();
    let tip = report.chains.last().map_or_else(
        || "-".to_owned(),
        |c| format!("{}:{}:{}", c.key_id, c.tip.0, c.tip.1),
    );
    out.push_str(&format!(
        "OK chains={} links={links} tip={tip} pinned={} clock_regressions={} pending={} legacy={}\n",
        report.chains.len(),
        report.key_pinned,
        report.clock_regressions,
        report.pending_rows_after_tip,
        report.legacy_rows_before_genesis,
    ));
    for d in &report.key_discontinuities {
        out.push_str(&format!(
            "WARN key_discontinuity from={} to={} at_window={} linked={}\n",
            d.from_key_id, d.to_key_id, d.at_window_ms, d.linked
        ));
    }
    if !report.key_pinned {
        out.push_str(
            "NOTE keys are self-asserted by the input (trust on first use); \
             pass --trusted-key to pin the device's public key\n",
        );
    }
    Outcome {
        stdout: out,
        code: if report.chains.len() > 1 { 2 } else { 0 },
    }
}

/// [`render_report`] plus the Frame figures, computed from the entries.
fn render_bundle_report(report: &BundleReport) -> Outcome {
    let mut outcome = render_report(&report.chain);
    let f = &report.frames;
    outcome.stdout.push_str(&format!(
        "FRAMES schema={} count={} redacted_user={} redacted_user_pct={:.2} expired={} \
         expired_pct={:.2} files={}\n",
        report.bundle_schema,
        f.frame_count,
        f.redacted_user,
        f.redacted_user_pct(),
        f.expired,
        f.expired_pct(),
        if report.frame_files_checked {
            "checked"
        } else {
            "not_checked"
        },
    ));
    if f.expired_claims_too_young > 0 {
        outcome.stdout.push_str(&format!(
            "WARN expired_claim_too_young count={} (counted as user redactions)\n",
            f.expired_claims_too_young
        ));
    }
    if !report.frame_files_checked {
        outcome.stdout.push_str(
            "NOTE a bare JSON bundle carries no Frame files; verify the .traction-bundle \
             archive to check them\n",
        );
    }
    outcome
}

fn render_failure(error: &ChainError, links: &[(KeyId, u64)]) -> Outcome {
    let seq = error.seq();
    let key = error
        .key_id()
        .cloned()
        .or_else(|| {
            let seq = seq?;
            links
                .iter()
                .find(|(_, s)| *s == seq)
                .map(|(k, _)| k.clone())
        })
        .map_or_else(|| "-".to_owned(), |k| k.to_string());
    let extra = match error {
        ChainError::PayloadHashMismatch { part, .. } => match part {
            PayloadPart::Payload => " part=payload".to_owned(),
            PayloadPart::DeviceRows => " part=device_rows".to_owned(),
            PayloadPart::Project(id) => format!(" part=project:{id}"),
            PayloadPart::Frames => " part=frames".to_owned(),
        },
        ChainError::UnanchoredRow { window_start_ms } => format!(" window={window_start_ms}"),
        _ => String::new(),
    };
    failure_line(error.code(), &key, seq, &extra)
}

fn failure_line(code: &str, key: &str, seq: Option<u64>, extra: &str) -> Outcome {
    let seq = seq.map_or_else(|| "-".to_owned(), |s| s.to_string());
    Outcome {
        stdout: format!("FAIL {code} key={key} seq={seq}{extra}\n"),
        code: 1,
    }
}
