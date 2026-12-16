use super::*;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{Uri, header};
use axum::response::IntoResponse;
use axum::routing::{get, put};
use hyper_util::client::legacy::Client as ProxyClient;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::sync::Mutex;
use traction_core::sync::{BundleCompleteResponse, BundleStartRequest, BundleStartResponse};
use traction_core::{
    BundleChain, BundleInput, ChainLink, FrameEntry, FrameRecord, FrameTrigger, LinkPayload,
    ProjectWindowRows, RedactionReason, VAULT_RETENTION_MS, build_bundle, frame_hash_hex, frame_id,
    write_archive,
};

const WINDOWS: u64 = 30;
const FRAME_COUNT: usize = 45;
const MAX_BLOB: usize = 64 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Operation {
    method: String,
    object: String,
    status: u16,
    request_body_bytes: usize,
    response_body_bytes: usize,
}

#[derive(Clone)]
struct Relay {
    backend: Url,
    client: ProxyClient<HttpConnector, Body>,
    log: Arc<Mutex<std::fs::File>>,
}

pub(super) fn relay(backend: Url, path: &str) -> Result<Router, String> {
    let state = Relay {
        backend,
        client: ProxyClient::builder(TokioExecutor::new()).build_http(),
        log: Arc::new(Mutex::new(
            std::fs::File::create(path).map_err(|e| e.to_string())?,
        )),
    };
    Ok(Router::new()
        .route(
            &format!("/{BUCKET}/bundles/{{object}}"),
            get(forward).merge(put(forward)),
        )
        .with_state(state))
}

