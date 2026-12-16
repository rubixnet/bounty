//! The reviewer read API under `/v1/review/` (spec 5b-1). Every route takes
//! the browser session ([`session_viewer`]); a device bearer token opens
//! nothing here.
//!
//! - `GET /submissions[?colour=&unreviewed=]`: one row per submitted bundle.
//! - `GET /submissions/{id}`: the audit report (Triage colour, reasons,
//!   ranked Anomaly Pins, flags).
//! - `GET /submissions/{id}/timeline[?from_ms=&to_ms=]`: a bounded page of
//!   the submission timeline and its full extent, with marks labelled `unsigned`.
//! - `GET /submissions/{id}/frames`: the Frame index stored at `complete`.
//! - `GET /submissions/{id}/frames/{frame_id}`: one Frame. The stored blob is
//!   checked against the accepted archive digest. The Frame hash and decode
//!   are checked before any pixels are served; a tampered or missing blob is `409`
//!   `frame_unverified` and never the image. Redacted and Expired Frames are
//!   badges.
//!
//! Evidence carries no paths, usernames, device IDs or raw text. The reviewer
//! Verdict log can include a reviewer note.

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use traction_core::{ArchiveLimits, frame_hash_hex, open_bundle};

use crate::app::AppState;
use crate::decision::{TriageInput, reasons};
use crate::error::ApiError;
use crate::export::{
    ExportRecord, JsonAuditExporter, ProjectDbExporter, StoredTriage, StoredVerdict, build_record,
};
use crate::flamegraph::{build_series, offline_sync_finding, ranked_pins, review_page};
use crate::github_api::SubmissionRepo;
use crate::review::{asset_response, session_viewer, write_viewer};
use crate::verdict::{VerdictKind, VerdictRequest, VerdictState, state_of, validate};
use crate::views::MAX_TIMELINE_SPAN_MS;

const MINUTE_MS: u64 = 60_000;
/// Largest timestamp representable by the browser timeline.
pub(crate) const MAX_REVIEW_TIMESTAMP_MS: u64 = 8_640_000_000_000_000;

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found")
}

/// Seconds claimed after the cross-device merge and per-minute wall-clock cap.
pub(crate) fn submitted_sec(input: &TriageInput) -> u64 {
    input
        .slots
        .iter()
        .map(|slot| {
            if slot.minute_evidence.is_empty() {
                return u64::from(slot.human_active_sec.max(slot.agent_compute_sec))
                    .min(u64::from(slot.minutes) * 60);
            }
            if slot.minute_evidence.iter().all(|m| m.claimed_sec.is_some()) {
                return slot
                    .minute_evidence
                    .iter()
                    .filter_map(|m| m.claimed_sec)
                    .map(|seconds| u64::from(seconds.min(60)))
                    .sum();
            }
            // Older audits did not preserve the per-minute merge. Each clock's
            // slot total fits inside their union, whose exact size is unavailable.
            let raw_cap: u64 = slot
                .minute_evidence
                .iter()
                .map(|m| u64::from(m.time_sec.min(60)))
                .sum();
            raw_cap.min(u64::from(slot.human_active_sec.max(slot.agent_compute_sec)))
        })
        .sum()
}

/// Default and hard maximum page size of the submissions list.
const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;

fn input_of(value: Value) -> Result<TriageInput, ApiError> {
    serde_json::from_value(value)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))
}

