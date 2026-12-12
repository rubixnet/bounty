//! The submission path (spec S3a, Q3, Q14, Q15):
//!
//! 1. `POST /v1/bundles` returns `{bundle_id, put_url}` (presigned for the
//!    exact length, 15 minutes, 64 MB cap).
//! 2. The CLI `PUT`s the bundle to the blob store (for the local store, to
//!    `PUT /v1/blobs/{key}` on this server).
//! 3. `POST /v1/bundles/{id}/complete` verifies the bundle **deterministically
//!    first**, then asks the `DecisionEngine`:
//!    - only the `.traction-bundle` archive is accepted (Step 3c, choice D):
//!      it is unpacked in memory under `ArchiveLimits::for_blob_max([blob]
//!      max_bytes)` and the core verifier runs unchanged with the device's
//!      pinned keys (historical ones included), original `project_id`s kept,
//!      including every Frame check; its Frame figures (`frame_count`,
//!      `redacted_user_pct`, `expired_pct`) are stored with the summary;
//!    - every stored Anchor of the device must appear among the bundle's
//!      links with the same `entry_hash` (a cut tail or a rewrite is Red);
//!    - the bundle's rows must equal, as structs, the buckets synced live;
//!    - windows first anchored late carry `late_anchor` into the input;
//!    - scheduled Frames are rechecked against the Capture Nonces issued to
//!      the device ([`crate::frame_schedule`], `frame_timing_mismatch`);
//!    - the verified, unredacted WebP Frames of the Project's windows are
//!      sampled evenly up to `[jev] max_frames` into `TriageInput.frames`
//!      (never for a failed bundle; Jev never runs on Red).
//!
//!    Any deterministic failure is stored as **Red** before any engine runs
//!    and no engine can upgrade it. The submitter is told only `submitted`;
//!    reviewers read the stored decision.
//!
//! Rows are compared only below the newest Anchor's window, so a daemon that
//! sealed (but has not yet synced) newer windows between export and submit
//! is not mistaken for tampering; those links are reported as
//! `unanchored_tail_links` (Yellow) up to the configured submission limit.
//! A verified bundle over that limit stays pending and receives HTTP 409.
//! Rows older than `MAX_BACKLOG_AGE` were
//! terminally rejected at sync and are protected by the chain and Anchors
//! instead, so they are not compared either.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use traction_core::sync::codes::UNANCHORED_TAIL_TOO_LARGE;
use traction_core::sync::{
    BundleCompleteResponse, BundleStartRequest, BundleStartResponse, validate_project_id,
    validate_rollup, validate_work_bucket,
};
use traction_core::{
    ActivityRollup, ArchiveLimits, BundleContainer, BundlePolicy, FrameRecord, RedactionReason,
    TRACTION_RULES_1, VerifyingKeyHex, WorkBucket, expired_claim_too_young, open_bundle,
    verify_opened,
};

use crate::app::{AppState, Device, authenticate};
use crate::blob::BlobError;
use crate::decision::{
    AnchorFlags, FrameTiming, MinuteEvidence, ReviewContext, SLOT_MS, Slot, TriageInput,
    VerificationSummary, decide,
};
use crate::error::ApiError;
use crate::github_api::SubmissionRepo;
use crate::merge::{ShareRow, merge_rows};
use crate::store;
use crate::token::random_hex;

/// Pending (unexpired) upload URLs one device may hold at once.
pub const MAX_PENDING_BUNDLES: i64 = 10;

fn blob_key(bundle_id: &str) -> String {
    format!("bundles/{bundle_id}.traction-bundle")
}