async fn forward(State(state): State<Relay>, req: Request) -> impl IntoResponse {
    let (mut parts, body) = req.into_parts();
    let path = parts.uri.path();
    let Some(object) = path
        .strip_prefix(&format!("/{BUCKET}/bundles/"))
        .and_then(|p| p.strip_suffix(".traction-bundle"))
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if object.len() != 32 || !object.bytes().all(|b| b.is_ascii_hexdigit()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let object = object.to_owned();
    let uri = format!(
        "{}{}",
        state.backend.as_str().trim_end_matches('/'),
        parts.uri.path_and_query().expect("origin form")
    );
    parts.uri = uri.parse::<Uri>().expect("validated loopback backend");
    parts.headers.remove(header::CONNECTION);
    let Ok(body) = to_bytes(body, MAX_BLOB).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let request_body_bytes = body.len();
    let method = parts.method.to_string();
    let Ok(reply) = state
        .client
        .request(Request::from_parts(parts, Body::from(body)))
        .await
    else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    let (mut parts, body) = reply.into_parts();
    let Ok(body) = to_bytes(Body::new(body), MAX_BLOB).await else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    let op = Operation {
        method,
        object,
        status: parts.status.as_u16(),
        request_body_bytes,
        response_body_bytes: body.len(),
    };
    if writeln!(state.log.lock().expect("operation log"), "{}", json!(op)).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    parts.headers.remove(header::CONNECTION);
    parts.headers.remove(header::TRANSFER_ENCODING);
    axum::response::Response::from_parts(parts, Body::from(body))
}

pub(super) fn load_frames(dir: &Path) -> Result<Arc<Vec<Vec<u8>>>, String> {
    (0..FRAME_COUNT)
        .map(|i| {
            std::fs::read(dir.join(format!("frame-{i:02}.webp")))
                .map_err(|e| format!("fixture frame {i}: {e}"))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Arc::new)
}

#[derive(Default, Serialize)]
struct FrameCounts {
    available: u64,
    redacted: u64,
    expired: u64,
    uploaded_webp_bytes: u64,
    omitted_redacted_source_webp_bytes: u64,
    omitted_expired_source_webp_bytes: u64,
}

struct Archive {
    bytes: Vec<u8>,
    counts: FrameCounts,
    heartbeat: HeartbeatRequest,
}

fn archive(
    scope: &str,
    device: u64,
    recent: u64,
    variant: u64,
    webps: &[Vec<u8>],
) -> Result<Archive, String> {
    let key = key_for(device, scope);
    let project = project_of(device);
    let exported_at_ms = now_ms();
    let old = (exported_at_ms - VAULT_RETENTION_MS - 24 * 60 * 60 * 1000) / WINDOW_MS * WINDOW_MS;
    let mut recent_heartbeat =
        heartbeat(&key, device, 0, recent, WINDOWS, SyncMode::OfflineBuffered);
    let mut counts = FrameCounts::default();
    let mut files = Vec::new();
    let mut entries = Vec::new();
    let mut links: Vec<ChainLink> = Vec::new();
    let mut buckets = Vec::new();
    let mut rollups = Vec::new();
    for window in 0..WINDOWS {
        let expired = variant == 2 && window < 6;
        let start = if expired {
            old + window * WINDOW_MS
        } else {
            recent + window * WINDOW_MS
        };
        let rows = heartbeat(&key, device, 0, start, 1, SyncMode::OfflineBuffered);
        let rows_for_seal =
            ProjectWindowRows::new(project.clone(), rows.work_buckets.clone(), vec![])
                .map_err(|e| e.to_string())?;
        let mut records = Vec::new();
        for offset in [30_000, 100_000]
            .into_iter()
            .take(if window % 2 == 0 { 2 } else { 1 })
        {
            let i = entries.len();
            let webp = &webps[i];
            let captured = start + offset;
            let salt = hash_secret(&format!("{scope}:frame:{device}:{i}"))[..16].to_vec();
            let record = FrameRecord {
                frame_id: frame_id(captured, 0).expect("valid time"),
                frame_hash: frame_hash_hex(webp, &salt),
                captured_at_ms: captured,
                trigger: FrameTrigger::Scheduled,
                scheduled_at_ms: Some(captured),
                nonce_id: None,
            };
            let reason = if expired {
                counts.expired += 1;
                counts.omitted_expired_source_webp_bytes += webp.len() as u64;
                Some(RedactionReason::Expired)
            } else if variant > 0 && i % 4 == 0 {
                counts.redacted += 1;
                counts.omitted_redacted_source_webp_bytes += webp.len() as u64;
                Some(RedactionReason::User)
            } else {
                counts.available += 1;
                counts.uploaded_webp_bytes += webp.len() as u64;
                files.push((record.frame_id.clone(), webp.clone(), salt));
                None
            };
            entries.push(FrameEntry {
                record: record.clone(),
                redacted: reason.is_some(),
                reason,
            });
            records.push(record);
        }
        let payload = LinkPayload::new(
            start,
            "traction-rules/1",
            rows.activity_rollups.first(),
            &[rows_for_seal],
            None,
        )
        .map_err(|e| e.to_string())?
        .with_frames(&records);
        links.push(
            key.seal(
                links.last().map(|l| &l.header),
                payload,
                start + WINDOW_MS + 10_000,
            )
            .map_err(|e| e.to_string())?,
        );
        buckets.extend(rows.work_buckets);
        rollups.extend(rows.activity_rollups);
    }
    if variant == 2 {
        recent_heartbeat.work_buckets.drain(..12);
        recent_heartbeat.activity_rollups.drain(..6);
        recent_heartbeat.timeline_marks.drain(..12);
    }
    let tip = links.last().expect("nonempty chain");
    recent_heartbeat.tip.seq = tip.header.seq;
    recent_heartbeat.tip.entry_hash = tip.entry_hash.clone();
    let bundle = build_bundle(
        &key,
        BundleInput {
            project_id: project,
            chains: vec![BundleChain {
                public_key: key.verifying_key().to_hex(),
                links,
            }],
            work_buckets: buckets,
            rollups,
            commits: vec![],
            frames: entries,
            exported_at_ms,
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(Archive {
        bytes: write_archive(&bundle.to_canonical_bytes(), &files),
        counts,
        heartbeat: recent_heartbeat,
    })
}

#[derive(Serialize)]
pub(super) struct Submitted {
    id: String,
    variant: u64,
    archive_bytes: u64,
    #[serde(skip)]
    sha256: Vec<u8>,
    frames: FrameCounts,
    elapsed_us: u64,
    api_request_body_bytes: u64,
    api_response_body_bytes: u64,
    upload_response_body_bytes: u64,
}

async fn submit(
    client: Client,
    scope: String,
    device: u64,
    recent: u64,
    variant: u64,
    webps: Arc<Vec<Vec<u8>>>,
) -> Result<Submitted, String> {
    let token = token_of(device, &scope);
    let archive =
        tokio::task::spawn_blocking(move || archive(&scope, device, recent, variant, &webps))
            .await
            .map_err(|e| e.to_string())??;
    let started = Instant::now();
    let (anchor, anchor_bytes) = client
        .ingest_reply(
            &token,
            serde_json::to_vec(&archive.heartbeat).map_err(|e| e.to_string())?,
        )
        .await?;
    let (result, anchor_reply_bytes): (traction_core::sync::HeartbeatResponse, _) =
        web::response(anchor, StatusCode::OK).await?;
    if !result.rejected.is_empty() {
        return Err("submission heartbeat rejected rows".into());
    }
    let size_bytes = archive.bytes.len() as u64;
    let body = serde_json::to_vec(&BundleStartRequest {
        project_id: project_of(device),
        size_bytes,
    })
    .map_err(|e| e.to_string())?;
    let api_request_body_bytes = anchor_bytes + body.len() as u64;
    let reply = client
        .request(Method::POST, "/v1/bundles")
        .bearer_auth(&token)
        .header("content-type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(http_error)?;
    let (start, start_bytes): (BundleStartResponse, _) =
        web::response(reply, StatusCode::OK).await?;
    let upload = Url::parse(&start.put_url).map_err(|_| "invalid upload URL")?;
    if upload.origin() != client.base.origin()
        || !upload.username().is_empty()
        || upload.password().is_some()
        || upload.fragment().is_some()
        || start.bundle_id.len() != 32
        || !start.bundle_id.bytes().all(|b| b.is_ascii_hexdigit())
        || !upload
            .path()
            .ends_with(&format!("/bundles/{}.traction-bundle", start.bundle_id))
    {
        return Err("upload target is outside the scoped public fixture origin".into());
    }
    let sha256 = Sha256::digest(&archive.bytes).to_vec();
    let uploaded = client
        .http
        .put(upload)
        .body(archive.bytes)
        .send()
        .await
        .map_err(http_error)?;
    if !uploaded.status().is_success() {
        return Err(format!("upload refused: {}", uploaded.status()));
    }
    let upload_response_body_bytes = uploaded.bytes().await.map_err(http_error)?.len() as u64;
    let res = client
        .request(
            Method::POST,
            &format!("/v1/bundles/{}/complete", start.bundle_id),
        )
        .bearer_auth(token)
        .send()
        .await
        .map_err(http_error)?;
    let (completed, complete_bytes): (BundleCompleteResponse, _) =
        web::response(res, StatusCode::OK).await?;
    if completed.status != "submitted" || completed.bundle_id != start.bundle_id {
        return Err("submission did not complete".into());
    }
    Ok(Submitted {
        id: start.bundle_id,
        variant,
        archive_bytes: size_bytes,
        sha256,
        frames: archive.counts,
        elapsed_us: started.elapsed().as_micros() as u64,
        api_request_body_bytes,
        api_response_body_bytes: start_bytes + anchor_reply_bytes + complete_bytes,
        upload_response_body_bytes,
    })
}

pub(super) async fn submit_mix(
    client: Client,
    scope: String,
    first: u64,
    recent: u64,
    frames: Arc<Vec<Vec<u8>>>,
    spacing_ms: u64,
) -> Vec<Result<Submitted, String>> {
    let mut tasks = Vec::new();
    // Sealed submitted work is earlier than the paced devices' fixture
    // timeline. Leave at least an hour before the current window.
    let recent = recent - WINDOWS * WINDOW_MS;
    for index in 0..SUBMISSIONS {
        let (client, scope, frames) = (client.clone(), scope.clone(), frames.clone());
        tasks.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(350 + index * spacing_ms)).await;
            submit(client, scope, first + index, recent, index % 3, frames).await
        }));
    }
    let mut out = Vec::new();
    for task in tasks {
        out.push(task.await.unwrap_or_else(|e| Err(e.to_string())));
    }
    out
}

pub(super) async fn verify(
    pool: &PgPool,
    results: Vec<Result<Submitted, String>>,
    log: Option<&Path>,
    object_dir: Option<&Path>,
) -> Result<Value, String> {
    let operations: Option<Vec<Operation>> = log
        .map(|path| {
            let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            text.lines()
                .map(|line| {
                    serde_json::from_str(line)
                        .map_err(|_| "invalid object operation log".to_owned())
                })
                .collect()
        })
        .transpose()?;
    let mut errors = Vec::new();
    let mut verified = Vec::new();
    let mut stored_objects = 0_u64;
    let mut stored_bytes = 0_u64;
    for (index, result) in results.into_iter().enumerate() {
        let entry = match result {
            Ok(entry) => entry,
            Err(error) => {
                errors.push(format!("submission {index}: {error}"));
                continue;
            }
        };
        let proof: Option<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT b.size_bytes, b.accepted_blob_sha256
             FROM bundles b JOIN triage_decisions t ON b.id=t.bundle_id
             JOIN submission_audits a ON b.id=a.bundle_id
             WHERE b.id=$1 AND b.status='submitted' AND t.failure IS NULL
                 AND b.accepted_blob_sha256 IS NOT NULL",
        )
        .bind(&entry.id)
        .fetch_optional(pool)
        .await
        .map_err(sql)?;
        let counts: BTreeMap<String, i64> = sqlx::query_as(
            "SELECT state, count(*) FROM submission_frames WHERE bundle_id=$1 GROUP BY state",
        )
        .bind(&entry.id)
        .fetch_all(pool)
        .await
        .map_err(sql)?
        .into_iter()
        .collect();
        let expected = [
            ("available", entry.frames.available),
            ("redacted", entry.frames.redacted),
            ("expired", entry.frames.expired),
        ];
        if proof != Some((entry.archive_bytes as i64, entry.sha256.clone()))
            || counts.values().sum::<i64>() != FRAME_COUNT as i64
            || expected
                .iter()
                .any(|(state, n)| counts.get(*state).copied().unwrap_or(0) != *n as i64)
        {
            errors.push(format!(
                "submission {index}: digest, verified audit or Frame index mismatch"
            ));
        }
        if let Some(dir) = object_dir {
            let path = dir.join(format!("bundles/{}.traction-bundle", entry.id));
            match std::fs::read(path) {
                Ok(bytes)
                    if bytes.len() as u64 == entry.archive_bytes
                        && Sha256::digest(&bytes).as_slice() == entry.sha256 =>
                {
                    stored_objects += 1;
                    stored_bytes += bytes.len() as u64;
                }
                _ => errors.push(format!("submission {index}: physical object mismatch")),
            }
        }
        if let Some(ops) = &operations {
            let matching: Vec<_> = ops.iter().filter(|op| op.object == entry.id).collect();
            if !matches!(matching.as_slice(), [put, get]
                if put.method == "PUT" && put.status == 200 && put.request_body_bytes as u64 == entry.archive_bytes
                && get.method == "GET" && get.status == 200 && get.response_body_bytes as u64 == entry.archive_bytes)
            {
                errors.push(format!("submission {index}: object operation mismatch"));
            }
        }
        verified.push(entry);
    }
    let operations = operations.map(|ops| {
        ops.into_iter()
            .filter(|op| verified.iter().any(|entry| entry.id == op.object))
            .collect::<Vec<_>>()
    });
    let counts = operations.as_ref().map(|ops| {
        let mut counts = BTreeMap::new();
        for op in ops {
            *counts.entry(op.method.as_str()).or_insert(0_u64) += 1;
        }
        counts
    });
    Ok(
        json!({ "pass": errors.is_empty() && verified.len() == SUBMISSIONS as usize,
        "errors": errors, "archives": verified, "object_count": object_dir.map(|_| stored_objects),
        "object_bytes": object_dir.map(|_| stored_bytes), "observed_s3_operations": operations, "object_operations_by_method": counts,
        "windows_per_archive": WINDOWS, "frame_slots_per_archive": FRAME_COUNT,
        "variant_order": ["all_available", "owner_redactions", "owner_redactions_and_expired"] }),
    )
}