#[derive(Deserialize)]
pub struct ListQuery {
    colour: Option<String>,
    unreviewed: Option<bool>,
    limit: Option<i64>,
    offset: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct ListRow {
    bundle_id: String,
    project_id: String,
    completed_at_ms: Option<i64>,
    colour: String,
    reasons: Vec<String>,
    engine_id: String,
    failure: Option<String>,
    input: Value,
    pins: Value,
    project_name: Option<String>,
    /// The kind of the latest Verdict, if any.
    latest_verdict: Option<String>,
}

/// `GET /v1/review/submissions`.
pub async fn list(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    session_viewer(&state, &headers).await?;
    if let Some(colour) = &query.colour
        && !["green", "yellow", "red"].contains(&colour.as_str())
    {
        return Err(ApiError::unprocessable("bad_colour"));
    }
    let limit = query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let offset = query.offset.unwrap_or(0).max(0);
    let following = offset
        .checked_add(limit)
        .ok_or_else(|| ApiError::unprocessable("bad_offset"))?;
    let rows: Vec<ListRow> = sqlx::query_as(
        "SELECT b.id AS bundle_id, b.project_id, b.completed_at_ms, t.colour, t.reasons,
                t.engine_id, t.failure, t.input, a.pins,
                p.project_name,
                (SELECT v.kind FROM verdicts v WHERE v.bundle_id = b.id
                 ORDER BY v.id DESC LIMIT 1) AS latest_verdict
         FROM bundles b
         JOIN triage_decisions t ON t.bundle_id = b.id
         JOIN submission_audits a ON a.bundle_id = b.id
         LEFT JOIN projects p ON p.user_id = b.user_id AND p.project_id = b.project_id
         WHERE b.status = 'submitted' AND ($1::text IS NULL OR t.colour = $1)
           AND (NOT $4 OR NOT EXISTS (SELECT 1 FROM verdicts v WHERE v.bundle_id = b.id))
         ORDER BY b.completed_at_ms DESC, b.id
         LIMIT $2 OFFSET $3",
    )
    .bind(&query.colour)
    .bind(limit + 1)
    .bind(offset)
    .bind(query.unreviewed == Some(true))
    .fetch_all(&state.pool)
    .await?;
    let has_more = rows.len() as i64 > limit;
    let mut submissions = Vec::new();
    for row in rows.into_iter().take(limit as usize) {
        let verdict_state = state_of_kind(row.latest_verdict.as_deref());
        let input = input_of(row.input)?;
        submissions.push(json!({
            "bundle_id": row.bundle_id,
            "project_id": row.project_id,
            "project_name": row.project_name,
            "completed_at_ms": row.completed_at_ms,
            "colour": row.colour,
            "reasons": row.reasons,
            "engine_id": row.engine_id,
            "failure": row.failure,
            "submitted_sec": submitted_sec(&input),
            "pin_count": row.pins.as_array().map_or(0, Vec::len),
            "verdict_state": verdict_state.as_str(),
        }));
    }
    let next_offset = has_more.then_some(following);
    Ok(Json(
        json!({ "submissions": submissions, "limit": limit, "offset": offset, "next_offset": next_offset }),
    ))
}

#[derive(sqlx::FromRow)]
struct Submission {
    user_id: String,
    project_id: String,
    colour: String,
    reasons: Vec<String>,
    engine_id: String,
    rubric_version: String,
    failure: Option<String>,
    input: Value,
    pins: Value,
    flags: Value,
    completed_at_ms: Option<i64>,
    repo_identity: Option<sqlx::types::Json<SubmissionRepo>>,
}

async fn submission(state: &AppState, bundle_id: &str) -> Result<Submission, ApiError> {
    submission_from(&state.pool, bundle_id).await
}

async fn submission_from<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    bundle_id: &str,
) -> Result<Submission, ApiError> {
    let row: Option<Submission> = sqlx::query_as(
        "SELECT b.user_id, b.project_id, t.colour, t.reasons, t.engine_id, t.rubric_version,
                t.failure, t.input, a.pins, a.flags, b.completed_at_ms, b.repo_identity
         FROM bundles b
         JOIN triage_decisions t ON t.bundle_id = b.id
         JOIN submission_audits a ON a.bundle_id = b.id
         WHERE b.id = $1 AND b.status = 'submitted'",
    )
    .bind(bundle_id)
    .fetch_optional(executor)
    .await?;
    row.ok_or_else(not_found)
}