/// `POST /v1/bundles`.
pub async fn start(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<BundleStartRequest>,
) -> Result<Json<BundleStartResponse>, ApiError> {
    let device = authenticate(&state, &headers).await?;
    validate_project_id(&request.project_id)
        .map_err(|_| ApiError::unprocessable("invalid_project_id"))?;
    // Submission Eligibility (ADR 0002): refused before anything is presigned.
    crate::github_api::ensure_submittable(&state, &device.user_id, &request.project_id).await?;
    let now_ms = state.now_ms();
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM bundles
         WHERE device_id = $1 AND status = 'pending' AND expires_at_ms > $2",
    )
    .bind(&device.id)
    .bind(i64::try_from(now_ms).unwrap_or(i64::MAX))
    .fetch_one(&state.pool)
    .await?;
    if pending >= MAX_PENDING_BUNDLES {
        return Err(ApiError::too_many(60));
    }
    let bundle_id = random_hex(16);
    let key = blob_key(&bundle_id);
    let target = state
        .blobs
        .presign_put(&key, request.size_bytes, now_ms)
        .map_err(|e| match e {
            BlobError::BadLength => ApiError::unprocessable("bad_length"),
            _ => ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "blob_store"),
        })?;
    sqlx::query(
        "INSERT INTO bundles (id, user_id, device_id, project_id, blob_key, size_bytes,
            created_at_ms, expires_at_ms)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
    )
    .bind(&bundle_id)
    .bind(&device.user_id)
    .bind(&device.id)
    .bind(&request.project_id)
    .bind(&key)
    .bind(i64::try_from(request.size_bytes).unwrap_or(i64::MAX))
    .bind(i64::try_from(now_ms).unwrap_or(i64::MAX))
    .bind(i64::try_from(target.expires_at_ms).unwrap_or(i64::MAX))
    .execute(&state.pool)
    .await?;
    Ok(Json(BundleStartResponse {
        bundle_id,
        put_url: target.url,
        expires_at_ms: target.expires_at_ms,
    }))
}

#[derive(Deserialize)]
pub struct LocalPutQuery {
    exp: u64,
    len: u64,
    sig: String,
}

/// `PUT /v1/blobs/{key}`: the local store's upload endpoint. The signature,
/// the expiry and the exact `Content-Length` are checked before any write.
pub async fn local_put(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
    Query(query): Query<LocalPutQuery>,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let local = state
        .blobs
        .as_local()
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "not_found"))?;
    local
        .accept_put(
            &key,
            query.exp,
            query.len,
            &query.sig,
            state.now_ms(),
            &body,
        )
        .map_err(|e| match e {
            BlobError::BadSignature | BlobError::BadKey => ApiError::unauthorized(),
            BlobError::Expired => ApiError::new(StatusCode::FORBIDDEN, "expired"),
            BlobError::BadLength | BlobError::LengthMismatch => {
                ApiError::new(StatusCode::BAD_REQUEST, "length_mismatch")
            }
            BlobError::Io(_) => ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "blob_store"),
        })?;
    Ok(StatusCode::OK)
}