/// `GET /v1/review/submissions/{id}`.
pub async fn report(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(bundle_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    session_viewer(&state, &headers).await?;
    let s = submission(&state, &bundle_id).await?;
    let history = verdict_history(&state, &bundle_id).await?;
    report_json(&bundle_id, s, history).map(Json)
}

/// The state of a submission whose latest Verdict has kind `kind`.
fn state_of_kind(kind: Option<&str>) -> VerdictState {
    let log: Vec<(i64, VerdictKind)> = kind
        .and_then(VerdictKind::parse)
        .map(|k| (0, k))
        .into_iter()
        .collect();
    state_of(&log)
}

#[derive(sqlx::FromRow)]
struct VerdictRow {
    id: i64,
    kind: String,
    reasons: Vec<String>,
    approved_sec: Option<i64>,
    note: Option<String>,
    created_at_ms: i64,
    reviewer: String,
}

/// A submission's Verdict log, newest first (the first entry is the one in
/// force). Notes are for the reviewers and the Fraud Squad only; no export
/// path reads this.
async fn verdict_history(state: &AppState, bundle_id: &str) -> Result<Vec<VerdictRow>, ApiError> {
    Ok(sqlx::query_as(
        "SELECT v.id, v.kind, v.reasons, v.approved_sec, v.note, v.created_at_ms,
                u.display_name AS reviewer
         FROM verdicts v JOIN users u ON u.id = v.reviewer_user_id
         WHERE v.bundle_id = $1 ORDER BY v.id DESC",
    )
    .bind(bundle_id)
    .fetch_all(&state.pool)
    .await?)
}

fn history_json(rows: &[VerdictRow]) -> Vec<Value> {
    rows.iter()
        .map(|v| {
            json!({
                "id": v.id,
                "kind": v.kind,
                "reasons": v.reasons,
                "approved_sec": v.approved_sec,
                "note": v.note,
                "created_at_ms": v.created_at_ms,
                "reviewer": v.reviewer,
            })
        })
        .collect()
}

fn state_of_history(rows: &[VerdictRow]) -> VerdictState {
    let log: Vec<(i64, VerdictKind)> = rows
        .iter()
        .filter_map(|v| Some((v.id, VerdictKind::parse(&v.kind)?)))
        .collect();
    state_of(&log)
}

/// `GET /v1/review/submissions/{id}/verdicts`: the whole log, newest first.
pub async fn verdicts(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(bundle_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    session_viewer(&state, &headers).await?;
    let s = submission(&state, &bundle_id).await?;
    let submitted = submitted_sec(&input_of(s.input)?);
    let history = verdict_history(&state, &bundle_id).await?;
    Ok(Json(json!({
        "submitted_sec": submitted,
        "verdict_state": state_of_history(&history).as_str(),
        "verdicts": history_json(&history),
    })))
}

/// A reviewer cannot give a Verdict on a submission they made themselves.
fn is_self_review(submitter_user_id: &str, reviewer_user_id: &str) -> bool {
    submitter_user_id == reviewer_user_id
}

/// `POST /v1/review/submissions/{id}/verdicts`: appends one Verdict. Needs
/// the session, the CSRF token and a same-origin request; a reviewer cannot
/// Verdict their own submission. The log only ever grows.
pub async fn append_verdict(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(bundle_id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let viewer = write_viewer(&state, &headers).await?;
    let s = submission(&state, &bundle_id).await?;
    if is_self_review(&s.user_id, &viewer.user_id) {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "self_review"));
    }
    let request: VerdictRequest =
        serde_json::from_slice(&body).map_err(|_| ApiError::unprocessable("bad_verdict"))?;
    let submitted = submitted_sec(&input_of(s.input)?);
    let valid = validate(request, submitted, state.config.review.note_max_chars)
        .map_err(|e| ApiError::unprocessable(e.code()))?;
    let now = i64::try_from(state.now_ms()).unwrap_or(i64::MAX);
    let reasons: Vec<&str> = valid.reasons.iter().map(|r| r.as_str()).collect();
    let approved = valid
        .approved_sec
        .map(|a| i64::try_from(a).unwrap_or(i64::MAX));
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO verdicts
             (bundle_id, reviewer_user_id, kind, reasons, approved_sec, note, created_at_ms)
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
    )
    .bind(&bundle_id)
    .bind(&viewer.user_id)
    .bind(valid.kind.as_str())
    .bind(&reasons)
    .bind(approved)
    .bind(&valid.note)
    .bind(now)
    .fetch_one(&state.pool)
    .await?;
    run_exports(&state, &bundle_id).await;
    let history = verdict_history(&state, &bundle_id).await?;
    let mut response = Json(json!({
        "id": id,
        "verdict_state": state_of_history(&history).as_str(),
        "submitted_sec": submitted,
        "verdicts": history_json(&history),
    }))
    .into_response();
    *response.status_mut() = StatusCode::CREATED;
    Ok(response)
}

/// The export record of a submission: its stored Triage decision, latest
/// Verdict (without the reviewer note) and public repo URL.
async fn export_record(
    state: &AppState,
    conn: &mut PgConnection,
    bundle_id: &str,
) -> Result<ExportRecord, ApiError> {
    let s = submission_from(&mut *conn, bundle_id).await?;
    let latest: Option<(String, Vec<String>, Option<i64>, i64)> = sqlx::query_as(
        "SELECT kind, reasons, approved_sec, created_at_ms FROM verdicts
         WHERE bundle_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(bundle_id)
    .fetch_optional(conn)
    .await?;
    let repo_url = match s.repo_identity {
        Some(repo) => repo.public_url(state).await,
        None => None,
    };
    let input = input_of(s.input)?;
    Ok(build_record(
        bundle_id,
        &input,
        &StoredTriage {
            colour: &s.colour,
            reasons: &s.reasons,
            engine_id: &s.engine_id,
            rubric_version: &s.rubric_version,
        },
        latest
            .as_ref()
            .map(|(kind, reasons, approved, at)| StoredVerdict {
                kind,
                reasons,
                approved_sec: *approved,
                created_at_ms: *at,
            }),
        repo_url,
    ))
}

/// Runs the configured exporters for a submission whose latest Verdict is
/// `approve` or `deflate`. The Verdict is already stored, so a failure is
/// logged and never undoes it; running again is idempotent.
async fn run_exports(state: &AppState, bundle_id: &str) {
    let json = state.config.export.dir.as_ref().map(JsonAuditExporter::new);
    let airtable = state.unified_projects_db.as_deref();
    if json.is_none() && airtable.is_none() {
        return;
    }
    if let Err(error) = export_latest(state, bundle_id, json.as_ref(), airtable).await {
        eprintln!("traction-server: export record failed: {}", error.code);
    }
}

async fn export_latest(
    state: &AppState,
    bundle_id: &str,
    json: Option<&JsonAuditExporter>,
    airtable: Option<&crate::export::UnifiedProjectsDbExporter>,
) -> Result<(), ApiError> {
    // This lock covers both the latest-Verdict read and publication across
    // server processes. Commit the append before taking it so the read sees
    // all Verdicts already committed when the lock is acquired.
    let mut tx = state
        .pool
        .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 4817))")
        .bind(bundle_id)
        .execute(&mut *tx)
        .await?;
    let record = export_record(state, &mut tx, bundle_id).await?;

    if !record.exportable() {
        // A later `flag` supersedes an earlier approve/deflate: drop the file.
        if let Some(json) = json
            && let Err(error) = json.retract(bundle_id)
        {
            eprintln!("traction-server: {} retract failed: {error}", json.name());
        }
        // A remote project database is shared with humans: a `flag` never
        // deletes or edits an Airtable record already exported.
        if let Some(airtable) = airtable
            && record.verdict.is_some()
        {
            eprintln!(
                "traction-server: {}: a flag is not exported; any earlier record for a \
                 submission stays in place for a human to review",
                airtable.name()
            );
        }
        tx.commit().await?;
        return Ok(());
    }
    let mut exporters: Vec<&dyn ProjectDbExporter> = vec![];
    if let Some(json) = json {
        exporters.push(json);
    }
    if let Some(airtable) = airtable {
        exporters.push(airtable);
    }
    for exporter in exporters {
        if let Err(error) = exporter.export(&record).await {
            eprintln!(
                "traction-server: {} export failed: {error}",
                exporter.name()
            );
        }
    }
    tx.commit().await?;
    Ok(())
}