/// `POST /v1/bundles/{id}/complete`.
pub async fn complete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(bundle_id): Path<String>,
) -> Result<Json<BundleCompleteResponse>, ApiError> {
    let device = authenticate(&state, &headers).await?;
    let row: Option<(String, String, String, i64)> = sqlx::query_as(
        "SELECT project_id, blob_key, status, size_bytes FROM bundles
         WHERE id = $1 AND device_id = $2",
    )
    .bind(&bundle_id)
    .bind(&device.id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((project_id, key, status, size)) = row else {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "not_found"));
    };
    let done = || {
        Json(BundleCompleteResponse {
            bundle_id: bundle_id.clone(),
            status: "submitted".into(),
        })
    };
    if status == "submitted" {
        return Ok(done());
    }
    // Submission Eligibility (ADR 0002): the repo may have gone private since
    // upload start. Always asked live; a refusal leaves the bundle `pending`.
    let repo =
        crate::github_api::ensure_submittable_live(&state, &device.user_id, &project_id).await?;
    let bytes = state
        .blobs
        .get(&key)
        .await
        .map_err(|_| ApiError::new(StatusCode::BAD_GATEWAY, "blob_store"))?
        .ok_or_else(|| ApiError::new(StatusCode::CONFLICT, "not_uploaded"))?;
    if i64::try_from(bytes.len()).ok() != Some(size) {
        return Err(ApiError::new(StatusCode::CONFLICT, "size_mismatch"));
    }

    let mut evidence = ReviewEvidence::default();
    let input = evaluate(&state, &device, &project_id, &repo, &bytes, &mut evidence).await?;
    let digest = input
        .verification
        .failure
        .is_none()
        .then(|| Sha256::digest(&bytes).to_vec());
    let triage = decide(state.engine.as_ref(), &input).await;
    let pins = crate::audit::build_pins(&input, &triage, &state.config.heuristic);
    let pins_json = serde_json::to_value(&pins)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    let input_json = serde_json::to_value(&input)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    let now_ms = i64::try_from(state.now_ms()).unwrap_or(i64::MAX);

    let mut tx = state.pool.begin().await?;
    let moved = sqlx::query(
        "UPDATE bundles SET status = 'submitted', completed_at_ms = $2,
                            accepted_blob_sha256 = $3, repo_identity = $4
         WHERE id = $1 AND status = 'pending'",
    )
    .bind(&bundle_id)
    .bind(now_ms)
    .bind(digest)
    .bind(sqlx::types::Json(&repo))
    .execute(&mut *tx)
    .await?;
    if moved.rows_affected() == 1 {
        sqlx::query(
            "INSERT INTO triage_decisions (bundle_id, colour, reasons, engine_id,
                rubric_version, failure, input, decided_at_ms)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
        )
        .bind(&bundle_id)
        .bind(triage.colour.as_str())
        .bind(&triage.reasons)
        .bind(&triage.engine_id)
        .bind(&triage.rubric_version)
        .bind(&input.verification.failure)
        .bind(input_json)
        .bind(now_ms)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO submission_audits (bundle_id, pins, flags, created_at_ms, timeline)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(&bundle_id)
        .bind(pins_json)
        .bind(json!({ "repo_visibility_changed": false }))
        .bind(now_ms)
        .bind(sqlx::types::Json(evidence.minutes))
        .execute(&mut *tx)
        .await?;
        // The Frame index of a verified bundle (a failed one lists none).
        for (record, frame_state) in evidence.frames {
            sqlx::query(
                "INSERT INTO submission_frames
                    (bundle_id, frame_id, frame_hash, captured_at_ms, trigger, state)
                 VALUES ($1,$2,$3,$4,$5,$6)",
            )
            .bind(&bundle_id)
            .bind(&record.frame_id)
            .bind(&record.frame_hash)
            .bind(to_i64(record.captured_at_ms))
            .bind(record.trigger.as_str())
            .bind(frame_state)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(done())
}

fn failed(code: &str, submission_ref: String) -> TriageInput {
    TriageInput {
        submission_ref,
        verification: VerificationSummary {
            failure: Some(code.to_owned()),
            ..VerificationSummary::default()
        },
        flags: AnchorFlags::default(),
        slots: Vec::new(),
        review: ReviewContext::Submitted,
        frame_timing: FrameTiming::default(),
        frame_static: Default::default(),
        // A failed bundle never sends a Frame anywhere.
        frames: Vec::new(),
    }
}

/// `take` items spread evenly over `items` (all of them when fewer).
pub fn sample_evenly<T>(items: Vec<T>, take: usize) -> Vec<T> {
    let len = items.len();
    if len <= take {
        return items;
    }
    let picks: std::collections::BTreeSet<usize> = (0..take).map(|i| i * len / take).collect();
    items
        .into_iter()
        .enumerate()
        .filter(|(i, _)| picks.contains(i))
        .map(|(_, item)| item)
        .collect()
}

fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn sat32(v: u64) -> u32 {
    u32::try_from(v).unwrap_or(u32::MAX)
}