/// `GET /v1/review/submissions/{id}/export`: the JSON audit report, for any
/// submission (a `flag` shows here only), with a current visibility check on the submitted repository.
pub async fn export(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(bundle_id): Path<String>,
) -> Result<Response, ApiError> {
    session_viewer(&state, &headers).await?;
    let record = export_record(&state, &mut *state.pool.acquire().await?, &bundle_id).await?;
    let body = JsonAuditExporter::document(&record)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    let mut response = body.into_response();
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

fn report_json(
    bundle_id: &str,
    s: Submission,
    history: Vec<VerdictRow>,
) -> Result<Value, ApiError> {
    let input = input_of(s.input)?;
    Ok(json!({
        "bundle_id": bundle_id,
        "project_id": s.project_id,
        "completed_at_ms": s.completed_at_ms,
        "colour": s.colour,
        "reasons": s.reasons,
        "engine_id": s.engine_id,
        "rubric_version": s.rubric_version,
        "failure": s.failure,
        "submitted_sec": submitted_sec(&input),
        "pins": s.pins,
        "flags": s.flags,
        "verification": input.verification,
        "verdict_state": state_of_history(&history).as_str(),
        "verdicts": history_json(&history),
    }))
}

#[derive(Deserialize)]
pub struct TimelineQuery {
    from_ms: Option<u64>,
    to_ms: Option<u64>,
}

/// `GET /v1/review/submissions/{id}/timeline`.
pub async fn timeline(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(bundle_id): Path<String>,
    Query(range): Query<TimelineQuery>,
) -> Result<Json<Value>, ApiError> {
    session_viewer(&state, &headers).await?;
    let s = submission(&state, &bundle_id).await?;
    timeline_of(&state, &bundle_id, &s, range).await.map(Json)
}

fn page_bounds(extent: Option<(u64, u64)>, range: TimelineQuery) -> Result<(u64, u64), ApiError> {
    let bad_range = || ApiError::unprocessable("bad_range");
    if [range.from_ms, range.to_ms]
        .into_iter()
        .flatten()
        .any(|ms| ms > MAX_REVIEW_TIMESTAMP_MS)
        || matches!((range.from_ms, range.to_ms), (Some(from), Some(to)) if from >= to)
    {
        return Err(bad_range());
    }
    let Some((first, end)) = extent else {
        return Ok((0, 0));
    };
    let from = range
        .from_ms
        .map_or(first, |ms| ms / MINUTE_MS * MINUTE_MS)
        .clamp(first, end);
    let to = range.to_ms.unwrap_or(end).clamp(from, end);
    let page_end = from
        .checked_add(MAX_TIMELINE_SPAN_MS)
        .ok_or_else(bad_range)?;
    Ok((from, to.min(page_end)))
}

/// Pages the verified snapshot saved at completion. The full extent is
/// independent of this page and may include long gaps.
async fn timeline_of(
    state: &AppState,
    bundle_id: &str,
    submission: &Submission,
    range: TimelineQuery,
) -> Result<Value, ApiError> {
    let snapshot: Option<sqlx::types::Json<Vec<Value>>> =
        sqlx::query_scalar("SELECT timeline FROM submission_audits WHERE bundle_id = $1")
            .bind(bundle_id)
            .fetch_one(&state.pool)
            .await?;
    let available = snapshot.is_some();
    let rows = snapshot.map(|json| json.0).unwrap_or_default();
    let extent = rows.first().zip(rows.last()).and_then(|(first, last)| {
        Some((
            first["minute_start_ms"].as_u64()?,
            last["minute_start_ms"].as_u64()?.checked_add(MINUTE_MS)?,
        ))
    });
    let (from, to) = page_bounds(extent, range)?;
    let rows: Vec<Value> = rows
        .into_iter()
        .filter(|row| {
            row["minute_start_ms"]
                .as_u64()
                .is_some_and(|ts| (from..to).contains(&ts))
        })
        .collect();
    Ok(json!({
        "project_id": submission.project_id,
        "from_ms": from,
        "to_ms": to,
        "extent": extent.map(|(first, end)| json!({ "from_ms": first, "to_ms": end })),
        "timeline_available": available,
        "timeline_marks_integrity": "unsigned",
        "minutes": rows,
    }))
}

#[derive(sqlx::FromRow)]
struct FrameRow {
    frame_id: String,
    frame_hash: String,
    captured_at_ms: i64,
    trigger: String,
    state: String,
}

fn badge(state: &str) -> Option<&'static str> {
    match state {
        "redacted" => Some("REDACTED_BY_USER"),
        "expired" => Some("EXPIRED"),
        _ => None,
    }
}

/// `GET /v1/review/submissions/{id}/frames`.
pub async fn frames(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(bundle_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    session_viewer(&state, &headers).await?;
    submission(&state, &bundle_id).await?;
    let rows = frame_rows(&state, &bundle_id).await?;
    Ok(Json(json!({ "frames": frame_index(rows) })))
}

async fn frame_rows(state: &AppState, bundle_id: &str) -> Result<Vec<FrameRow>, ApiError> {
    Ok(sqlx::query_as(
        "SELECT frame_id, frame_hash, captured_at_ms, trigger, f.state
         FROM submission_frames f JOIN bundles b ON b.id = f.bundle_id
         WHERE f.bundle_id = $1 AND b.accepted_blob_sha256 IS NOT NULL
         ORDER BY captured_at_ms, frame_id",
    )
    .bind(bundle_id)
    .fetch_all(&state.pool)
    .await?)
}

fn frame_index(rows: Vec<FrameRow>) -> Vec<Value> {
    rows.into_iter()
        .map(|f| {
            json!({
                "frame_id": f.frame_id,
                "frame_hash": f.frame_hash,
                "captured_at_ms": f.captured_at_ms,
                "trigger": f.trigger,
                "badge": badge(&f.state),
                "state": f.state,
            })
        })
        .collect()
}

/// `GET /v1/review/submissions/{id}/view`: everything the flamegraph page
/// draws in one response: the report, the four tracks' per-minute series
/// with the Session Audit Strip, and the Frame index.
pub async fn view(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(bundle_id): Path<String>,
    Query(range): Query<TimelineQuery>,
) -> Result<Json<Value>, ApiError> {
    session_viewer(&state, &headers).await?;
    let s = submission(&state, &bundle_id).await?;
    let timeline = timeline_of(&state, &bundle_id, &s, range).await?;
    let rows = frame_rows(&state, &bundle_id).await?;
    let series = build_series(&timeline);
    let history = verdict_history(&state, &bundle_id).await?;
    let report = report_json(&bundle_id, s, history)?;
    Ok(Json(json!({
        "report": report,
        "series": series,
        "extent": timeline["extent"],
        "timeline_available": timeline["timeline_available"],
        "frames": frame_index(rows),
    })))
}

/// `GET /review/submissions/{id}`: the server-rendered review page. The
/// ranked Anomaly Pins are in the markup, so they are on screen on first
/// load with no script and no interaction.
pub async fn page(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(bundle_id): Path<String>,
) -> Result<Response, ApiError> {
    session_viewer(&state, &headers).await?;
    let s = submission(&state, &bundle_id).await?;
    let mut pins = ranked_pins(&s.pins);
    // Append informational context after the stored priorities. Older
    // evidence may lack the minutes needed to link it to the Flamegraph.
    if s.reasons
        .iter()
        .any(|reason| reason == reasons::OFFLINE_BUFFERED)
        && !pins
            .iter()
            .any(|pin| pin.reason_code == reasons::OFFLINE_BUFFERED)
        && let Ok(input) = input_of(s.input)
        && let Some(finding) = offline_sync_finding(&input)
    {
        pins.push(finding);
    }
    let html = review_page(
        &bundle_id,
        &s.colour,
        &s.reasons,
        &pins,
        state.config.review.note_max_chars,
    );
    Ok(asset_response(
        "text/html; charset=utf-8",
        html.into_response(),
    ))
}

fn unverified() -> Response {
    (
        StatusCode::CONFLICT,
        [(CACHE_CONTROL, "no-store")],
        Json(json!({ "state": "frame_unverified" })),
    )
        .into_response()
}

/// `GET /v1/review/submissions/{id}/frames/{frame_id}`.
pub async fn frame(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((bundle_id, frame_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    session_viewer(&state, &headers).await?;
    submission(&state, &bundle_id).await?;
    let row: Option<(String, String, String, Vec<u8>)> = sqlx::query_as(
        "SELECT f.frame_hash, f.state, b.blob_key, b.accepted_blob_sha256
         FROM submission_frames f JOIN bundles b ON b.id = f.bundle_id
         WHERE f.bundle_id = $1 AND f.frame_id = $2 AND b.accepted_blob_sha256 IS NOT NULL",
    )
    .bind(&bundle_id)
    .bind(&frame_id)
    .fetch_optional(&state.pool)
    .await?;
    let (wanted, frame_state, key, digest) = row.ok_or_else(not_found)?;
    if let Some(badge) = badge(&frame_state) {
        return Ok(Json(json!({ "state": badge })).into_response());
    }
    let Ok(Some(bytes)) = state.blobs.get(&key).await else {
        return Ok(unverified());
    };
    let limits = ArchiveLimits::for_blob_max(state.config.blob.max_bytes);
    let webp = tokio::task::spawn_blocking(move || {
        if Sha256::digest(&bytes).as_slice() != digest {
            return None;
        }
        let opened = open_bundle(&bytes, &limits).ok()?;
        let (webp, salt) = opened.frame_files(&frame_id)?;
        (frame_hash_hex(webp, salt) == wanted && crate::frame_static::decodes(webp))
            .then(|| webp.to_vec())
    })
    .await
    .ok()
    .flatten();
    let Some(webp) = webp else {
        return Ok(unverified());
    };
    let mut response = webp.into_response();
    let h = response.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static("image/webp"));
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision::{MinuteEvidence, Slot};

    #[test]
    fn a_reviewer_is_barred_only_from_their_own_submission() {
        assert!(is_self_review("u1", "u1"));
        assert!(!is_self_review("u1", "u2"));
        assert!(!is_self_review("u1", "U1"));
        assert!(!is_self_review("", "u1"));
    }

    fn input(slots: Vec<Slot>) -> TriageInput {
        TriageInput {
            submission_ref: "r".into(),
            verification: Default::default(),
            flags: Default::default(),
            slots,
            review: Default::default(),
            frame_timing: Default::default(),
            frame_static: Default::default(),
            frames: vec![],
        }
    }

    #[test]
    fn a_minute_of_overlapping_human_and_agent_time_claims_at_most_sixty_seconds() {
        let slot = Slot {
            minutes: 2,
            human_active_sec: 100,
            agent_compute_sec: 100,
            minute_evidence: vec![
                MinuteEvidence {
                    minute_start_ms: 0,
                    time_sec: 100,
                    claimed_sec: Some(60),
                    ..Default::default()
                },
                MinuteEvidence {
                    minute_start_ms: 60_000,
                    time_sec: 40,
                    claimed_sec: Some(25),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(submitted_sec(&input(vec![slot])), 60 + 25);
        let bare = Slot {
            minutes: 1,
            human_active_sec: 50,
            agent_compute_sec: 50,
            ..Default::default()
        };
        assert_eq!(submitted_sec(&input(vec![bare])), 50);
    }
}