/// Verifies the bundle against the stored Anchors and the live rows and
/// builds the anonymized [`TriageInput`]. A deterministic failure is a
/// `Some(failure)` in the input, never an `Err`.
#[derive(Default)]
struct ReviewEvidence {
    minutes: Vec<Value>,
    frames: Vec<(FrameRecord, &'static str)>,
}

async fn evaluate(
    state: &AppState,
    device: &Device,
    project_id: &str,
    repo: &SubmissionRepo,
    bytes: &[u8],
    evidence: &mut ReviewEvidence,
) -> Result<TriageInput, ApiError> {
    let submission_ref = random_hex(8);
    let width = TRACTION_RULES_1.activity_rollup_ms;

    // 1. The chain, the manifest and the rows' digests: unchanged core code,
    //    pinned to every key the device ever had.
    let key_texts: Vec<String> = sqlx::query_scalar(
        "SELECT public_key FROM device_keys WHERE device_id = $1 ORDER BY pinned_at, key_id",
    )
    .bind(&device.id)
    .fetch_all(&state.pool)
    .await?;
    let keys: Vec<VerifyingKeyHex> = key_texts
        .iter()
        .filter_map(|text| VerifyingKeyHex::parse(text).ok())
        .collect();
    let now_ms = state.now_ms();
    let policy = BundlePolicy {
        verified_at_ms: Some(now_ms),
        trusted_keys: Some(keys),
        expected_tip: None,
        limits: ArchiveLimits::for_blob_max(state.config.blob.max_bytes),
    };
    let opened = match open_bundle(bytes, &policy.limits) {
        Ok(opened) if opened.container == BundleContainer::Archive => opened,
        Ok(_) => {
            return Ok(failed(
                traction_core::BundleError::Malformed.code(),
                submission_ref,
            ));
        }
        Err(error) => return Ok(failed(error.code(), submission_ref)),
    };
    let report = match verify_opened(&opened, &policy) {
        Ok(report) => report,
        Err(error) => return Ok(failed(error.code(), submission_ref)),
    };
    let bundle = &opened.bundle;
    if bundle.manifest.body.project_id != project_id {
        return Ok(failed("project_mismatch", submission_ref));
    }

    let buckets = &bundle.project_rows.work_buckets;
    let rollups = &bundle.device_rows.activity_rollups;
    // These checks also apply to signed rows outside live sync's comparison range.
    if buckets.iter().any(|b| {
        b.minute_start_ms >= crate::review_api::MAX_REVIEW_TIMESTAMP_MS
            || validate_work_bucket(b).is_err()
    }) || rollups.iter().any(|r| validate_rollup(r).is_err())
    {
        return Ok(failed("invalid_bundle_rows", submission_ref));
    }

    // Anchors and live rows come from the same snapshot of heartbeat writes.
    let mut snapshot = state
        .pool
        .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await?;
    // 2. Every stored Anchor must be a link of the bundle.
    let anchors: Vec<(String, i64, String, i64)> = sqlx::query_as(
        "SELECT key_id, seq, entry_hash, window_start_ms FROM anchors WHERE device_id = $1",
    )
    .bind(&device.id)
    .fetch_all(&mut *snapshot)
    .await?;
    if anchors.is_empty() {
        return Ok(failed("no_anchors", submission_ref));
    }
    let links: HashMap<_, _> = bundle
        .chains
        .iter()
        .flat_map(|chain| &chain.links)
        .map(|link| ((link.header.key_id.as_str(), link.header.seq), link))
        .collect();
    let mut boundary: u64 = 0;
    for (key_id, seq, entry_hash, window) in &anchors {
        let found = links.get(&(key_id.as_str(), u64::try_from(*seq).unwrap_or(u64::MAX)));
        match found {
            None => return Ok(failed("anchor_missing", submission_ref)),
            Some(link)
                if link.entry_hash != *entry_hash
                    || Some(link.header.window_start_ms) != u64::try_from(*window).ok() =>
            {
                return Ok(failed("anchor_mismatch", submission_ref));
            }
            Some(link) => boundary = boundary.max(link.header.window_start_ms + width),
        }
    }

    // 3. The bundle's rows equal the rows synced live (as structs).
    let cutoff = now_ms.saturating_sub(state.config.anchor_policy.max_backlog_age_ms());
    let comparable = |minute: u64| minute >= cutoff && minute < boundary;
    let live_buckets: Vec<WorkBucket> = store::fetch_buckets(&mut snapshot, &device.id)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?
        .into_iter()
        .filter(|b| b.project_id == project_id)
        .collect();
    let live_rollups: Vec<ActivityRollup> =
        store::fetch_rollups(&mut snapshot, &device.id)
            .await
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    snapshot.commit().await?;
    let key_of = |b: &WorkBucket| (b.minute_start_ms, b.ruleset_id.clone());
    let mut bundle_buckets: Vec<WorkBucket> = bundle
        .project_rows
        .work_buckets
        .iter()
        .filter(|b| comparable(b.minute_start_ms))
        .cloned()
        .collect();
    bundle_buckets.sort_by_key(key_of);
    let mut live_compared: Vec<WorkBucket> = live_buckets
        .iter()
        .filter(|b| comparable(b.minute_start_ms))
        .cloned()
        .collect();
    live_compared.sort_by_key(key_of);
    let mut bundle_rollups: Vec<ActivityRollup> = bundle
        .device_rows
        .activity_rollups
        .iter()
        .filter(|r| comparable(r.window_start_ms))
        .cloned()
        .collect();
    bundle_rollups.sort_by_key(|r| (r.window_start_ms, r.ruleset_id.clone()));
    let mut live_rollups_compared: Vec<ActivityRollup> = live_rollups
        .into_iter()
        .filter(|r| comparable(r.window_start_ms))
        .collect();
    live_rollups_compared.sort_by_key(|r| (r.window_start_ms, r.ruleset_id.clone()));
    if bundle_buckets != live_compared || bundle_rollups != live_rollups_compared {
        return Ok(failed("rows_mismatch", submission_ref));
    }

    let unanchored_tail_links = links
        .values()
        .filter(|link| link.header.window_start_ms >= boundary)
        .count();
    if unanchored_tail_links > state.config.anchor_policy.max_unanchored_tail_windows {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            UNANCHORED_TAIL_TOO_LARGE,
        ));
    }

    // Timing and overlap are evaluated only for signed minutes in this submission.
    let minutes: Vec<i64> = buckets.iter().map(|b| to_i64(b.minute_start_ms)).collect();
    let live_timing: HashMap<(i64, String), (bool, bool)> =
        sqlx::query_as::<_, (i64, String, bool, bool)>(
            "SELECT minute_start_ms, ruleset_id, late_anchor, offline_buffered
         FROM work_buckets WHERE device_id = $1 AND project_id = $2 AND minute_start_ms = ANY($3)",
        )
        .bind(&device.id)
        .bind(project_id)
        .bind(&minutes)
        .fetch_all(&state.pool)
        .await?
        .into_iter()
        .map(|(minute, ruleset, late, offline)| ((minute, ruleset), (late, offline)))
        .collect();
    let timing: HashMap<u64, (bool, bool)> = buckets
        .iter()
        .filter_map(|bucket| {
            let key = (to_i64(bucket.minute_start_ms), bucket.ruleset_id.clone());
            live_timing
                .get(&key)
                .map(|&flags| (bucket.minute_start_ms, flags))
        })
        .collect();
    let mut windows: BTreeMap<u64, (bool, bool)> = BTreeMap::new();
    for (&minute, &(late, offline)) in &timing {
        let window = windows.entry(minute / width).or_default();
        window.0 |= late;
        window.1 |= offline;
    }
    let mut flags = AnchorFlags {
        unanchored_tail_links: sat32(unanchored_tail_links as u64),
        ..AnchorFlags::default()
    };
    for (late, offline) in windows.into_values() {
        if offline {
            flags.offline_buffered_windows += 1;
        } else {
            flags.realtime_windows += 1;
            flags.late_anchor_windows += u32::from(late);
        }
    }
    flags.clock_skew = sqlx::query_scalar("SELECT clock_skew FROM devices WHERE id = $1")
        .bind(&device.id)
        .fetch_one(&state.pool)
        .await?;

    flags.self_built = crate::provenance::is_self_built(&state.pool, &device.id).await?;

    let mut shares: Vec<ShareRow> = sqlx::query_as(
        "SELECT device_id, project_id, minute_start_ms, human_active_sec::bigint,
                struggle_credit_sec::bigint
         FROM work_buckets
         WHERE user_id = $1 AND minute_start_ms = ANY($2)
               AND NOT (device_id = $3 AND project_id = $4)",
    )
    .bind(&device.user_id)
    .bind(&minutes)
    .bind(&device.id)
    .bind(project_id)
    .fetch_all(&state.pool)
    .await?;
    // Include submitted rows even before sync or after the live backlog cutoff.
    shares.extend(buckets.iter().map(|b| {
        (
            device.id.clone(),
            project_id.to_owned(),
            to_i64(b.minute_start_ms),
            i64::from(b.human_active_sec),
            i64::from(b.struggle_credit_sec),
        )
    }));
    let merged = merge_rows(&shares);

    let marks: HashMap<i64, Value> = sqlx::query_as::<_, (i64, Value)>(
        "SELECT minute_start_ms, jsonb_build_object(
             'integrity', 'unsigned', 'mutations_manual', mutations_manual,
             'mutations_harness', mutations_harness, 'turns_started', turns_started,
             'tool_failures', tool_failures, 'harnesses', harnesses)
         FROM timeline_marks
         WHERE device_id = $1 AND project_id = $2 AND minute_start_ms = ANY($3)",
    )
    .bind(&device.id)
    .bind(project_id)
    .bind(&minutes)
    .fetch_all(&state.pool)
    .await?
    .into_iter()
    .collect();

    let commits: HashMap<i64, Value> = sqlx::query_as::<_, (i64, Value)>(
        "SELECT c.committed_at_ms / 60000 * 60000,
                jsonb_agg(jsonb_build_object('oid', c.oid, 'authored_at_ms', c.authored_at_ms,
                    'committed_at_ms', c.committed_at_ms, 'author_match', c.author_match)
                    ORDER BY c.committed_at_ms, c.oid)
         FROM project_commits c JOIN linked_repos r USING (user_id, project_id)
         WHERE c.user_id = $1 AND c.project_id = $2 AND r.github_repo_id = $3
           AND c.committed_at_ms / 60000 * 60000 = ANY($4)
         GROUP BY 1",
    )
    .bind(&device.user_id)
    .bind(&repo.project_id)
    .bind(repo.id)
    .bind(&minutes)
    .fetch_all(&state.pool)
    .await?
    .into_iter()
    .collect();
    let rollups_by_window: HashMap<u64, &ActivityRollup> =
        rollups.iter().map(|r| (r.window_start_ms, r)).collect();
    let mut project_rollup_windows = std::collections::BTreeSet::new();

    let mut slots: BTreeMap<u64, Slot> = BTreeMap::new();
    let slot_of = |ms: u64| ms / SLOT_MS * SLOT_MS;
    for b in buckets {
        let minute = to_i64(b.minute_start_ms);
        let share = merged.get(&(device.id.clone(), project_id.to_owned(), minute));
        let human = share.map_or(b.human_active_sec, |m| m.human_active_sec);
        let credit = share.map_or(b.struggle_credit_sec, |m| m.struggle_credit_sec);
        let overlap = b.human_active_sec > 0 && share.is_some_and(|m| m.multi_device_overlap);
        flags.active_minutes += u32::from(b.human_active_sec > 0);
        flags.multi_device_overlap_minutes += u32::from(overlap);
        let (late, offline) = timing.get(&b.minute_start_ms).copied().unwrap_or_default();
        let window = b.minute_start_ms / width * width;
        project_rollup_windows.insert(window);
        let mut timeline_flags = Vec::new();
        for (set, code) in [
            (overlap, "multi_device_overlap"),
            (late, "late_anchor"),
            (offline, "offline_buffered"),
        ] {
            if set {
                timeline_flags.push(code);
            }
        }
        let mut bucket = json!(b);
        bucket["human_active_sec_stored"] = json!(b.human_active_sec);
        bucket["human_active_sec"] = json!(human);
        bucket["struggle_credit_sec"] = json!(credit);
        bucket["axis_friction"] = json!(b.struggle_axes.friction);
        evidence.minutes.push(json!({
            "minute_start_ms": minute,
            "flags": timeline_flags,
            "work_buckets": [bucket],
            "activity_rollups": rollups_by_window.get(&window).into_iter().collect::<Vec<_>>(),
            "timeline_marks": marks.get(&minute).into_iter().collect::<Vec<_>>(),
            "commits": commits.get(&minute).cloned().unwrap_or_else(|| json!([])),
        }));

        let start = slot_of(b.minute_start_ms);
        let slot = slots.entry(start).or_insert_with(|| Slot {
            slot_start_ms: start,
            ..Slot::default()
        });
        slot.minutes += 1;
        slot.human_active_sec += human;
        slot.agent_compute_sec += b.agent_compute_sec;
        slot.struggle_credit_sec += credit;
        if b.injected_hid_detected {
            slot.injected_human_active_sec += human;
        }
        if b.tier_limited {
            slot.tier_limited_minutes += 1;
        }
        slot.commits_human = slot.commits_human.saturating_add(b.commits_human);
        slot.commits_agent = slot.commits_agent.saturating_add(b.commits_agent);
        // Signed evidence only: absent (`traction-rules/1`) stays absent.
        slot.minute_evidence.push(MinuteEvidence {
            minute_start_ms: b.minute_start_ms,
            time_sec: b.human_active_sec + b.agent_compute_sec,
            claimed_sec: Some((human + b.agent_compute_sec).min(60)),
            change_count: b.file_mutations.map(|f| {
                f.saturating_add(b.commits_human)
                    .saturating_add(b.commits_agent)
            }),
            agent_cloud_sec: b.agent_cloud_sec,
            offline_buffered: offline,
            injected_hid: b.injected_hid_detected,
        });
    }
    for window in project_rollup_windows {
        if let Some(r) = rollups_by_window.get(&window)
            && let Some(slot) = slots.get_mut(&slot_of(r.window_start_ms))
        {
            slot.rollup_windows += 1;
            slot.switch_rate_milli_sum += u64::from(r.switch_rate_milli);
        }
    }

    // 7. Frames: the schedule recheck over every verified record, and the
    //    verified unredacted pixels of this Project's windows for Jev.
    let project_windows: std::collections::BTreeSet<u64> = bundle
        .chains
        .iter()
        .flat_map(|chain| &chain.links)
        .filter(|link| link.payload.discloses_frames_to(project_id))
        .map(|link| link.header.window_start_ms)
        .collect();
    let project_frames = || {
        bundle
            .frames
            .iter()
            .filter(|f| project_windows.contains(&f.record.window_start_ms()))
    };
    let records: Vec<&FrameRecord> = project_frames().map(|f| &f.record).collect();
    let frame_timing = crate::frame_schedule::check_device(
        &state.pool,
        &device.id,
        &records,
        state.config.anchor_policy.capture_timing_tolerance_ms,
        state.config.anchor_policy.max_clock_skew_ms,
    )
    .await?;
    let mut timeline: Vec<(&FrameRecord, &[u8])> = project_frames()
        .filter(|f| !f.redacted)
        .filter_map(|f| {
            opened
                .frame_files(&f.record.frame_id)
                .map(|(webp, _)| (&f.record, webp))
        })
        .collect();
    timeline.sort_by_key(|(r, _)| (r.captured_at_ms, r.frame_id.clone()));
    let frames: Vec<Vec<u8>> = sample_evenly(timeline, state.config.jev.max_frames)
        .into_iter()
        .map(|(_, webp)| webp.to_vec())
        .collect();

    // The static and duplicate Frame check: verified, unredacted Frames in
    // memory, sampled evenly up to `static_frame_max_checked` and bounded by a
    // decoded-pixel budget; only the counts survive. Decoding runs off the
    // async executor.
    let candidates: Vec<(&str, &[u8])> = project_frames()
        .filter(|f| !f.redacted)
        .filter_map(|f| {
            opened
                .frame_files(&f.record.frame_id)
                .map(|(webp, _)| (f.record.frame_hash.as_str(), webp))
        })
        .collect();
    let owned: Vec<(String, Vec<u8>)> = sample_evenly(
        candidates,
        state.config.heuristic.static_frame_max_checked as usize,
    )
    .into_iter()
    .map(|(hash, webp)| (hash.to_owned(), webp.to_vec()))
    .collect();
    let (max_stddev, budget) = (
        state.config.heuristic.static_frame_max_luma_stddev,
        state.config.heuristic.static_frame_pixel_budget,
    );
    let sampled = owned.len();
    let frame_static = frame_check_or_unavailable(
        tokio::task::spawn_blocking(move || {
            let to_check: Vec<crate::frame_static::VerifiedFrame<'_>> = owned
                .iter()
                .map(|(hash, webp)| crate::frame_static::VerifiedFrame {
                    frame_hash: hash,
                    webp,
                })
                .collect();
            crate::frame_static::check(&to_check, max_stddev, budget)
        })
        .await,
        sampled,
    );

    evidence
        .minutes
        .sort_by_key(|m| m["minute_start_ms"].as_i64());
    let exported_at_ms = bundle.manifest.body.exported_at_ms;
    evidence.frames.extend(project_frames().filter_map(|entry| {
        let frame_state = match entry.reason {
            Some(RedactionReason::OutOfScope) => return None,
            Some(RedactionReason::User) => "redacted",
            Some(RedactionReason::Expired)
                if expired_claim_too_young(
                    entry.record.captured_at_ms,
                    exported_at_ms,
                    policy.verified_at_ms,
                ) =>
            {
                "redacted"
            }
            Some(RedactionReason::Expired) => "expired",
            None => "available",
        };
        Some((entry.record.clone(), frame_state))
    }));
    let chain = &report.chain;
    Ok(TriageInput {
        submission_ref,
        verification: VerificationSummary {
            failure: None,
            chains: sat32(chain.chains.len() as u64),
            links: sat32(chain.chains.iter().map(|c| c.links as u64).sum()),
            key_pinned: chain.key_pinned,
            key_discontinuities: sat32(chain.key_discontinuities.len() as u64),
            clock_regressions: sat32(chain.clock_regressions as u64),
            frame_count: sat32(report.frames.frame_count as u64),
            redacted_user_pct: report.frames.redacted_user_pct(),
            expired_pct: report.frames.expired_pct(),
            expired_claims_too_young: sat32(report.frames.expired_claims_too_young as u64),
        },
        flags,
        slots: slots.into_values().collect(),
        review: ReviewContext::Submitted,
        frame_timing,
        frame_static,
        frames,
    })
}

/// The static Frame check is an optional signal: when its blocking task
/// panics or is cancelled the submission is still decided, without that
/// signal. The loss is logged with a reason code and shows to the reviewer as
/// every sampled Frame `skipped` (the same "check was truncated" mark as an
/// over-budget Frame), never as a clean result.
fn frame_check_or_unavailable(
    joined: Result<crate::decision::FrameStatic, tokio::task::JoinError>,
    sampled_frames: usize,
) -> crate::decision::FrameStatic {
    joined.unwrap_or_else(|error| {
        eprintln!(
            "traction-server: static frame check unavailable: reason=frame_check_task_failed panic={}",
            error.is_panic()
        );
        crate::decision::FrameStatic {
            skipped_frames: sat32(sampled_frames as u64),
            check_failed: true,
            ..Default::default()
        }
    })
}

/// The blob keys of every bundle of `user_id` (for `DELETE /v1/me`).
pub async fn blob_keys_of_user(
    pool: &sqlx::PgPool,
    user_id: &str,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT blob_key FROM bundles WHERE user_id = $1")
        .bind(user_id)
        .fetch_all(pool)
        .await
}

#[cfg(test)]
mod frame_check_tests {
    use super::*;

    #[tokio::test]
    async fn a_panicking_frame_check_degrades_to_unavailable_with_every_frame_skipped() {
        let joined = tokio::task::spawn_blocking(|| -> crate::decision::FrameStatic {
            panic!("decoder bug")
        })
        .await;
        assert!(joined.is_err());
        let out = frame_check_or_unavailable(joined, 7);
        assert_eq!(out.skipped_frames, 7);
        assert_eq!(out.checked_frames, 0);
        assert_eq!(out.static_frames, 0);
        assert!(out.check_failed, "the failure is explicit, not inferred");
    }

    #[tokio::test]
    async fn a_finished_frame_check_passes_through_untouched() {
        let done = crate::decision::FrameStatic {
            checked_frames: 4,
            uniform_frames: 1,
            duplicate_frames: 0,
            static_frames: 1,
            skipped_frames: 2,
            undecodable_frames: 0,
            check_failed: false,
        };
        let joined = tokio::task::spawn_blocking(move || done).await;
        assert_eq!(frame_check_or_unavailable(joined, 6), done);
    }
}
