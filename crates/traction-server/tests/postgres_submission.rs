//! Seam: the submission path against a real server and Postgres 17 (Linux
//! CI; set `TRACTION_TEST_DATABASE_URL` to run locally). A red-team suite:
//! every tamper goes through the real endpoints (`POST /v1/bundles`, a `PUT`
//! to the presigned URL, `POST /v1/bundles/{id}/complete`) with bundles built
//! by the real `traction-core` chain and verified by the unchanged
//! `verify_bundle`. The stored decision is what each test reads.

mod common;
#[path = "common/typesafe.rs"]
mod typesafe;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use common::github::{self as gh, FakeGithub};
use common::*;
use serde_json::Value;
use traction_core::archive::{ArchiveFile, compress, header, tar, zstd_rle_bomb};
use traction_core::sync::{
    BundleCompleteResponse, BundleStartRequest, BundleStartResponse, ChainTip, HeartbeatRequest,
    ProjectMeta, SyncMode,
};
use traction_core::{
    ActivityRollup, AuditBundle, BundleChain, BundleInput, ChainLink, DeviceSigningKey, FrameEntry,
    FrameRecord, FrameTrigger, LinkPayload, ProjectWindowRows, RedactionReason, Supersedes,
    VAULT_RETENTION_MS, WorkBucket, build_bundle, first_slot_after, frame_hash_hex, frame_id,
    next_slot, write_archive,
};
use traction_server::config::Config;
use traction_server::decision::{
    BoxFuture, DecisionEngine, EngineError, Triage, TriageColour, TriageInput,
};

const T0: u64 = 1_800_000_000_000;
const WINDOW: u64 = 120_000;
const RULESET: &str = "traction-rules/1";

fn user_clock(ms: Arc<AtomicU64>) -> traction_server::app::Clock {
    Arc::new(move || ms.load(Ordering::SeqCst) * 1000)
}

struct Rig {
    server: TestServer,
    now: Arc<AtomicU64>,
    /// The recorded GitHub the server's eligibility re-check talks to.
    fake: FakeGithub,
    _blobs: tempfile::TempDir,
    _app_key: tempfile::TempDir,
}

async fn rig_with(url: &str, engine: Option<Arc<dyn DecisionEngine>>) -> Rig {
    rig_configured(url, engine, |_| {}).await
}

async fn rig_configured(
    url: &str,
    engine: Option<Arc<dyn DecisionEngine>>,
    configure: impl FnOnce(&mut Config),
) -> Rig {
    let now = Arc::new(AtomicU64::new(T0));
    let blobs = tempfile::tempdir().unwrap();
    let mut config = config_trusting_ci();
    // The dev user who pairs the devices is also a listed reviewer.
    config.roles.reviewers = vec![config.auth.dev_sub.clone()];
    config.blob.local_dir = blobs.path().to_string_lossy().into_owned();
    let fake = gh::start().await;
    let app_key = tempfile::tempdir().unwrap();
    let key_path = app_key.path().join("app.pem");
    std::fs::write(&key_path, gh::APP_KEY_PEM).unwrap();
    config.github.api_base_url = fake.base.clone();
    config.github.app_id = gh::APP_ID.into();
    config.github.private_key_file = Some(key_path.to_string_lossy().into_owned());
    configure(&mut config);
    let server = start_with_engine(url, config, Some(user_clock(Arc::clone(&now))), engine).await;
    Rig {
        server,
        now,
        fake,
        _blobs: blobs,
        _app_key: app_key,
    }
}

async fn rig(url: &str) -> Rig {
    rig_with(url, None).await
}

/// A real sealed chain of `n` windows for one Project.
struct Chain {
    key: DeviceSigningKey,
    links: Vec<ChainLink>,
    buckets: Vec<Vec<WorkBucket>>,
    rollups: Vec<ActivityRollup>,
}

fn seal_chain(key: DeviceSigningKey, n: u64, buckets_of: impl Fn(u64) -> Vec<WorkBucket>) -> Chain {
    seal_chain_framed(key, n, buckets_of, &[])
}

/// [`seal_chain`] with Frame Records sealed into each window's
/// `frame_digest`.
fn seal_chain_framed(
    key: DeviceSigningKey,
    n: u64,
    buckets_of: impl Fn(u64) -> Vec<WorkBucket>,
    frames: &[FrameRecord],
) -> Chain {
    seal_windows(
        key,
        (0..n).map(|i| T0 + i * WINDOW),
        buckets_of,
        frames,
        None,
    )
}

fn seal_windows(
    key: DeviceSigningKey,
    starts: impl IntoIterator<Item = u64>,
    buckets_of: impl Fn(u64) -> Vec<WorkBucket>,
    frames: &[FrameRecord],
    mut supersedes: Option<Supersedes>,
) -> Chain {
    let mut links: Vec<ChainLink> = Vec::new();
    let mut all_buckets = Vec::new();
    let mut rollups = Vec::new();
    for start in starts {
        let buckets = buckets_of(start);
        let rollup = rollup(start);
        let mut by_project = std::collections::BTreeMap::<_, Vec<_>>::new();
        for bucket in &buckets {
            by_project
                .entry(bucket.project_id.clone())
                .or_default()
                .push(bucket.clone());
        }
        let rows: Vec<_> = by_project
            .into_iter()
            .map(|(id, buckets)| ProjectWindowRows::new(id, buckets, vec![]).unwrap())
            .collect();
        let payload =
            LinkPayload::new(start, RULESET, Some(&rollup), &rows, supersedes.take()).unwrap();
        let in_window: Vec<FrameRecord> = frames
            .iter()
            .filter(|f| f.captured_at_ms / WINDOW * WINDOW == start)
            .cloned()
            .collect();
        let payload = payload.with_frames(&in_window);
        let link = key
            .seal(
                links.last().map(|l| &l.header),
                payload,
                start + WINDOW + 10_000,
            )
            .unwrap();
        links.push(link);
        all_buckets.push(buckets);
        rollups.push(rollup);
    }
    Chain {
        key,
        links,
        buckets: all_buckets,
        rollups,
    }
}

fn honest_buckets(start: u64) -> Vec<WorkBucket> {
    vec![bucket(start, 40), bucket(start + 60_000, 30)]
}

fn heartbeat_for(
    chain: &Chain,
    i: usize,
    buckets: Vec<WorkBucket>,
    mode: SyncMode,
    sent_at_ms: u64,
) -> HeartbeatRequest {
    let link = &chain.links[i];
    HeartbeatRequest {
        tip: ChainTip {
            key_id: chain.key.key_id(),
            seq: link.header.seq,
            entry_hash: link.entry_hash.clone(),
            window_start_ms: link.header.window_start_ms,
        },
        sync_mode: mode,
        sent_at_ms,
        work_buckets: buckets,
        activity_rollups: vec![chain.rollups[i].clone()],
        projects: vec![ProjectMeta {
            project_id: PROJECT.into(),
            project_name: "demo".into(),
            project_root_path: "/home/u/demo".into(),
            project_home_relative_path: Some("~/demo".into()),
            os_username: "u".into(),
        }],
        timeline_marks: vec![],
        build: None,
    }
}

impl Rig {
    /// Anchors windows `which` of `chain`, each `lag_ms` after its window
    /// ended, with the device clock off by `clock_offset_ms` (`sent_at` is
    /// the device's idea of the time).
    async fn anchor(
        &self,
        token: &str,
        chain: &Chain,
        which: impl IntoIterator<Item = usize>,
        lag_ms: u64,
        clock_offset_ms: i64,
    ) {
        for i in which {
            let received = chain.links[i].header.window_start_ms + WINDOW + lag_ms;
            self.now.store(received, Ordering::SeqCst);
            let sent = u64::try_from(i64::try_from(received).unwrap() + clock_offset_ms).unwrap();
            let reply = send_heartbeat(
                &self.server,
                token,
                &heartbeat_for(chain, i, chain.buckets[i].clone(), SyncMode::Realtime, sent),
            )
            .await;
            assert_eq!(reply.status, 200, "{}", reply.body);
        }
    }

    /// The rig clock moves forward as windows are anchored; a real linked
    /// Project is re-checked on use, so re-stamp the stored check as fresh.
    async fn refresh_link_check(&self) {
        sqlx::query("UPDATE linked_repos SET checked_at_ms = $1")
            .bind(i64::try_from(self.server.state.now_ms()).unwrap())
            .execute(&self.server.pool)
            .await
            .unwrap();
    }

    async fn paired(&self, seed: u8) -> (DeviceSigningKey, String, String) {
        let key = device_key(seed);
        let (token, device_id) =
            pair_with_build(&self.server, &key, None, Some(build_statement(&ci_key()))).await;
        link_public_repo(&self.server, &device_id).await;
        (key, token, device_id)
    }
}

/// Submission Eligibility (ADR 0002) needs the Project linked to a public
/// repo: the `linked_repos` row the link call stores (that call is tested in
/// `postgres_ecosystem.rs` against a recorded GitHub), freshly checked.
async fn link_public_repo(server: &TestServer, device_id: &str) {
    sqlx::query(
        "INSERT INTO linked_repos (user_id, project_id, github_repo_id, full_name,
                                   installation_id, linked_at_ms, repo_private, checked_at_ms)
         SELECT user_id, $2, 1296269, 'octocat/Hello-World', 4242, $3, FALSE, $3
         FROM devices WHERE id = $1
         ON CONFLICT DO NOTHING",
    )
    .bind(device_id)
    .bind(PROJECT)
    .bind(i64::try_from(server.state.now_ms()).unwrap())
    .execute(&server.pool)
    .await
    .unwrap();
}

fn bundle_bytes(chain: &Chain, upto: usize, buckets: Option<Vec<WorkBucket>>) -> Vec<u8> {
    let work_buckets = buckets.unwrap_or_else(|| chain.buckets[..upto].concat());
    let bundle = build_bundle(
        &chain.key,
        BundleInput {
            project_id: PROJECT.into(),
            chains: vec![BundleChain {
                public_key: chain.key.verifying_key().to_hex(),
                links: chain.links[..upto].to_vec(),
            }],
            work_buckets,
            commits: vec![],
            rollups: chain.rollups[..upto].to_vec(),
            frames: vec![],
            exported_at_ms: T0,
        },
    )
    .unwrap();
    // The server accepts only the archive (Step 3c, choice D).
    write_archive(&bundle.to_canonical_bytes(), &[])
}

async fn put(url: String, body: Vec<u8>) -> Reply {
    tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        reply(agent.put(&url).send(&body[..]).unwrap())
    })
    .await
    .unwrap()
}

async fn start_bundle(rig: &Rig, token: &str, size: u64) -> Reply {
    post_json(
        format!("{}/v1/bundles", rig.server.base),
        Some(token.to_owned()),
        serde_json::to_string(&BundleStartRequest {
            project_id: PROJECT.into(),
            size_bytes: size,
        })
        .unwrap(),
    )
    .await
}

async fn complete(rig: &Rig, token: &str, id: &str) -> Reply {
    http(
        "POST",
        format!("{}/v1/bundles/{id}/complete", rig.server.base),
        Some(token.to_owned()),
        vec![],
        None,
    )
    .await
}

/// The whole upload flow; returns the bundle id.
async fn submit(rig: &Rig, token: &str, bytes: &[u8]) -> String {
    rig.refresh_link_check().await;
    let started = start_bundle(rig, token, bytes.len() as u64).await;
    assert_eq!(started.status, 200, "{}", started.body);
    let started: BundleStartResponse = serde_json::from_str(&started.body).unwrap();
    let uploaded = put(started.put_url.clone(), bytes.to_vec()).await;
    assert_eq!(uploaded.status, 200, "{}", uploaded.body);
    let done = complete(rig, token, &started.bundle_id).await;
    assert_eq!(done.status, 200, "{}", done.body);
    let done: BundleCompleteResponse = serde_json::from_str(&done.body).unwrap();
    assert_eq!(done.status, "submitted");
    // The submitter is not told the colour.
    assert!(!done.bundle_id.is_empty());
    started.bundle_id
}

struct Decision {
    colour: String,
    reasons: Vec<String>,
    engine_id: String,
    failure: Option<String>,
    input: Value,
}

async fn decision(rig: &Rig, bundle_id: &str) -> Decision {
    let (colour, reasons, engine_id, failure, input): (
        String,
        Vec<String>,
        String,
        Option<String>,
        Value,
    ) = sqlx::query_as(
        "SELECT colour, reasons, engine_id, failure, input FROM triage_decisions
         WHERE bundle_id = $1",
    )
    .bind(bundle_id)
    .fetch_one(&rig.server.pool)
    .await
    .expect("a stored decision");
    Decision {
        colour,
        reasons,
        engine_id,
        failure,
        input,
    }
}

#[tokio::test]
async fn an_honest_bundle_verifies_and_is_green_from_the_heuristic_engine() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 4, honest_buckets);
    rig.anchor(&token, &chain, 0..4, 30_000, 0).await;

    let id = submit(&rig, &token, &bundle_bytes(&chain, 4, None)).await;
    let d = decision(&rig, &id).await;
    assert_eq!(
        (d.colour.as_str(), d.engine_id.as_str(), d.failure),
        ("green", "heuristic", None),
        "{:?}",
        d.reasons
    );
    assert!(d.reasons.is_empty(), "{:?}", d.reasons);
}

#[tokio::test]
async fn the_triage_input_holds_no_user_path_username_or_project_name() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 4, honest_buckets);
    rig.anchor(&token, &chain, 0..4, 30_000, 0).await;
    let id = submit(&rig, &token, &bundle_bytes(&chain, 4, None)).await;
    let d = decision(&rig, &id).await;
    let text = d.input.to_string();
    let user_id: String = sqlx::query_scalar("SELECT id FROM users")
        .fetch_one(&rig.server.pool)
        .await
        .unwrap();
    for forbidden in [
        user_id.as_str(),
        PROJECT,
        "demo",
        "/home/u",
        "~/demo",
        "dev-user",
        "Dev User",
        "test laptop",
    ] {
        assert!(!text.contains(forbidden), "{forbidden} in {text}");
    }
    // It does hold the aggregates the engine needs.
    assert!(d.input["slots"].as_array().is_some_and(|s| !s.is_empty()));
}

#[tokio::test]
async fn a_backdated_tip_is_late_anchor_red_when_common_and_yellow_when_rare() {
    let Some(url) = database_url() else { return };
    // Every window anchored 25 minutes late (the limit is 20) in realtime mode.
    let rig_a = rig(&url).await;
    let (key, token, _) = rig_a.paired(1).await;
    let chain = seal_chain(key, 4, honest_buckets);
    rig_a.anchor(&token, &chain, 0..4, 25 * 60_000, 0).await;
    let id = submit(&rig_a, &token, &bundle_bytes(&chain, 4, None)).await;
    let d = decision(&rig_a, &id).await;
    assert_eq!(d.colour, "red", "{:?}", d.reasons);
    assert!(d.reasons.contains(&"late_anchor".to_owned()));
    assert_eq!(d.engine_id, "heuristic");

    // One late window in 40 (2.5%, under the 5% Red share) is Yellow.
    let rig_b = rig(&url).await;
    let (key, token, _) = rig_b.paired(1).await;
    let chain = seal_chain(key, 40, honest_buckets);
    rig_b.anchor(&token, &chain, 0..39, 30_000, 0).await;
    rig_b.anchor(&token, &chain, 39..40, 25 * 60_000, 0).await;
    let id = submit(&rig_b, &token, &bundle_bytes(&chain, 40, None)).await;
    let d = decision(&rig_b, &id).await;
    assert_eq!(d.colour, "yellow", "{:?}", d.reasons);
    assert_eq!(d.reasons, ["late_anchor"]);
}

#[tokio::test]
async fn a_cut_tail_is_red_because_an_anchor_is_missing_from_the_bundle() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 8, honest_buckets);
    rig.anchor(&token, &chain, [0, 7], 30_000, 0).await;
    // Six windows follow the first Anchor, but the newest Anchor is missing.
    let id = submit(&rig, &token, &bundle_bytes(&chain, 7, None)).await;
    let d = decision(&rig, &id).await;
    assert_eq!(d.colour, "red");
    assert_eq!(d.failure.as_deref(), Some("anchor_missing"));
    assert_eq!(d.engine_id, "deterministic");
}

#[tokio::test]
async fn rows_that_differ_from_the_live_sync_are_red() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 7, honest_buckets);
    // The live heartbeat claims more human time than the first sealed window.
    let mut inflated = chain.buckets[0].clone();
    inflated[0].human_active_sec = 58;
    let received = T0 + WINDOW + 30_000;
    rig.now.store(received, Ordering::SeqCst);
    let reply = send_heartbeat(
        &rig.server,
        &token,
        &heartbeat_for(&chain, 0, inflated, SyncMode::Realtime, received),
    )
    .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let id = submit(&rig, &token, &bundle_bytes(&chain, 7, None)).await;
    let d = decision(&rig, &id).await;
    assert_eq!(d.colour, "red");
    assert_eq!(d.failure.as_deref(), Some("rows_mismatch"));
}

#[tokio::test]
async fn a_rewritten_chain_with_the_same_key_fails_against_the_stored_anchors() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let honest = seal_chain(key, 7, honest_buckets);
    rig.anchor(&token, &honest, 0..1, 30_000, 0).await;
    // The device owner re-seals a whole chain with inflated rows: internally
    // consistent and validly signed, so verify_bundle passes, but the
    // entry_hashes the server anchored live are gone.
    let rewritten = seal_chain(device_key(1), 7, |start| {
        vec![bucket(start, 60), bucket(start + 60_000, 60)]
    });
    let id = submit(&rig, &token, &bundle_bytes(&rewritten, 7, None)).await;
    let d = decision(&rig, &id).await;
    assert_eq!(d.colour, "red");
    assert_eq!(d.failure.as_deref(), Some("anchor_mismatch"));
}

#[tokio::test]
async fn a_changed_frame_digest_is_red() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let mut chain = seal_chain(key, 4, honest_buckets);
    rig.anchor(&token, &chain, 0..4, 30_000, 0).await;
    // Tamper with one link's frame_digest after it was sealed and anchored.
    chain.links[1].payload.frame_digest = "1".repeat(64);
    let id = submit(&rig, &token, &bundle_bytes(&chain, 4, None)).await;
    let d = decision(&rig, &id).await;
    assert_eq!(d.colour, "red");
    assert_eq!(d.engine_id, "deterministic");
    assert!(d.failure.is_some(), "a verification failure code is stored");
}

#[tokio::test]
async fn an_altered_signed_row_takes_precedence_over_an_over_limit_tail() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 7, honest_buckets);
    rig.anchor(&token, &chain, 0..1, 30_000, 0).await;
    let mut altered = chain.buckets.concat();
    altered.last_mut().unwrap().human_active_sec += 1;
    let id = submit(&rig, &token, &bundle_bytes(&chain, 7, Some(altered))).await;
    let d = decision(&rig, &id).await;
    assert_eq!(d.colour, "red");
    assert_eq!(d.failure.as_deref(), Some("payload_hash_mismatch"));
}

#[tokio::test]
async fn two_device_clock_skew_is_yellow_with_clock_skew_and_multi_device_overlap() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    // Device A's clock runs 5 minutes ahead; device B (the same user) works
    // in the same minutes with a correct clock.
    let (key_a, token_a, _) = rig.paired(1).await;
    let (key_b, token_b, _) = rig.paired(2).await;
    let chain_a = seal_chain(key_a, 4, honest_buckets);
    let chain_b = seal_chain(key_b, 4, honest_buckets);
    rig.anchor(&token_b, &chain_b, 0..4, 30_000, 0).await;
    rig.anchor(&token_a, &chain_a, 0..4, 40_000, 5 * 60_000)
        .await;
    let id = submit(&rig, &token_a, &bundle_bytes(&chain_a, 4, None)).await;
    let d = decision(&rig, &id).await;
    assert_eq!(d.colour, "yellow", "{:?} {:?}", d.reasons, d.failure);
    assert_eq!(d.reasons, ["clock_skew", "multi_device_overlap"]);
}

struct Always(TriageColour);

impl DecisionEngine for Always {
    fn engine_id(&self) -> &'static str {
        "always"
    }
    fn triage<'a>(&'a self, _: &'a TriageInput) -> BoxFuture<'a, Result<Triage, EngineError>> {
        let colour = self.0;
        Box::pin(async move {
            Ok(Triage {
                colour,
                reasons: vec![],
                jev_severities: Default::default(),
                engine_id: "always".into(),
                rubric_version: "t".into(),
            })
        })
    }
}

#[tokio::test]
async fn a_deterministic_failure_stays_red_whatever_the_engine_returns() {
    let Some(url) = database_url() else { return };
    let rig = rig_with(&url, Some(Arc::new(Always(TriageColour::Green)))).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 4, honest_buckets);
    rig.anchor(&token, &chain, 0..4, 30_000, 0).await;

    // The engine says Green about an honest bundle and the engine is recorded.
    let honest = submit(&rig, &token, &bundle_bytes(&chain, 4, None)).await;
    let d = decision(&rig, &honest).await;
    assert_eq!(
        (d.colour.as_str(), d.engine_id.as_str()),
        ("green", "always")
    );

    // But a cut tail is Red, decided before (and without) the engine.
    let cut = submit(&rig, &token, &bundle_bytes(&chain, 2, None)).await;
    let d = decision(&rig, &cut).await;
    assert_eq!(
        (d.colour.as_str(), d.engine_id.as_str()),
        ("red", "deterministic")
    );
}

#[tokio::test]
async fn garbage_and_foreign_bundles_are_red_not_errors() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 2, honest_buckets);
    rig.anchor(&token, &chain, 0..2, 30_000, 0).await;
    let id = submit(&rig, &token, b"{\"not\":\"a bundle\"}").await;
    let d = decision(&rig, &id).await;
    assert_eq!(d.colour, "red");
    assert_eq!(d.failure.as_deref(), Some("malformed_bundle"));

    // A bundle signed by a key the device never pinned.
    let stranger = seal_chain(device_key(9), 2, honest_buckets);
    let id = submit(&rig, &token, &bundle_bytes(&stranger, 2, None)).await;
    let d = decision(&rig, &id).await;
    assert_eq!(d.colour, "red");
    assert!(d.failure.is_some());
}

#[tokio::test]
async fn a_device_with_no_anchors_cannot_be_checked_and_is_red() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 7, honest_buckets);
    let id = submit(&rig, &token, &bundle_bytes(&chain, 7, None)).await;
    let d = decision(&rig, &id).await;
    assert_eq!(d.colour, "red");
    assert_eq!(d.failure.as_deref(), Some("no_anchors"));
}

#[tokio::test]
async fn default_tail_limit_counts_zero_one_five_and_six_windows() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 7, honest_buckets);
    rig.anchor(&token, &chain, 0..1, 30_000, 0).await;
    for tail in [0, 1, 5] {
        let id = submit(&rig, &token, &bundle_bytes(&chain, tail + 1, None)).await;
        let d = decision(&rig, &id).await;
        assert_eq!(d.failure, None);
        assert_eq!(d.input["flags"]["unanchored_tail_links"], tail);
        let pins = audit(&rig, &id).await.pins;
        let tail_pin = pins
            .iter()
            .find(|pin| pin["reason_code"] == "unanchored_tail");
        if tail == 0 {
            assert_eq!(d.colour, "green");
            assert!(d.reasons.is_empty());
            assert!(tail_pin.is_none());
        } else {
            assert_eq!(d.colour, "yellow");
            assert_eq!(d.reasons, ["unanchored_tail"]);
            let pin = tail_pin.expect("the reviewer sees the tail finding");
            assert_eq!(pin["severity"], "yellow");
            assert_eq!(pin["magnitude"], tail);
        }
    }

    let id = upload(&rig, &token, &bundle_bytes(&chain, 7, None)).await;
    assert_tail_refused(&rig, &token, &id).await;

    anchor_offline(&rig, &token, &chain, 1..7).await;
    let fresh = submit(&rig, &token, &bundle_bytes(&chain, 7, None)).await;
    let d = decision(&rig, &fresh).await;
    assert_eq!(d.failure, None);
    assert_eq!(d.input["flags"]["unanchored_tail_links"], 0);
    assert_eq!(bundle_status(&rig, &id).await, "pending");
}

async fn assert_tail_refused(rig: &Rig, token: &str, id: &str) {
    for _ in 0..2 {
        let reply = complete(rig, token, id).await;
        assert_eq!(reply.status, 409, "{}", reply.body);
        assert_eq!(
            serde_json::from_str::<Value>(&reply.body).unwrap(),
            serde_json::json!({"error": "unanchored_tail_too_large"})
        );
    }
    let stored: (String, bool, bool, bool) = sqlx::query_as(
        "SELECT status, completed_at_ms IS NULL AND accepted_blob_sha256 IS NULL
                        AND repo_identity IS NULL,
                EXISTS(SELECT 1 FROM triage_decisions WHERE bundle_id = $1),
                EXISTS(SELECT 1 FROM submission_audits WHERE bundle_id = $1)
         FROM bundles WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&rig.server.pool)
    .await
    .unwrap();
    assert_eq!(stored, ("pending".into(), true, false, false));
}

#[tokio::test]
async fn a_configured_cap_counts_sparse_windows_across_projects_and_successor_chains() {
    let Some(url) = database_url() else { return };
    let rig = rig_configured(&url, None, |config| {
        config.anchor_policy.max_unanchored_tail_windows =
            Config::parse("[anchor_policy]\nmax_unanchored_tail_windows = 2")
                .unwrap()
                .anchor_policy
                .max_unanchored_tail_windows;
    })
    .await;
    let (key, token, device_id) = rig.paired(1).await;
    let first = seal_windows(key, [T0, T0 + 4 * WINDOW], honest_buckets, &[], None);
    rig.anchor(&token, &first, 0..1, 30_000, 0).await;
    let next_key = device_key(2);
    let (token, same_device) = pair_with_build(
        &rig.server,
        &next_key,
        Some(first.key.key_id().as_str().into()),
        Some(build_statement(&ci_key())),
    )
    .await;
    assert_eq!(same_device, device_id);
    let tip = first.links.last().unwrap();
    let second = seal_windows(
        next_key,
        [T0 + 8 * WINDOW, T0 + 12 * WINDOW],
        |start| {
            let other = WorkBucket {
                project_id: format!("dir:{}", "c".repeat(64)),
                ..bucket(start, 30)
            };
            if start == T0 + 12 * WINDOW {
                return vec![other];
            }
            vec![bucket(start, 30), other]
        },
        &[],
        Some(Supersedes {
            key_id: tip.header.key_id.clone(),
            seq: tip.header.seq,
            entry_hash: tip.entry_hash.clone(),
        }),
    );
    let archive = |upto: usize| {
        let bundle = build_bundle(
            &second.key,
            BundleInput {
                project_id: PROJECT.into(),
                chains: vec![
                    BundleChain {
                        public_key: first.key.verifying_key().to_hex(),
                        links: first.links.clone(),
                    },
                    BundleChain {
                        public_key: second.key.verifying_key().to_hex(),
                        links: second.links[..upto].to_vec(),
                    },
                ],
                work_buckets: first
                    .buckets
                    .iter()
                    .flatten()
                    .chain(second.buckets[..upto].iter().flatten())
                    .filter(|bucket| bucket.project_id == PROJECT)
                    .cloned()
                    .collect(),
                commits: vec![],
                rollups: [&first.rollups[..], &second.rollups[..upto]].concat(),
                frames: vec![],
                exported_at_ms: T0 + 13 * WINDOW,
            },
        )
        .unwrap();
        write_archive(&bundle.to_canonical_bytes(), &[])
    };

    let allowed = submit(&rig, &token, &archive(1)).await;
    let d = decision(&rig, &allowed).await;
    assert_eq!(d.failure, None);
    assert_eq!(d.input["flags"]["unanchored_tail_links"], 2);
    assert!(d.reasons.contains(&"unanchored_tail".to_owned()));
    let refused = upload(&rig, &token, &archive(2)).await;
    assert_tail_refused(&rig, &token, &refused).await;
}

#[tokio::test]
async fn the_upload_endpoints_enforce_the_url_the_length_and_ownership() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (_, token, _) = rig.paired(1).await;
    let (_, other_token, _) = rig.paired(2).await;

    // Over the 64 MB cap and zero bytes are refused up front.
    assert_eq!(
        start_bundle(&rig, &token, 64 * 1024 * 1024 + 1)
            .await
            .status,
        422
    );
    assert_eq!(start_bundle(&rig, &token, 0).await.status, 422);
    assert_eq!(start_bundle(&rig, "bad-token", 10).await.status, 401);

    let started = start_bundle(&rig, &token, 5).await;
    let started: BundleStartResponse = serde_json::from_str(&started.body).unwrap();
    // Not uploaded yet.
    assert_eq!(complete(&rig, &token, &started.bundle_id).await.status, 409);
    // Another device cannot complete it.
    assert_eq!(
        complete(&rig, &other_token, &started.bundle_id)
            .await
            .status,
        404
    );
    // The exact Content-Length: a different body is refused, nothing stored.
    assert_eq!(
        put(started.put_url.clone(), b"toolong".to_vec())
            .await
            .status,
        400
    );
    // A forged signature is refused.
    let forged = started.put_url.replace("sig=", "sig=00");
    assert_eq!(put(forged, b"hello".to_vec()).await.status, 401);
    assert_eq!(complete(&rig, &token, &started.bundle_id).await.status, 409);
    // After the expiry the URL stops working.
    rig.now.store(T0 + 16 * 60_000, Ordering::SeqCst);
    assert_eq!(
        put(started.put_url.clone(), b"hello".to_vec()).await.status,
        403
    );
}

#[tokio::test]
async fn delete_me_also_deletes_the_users_blobs() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 2, honest_buckets);
    rig.anchor(&token, &chain, 0..2, 30_000, 0).await;
    let id = submit(&rig, &token, &bundle_bytes(&chain, 2, None)).await;
    let pending = start_bundle(&rig, &token, 5).await;
    assert_eq!(pending.status, 200);
    let file = rig
        ._blobs
        .path()
        .join("bundles")
        .join(format!("{id}.traction-bundle"));
    assert!(file.exists());

    let gone = http(
        "DELETE",
        format!("{}/v1/me", rig.server.base),
        Some(token),
        vec![],
        None,
    )
    .await;
    assert_eq!(gone.status, 204);
    assert!(
        !file.exists(),
        "the bundle object is deleted with the account"
    );
    for table in ["bundles", "triage_decisions"] {
        let n: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                .fetch_one(&rig.server.pool)
                .await
                .unwrap();
        assert_eq!(n, 0, "{table}");
    }
}

#[tokio::test]
async fn the_verdict_log_refuses_truncate_but_account_deletion_still_cascades_into_it() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 2, honest_buckets);
    rig.anchor(&token, &chain, 0..2, 30_000, 0).await;
    let id = submit(&rig, &token, &bundle_bytes(&chain, 2, None)).await;
    let owner: String = sqlx::query_scalar("SELECT user_id FROM bundles WHERE id = $1")
        .bind(&id)
        .fetch_one(&rig.server.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO verdicts (bundle_id, reviewer_user_id, kind, reasons, created_at_ms)
         VALUES ($1, $2, 'approve', ARRAY['verified_clean'], 1)",
    )
    .bind(&id)
    .bind(&owner)
    .execute(&rig.server.pool)
    .await
    .unwrap();
    let truncate = sqlx::query("TRUNCATE verdicts")
        .execute(&rig.server.pool)
        .await;
    assert!(truncate.is_err(), "the Verdict log refuses TRUNCATE");
    let rows = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM verdicts")
            .fetch_one(&rig.server.pool)
            .await
            .unwrap()
    };
    assert_eq!(rows().await, 1);
    // Account deletion cascades into the log; that stays allowed.
    let gone = http(
        "DELETE",
        format!("{}/v1/me", rig.server.base),
        Some(token),
        vec![],
        None,
    )
    .await;
    assert_eq!(gone.status, 204);
    assert_eq!(rows().await, 0);
}

/// MinIO (S3-compatible, standing in for R2). Linux CI starts MinIO and sets
/// `TRACTION_TEST_MINIO_ENDPOINT` (and `_BUCKET`, `_ACCESS_KEY`,
/// `_SECRET_KEY`); elsewhere the test is skipped unless
/// `TRACTION_REQUIRE_MINIO=1`.
fn minio_env() -> Option<(String, String)> {
    let endpoint = std::env::var("TRACTION_TEST_MINIO_ENDPOINT").ok();
    if endpoint.is_none() && std::env::var("TRACTION_REQUIRE_MINIO").is_ok_and(|v| v == "1") {
        panic!("TRACTION_REQUIRE_MINIO=1 but TRACTION_TEST_MINIO_ENDPOINT is not set");
    }
    let bucket =
        std::env::var("TRACTION_TEST_MINIO_BUCKET").unwrap_or_else(|_| "traction-test".into());
    endpoint.map(|e| (e, bucket))
}

#[tokio::test]
async fn the_r2_store_round_trips_a_bundle_through_minio_and_delete_me_removes_it() {
    let Some(url) = database_url() else { return };
    let Some((endpoint, bucket)) = minio_env() else {
        eprintln!("SKIPPED (no TRACTION_TEST_MINIO_ENDPOINT): MinIO-backed test");
        return;
    };
    let mut config = Config::default();
    config.blob.provider = "r2".into();
    config.blob.r2_endpoint = endpoint.clone();
    config.blob.r2_bucket = bucket.clone();
    config.blob.r2_region = "us-east-1".into();
    config.blob.r2_access_key_id_env = "TRACTION_TEST_MINIO_ACCESS_KEY".into();
    config.blob.r2_secret_access_key_env = "TRACTION_TEST_MINIO_SECRET_KEY".into();
    let fake = gh::start().await;
    let app_key = tempfile::tempdir().unwrap();
    let key_path = app_key.path().join("app.pem");
    std::fs::write(&key_path, gh::APP_KEY_PEM).unwrap();
    config.github.api_base_url = fake.base.clone();
    config.github.app_id = gh::APP_ID.into();
    config.github.private_key_file = Some(key_path.to_string_lossy().into_owned());
    // The real clock: MinIO checks the presigned timestamp against its own.
    let server = start(&url, config, None).await;
    let (token, device_id) = pair(&server, &device_key(1), None).await;
    link_public_repo(&server, &device_id).await;
    let rig = Rig {
        server,
        now: Arc::new(AtomicU64::new(0)),
        fake,
        _blobs: tempfile::tempdir().unwrap(),
        _app_key: app_key,
    };

    // A bundle that is not a bundle still travels the whole R2 path and is
    // read back by the server (and stored as a Red decision).
    let bytes = b"{\"not\":\"a bundle\"}".to_vec();
    let started = start_bundle(&rig, &token, bytes.len() as u64).await;
    assert_eq!(started.status, 200, "{}", started.body);
    let started: BundleStartResponse = serde_json::from_str(&started.body).unwrap();
    assert!(
        started
            .put_url
            .starts_with(&format!("{endpoint}/{bucket}/bundles/")),
        "{}",
        started.put_url
    );
    assert!(started.put_url.contains("X-Amz-Expires=900"));
    // The signed Content-Length: a different body is refused by the store.
    let refused = put(
        started.put_url.clone(),
        b"{\"not\":\"a bundle!!\"}".to_vec(),
    )
    .await;
    assert_eq!(refused.status, 403, "{}", refused.body);
    assert_eq!(complete(&rig, &token, &started.bundle_id).await.status, 409);
    // The exact body is accepted.
    assert_eq!(put(started.put_url.clone(), bytes).await.status, 200);
    let done = complete(&rig, &token, &started.bundle_id).await;
    assert_eq!(done.status, 200, "{}", done.body);
    let d = decision(&rig, &started.bundle_id).await;
    assert_eq!(d.failure.as_deref(), Some("malformed_bundle"));

    // DELETE /v1/me deletes the object from the store.
    let gone = http(
        "DELETE",
        format!("{}/v1/me", rig.server.base),
        Some(token),
        vec![],
        None,
    )
    .await;
    assert_eq!(gone.status, 204);
    let key = format!("bundles/{}.traction-bundle", started.bundle_id);
    let stored = rig.server.state.blobs.get(&key).await.unwrap();
    assert_eq!(stored, None, "the object is gone from MinIO");
}

#[tokio::test]
async fn a_self_built_device_is_yellow_never_red_and_a_ci_signed_one_is_green() {
    let Some(url) = database_url() else { return };
    // Separate servers: two devices of one user working in the same minutes
    // would (correctly) also be `multi_device_overlap`.
    let ci_rig = rig(&url).await;
    let (key_ci, token_ci, _) = ci_rig.paired(1).await; // presents a CI-signed statement
    let chain_ci = seal_chain(key_ci, 4, honest_buckets);
    ci_rig.anchor(&token_ci, &chain_ci, 0..4, 30_000, 0).await;
    let id = submit(&ci_rig, &token_ci, &bundle_bytes(&chain_ci, 4, None)).await;
    let ci = decision(&ci_rig, &id).await;
    assert_eq!((ci.colour.as_str(), ci.reasons.len()), ("green", 0));

    let dev_rig = rig(&url).await;
    let key_dev = device_key(2);
    let (token_dev, dev_id) = pair(&dev_rig.server, &key_dev, None).await; // no statement
    link_public_repo(&dev_rig.server, &dev_id).await;
    let chain_dev = seal_chain(key_dev, 4, honest_buckets);
    dev_rig
        .anchor(&token_dev, &chain_dev, 0..4, 30_000, 0)
        .await;
    let id = submit(&dev_rig, &token_dev, &bundle_bytes(&chain_dev, 4, None)).await;
    let dev = decision(&dev_rig, &id).await;
    assert_eq!(dev.colour, "yellow", "{:?} {:?}", dev.reasons, dev.failure);
    assert_eq!(dev.reasons, ["self_built"]);
}

// ---- Step 3c (S3): frames on the server ---------------------------------

const WEBPS: [&[u8]; 2] = [
    include_bytes!("data/frames/normal_1280x800.webp"),
    include_bytes!("data/frames/large_2400x1500.webp"),
];
const NONCE_ID: &str = "cn-test";
const NONCE_KEY: [u8; 32] = [0x42; 32];
const NONCE_ISSUED: u64 = T0 - 600_000;
const WINDOWS: u64 = 4;

/// A real, distinct, non-uniform screen per index: an honest daemon never
/// captures the same pixels twice, and the static Frame check (5c) would
/// rightly flag fixtures that did.
fn varied_webp(n: usize) -> Vec<u8> {
    let (w, h) = (1280usize, 800usize);
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            rgb.extend_from_slice(&[
                (x * 255 / w) as u8,
                (y * 255 / h) as u8,
                ((x ^ y) as u8).wrapping_add((n as u8).wrapping_mul(37)),
            ]);
        }
    }
    webp::Encoder::from_rgb(&rgb, w as u32, h as u32)
        .encode(80.0)
        .to_vec()
}

/// One Frame: its signed record and files.
#[derive(Clone)]
struct Shot {
    record: FrameRecord,
    webp: Vec<u8>,
    salt: Vec<u8>,
}

/// An honest daemon's scheduled Frames over `WINDOWS` windows: every slot
/// of the [`NONCE_KEY`] schedule, captured 2.5 s after it, real WebP bytes.
fn scheduled_shots() -> Vec<Shot> {
    let mut shots = Vec::new();
    let mut t = first_slot_after(NONCE_ISSUED);
    while t < T0 + WINDOWS * WINDOW {
        if t >= T0 {
            let captured = t + 2_500;
            let n = shots.len();
            let webp = varied_webp(n);
            let salt = vec![n as u8 + 1; 16];
            shots.push(Shot {
                record: FrameRecord {
                    frame_id: frame_id(captured, 0).unwrap(),
                    frame_hash: frame_hash_hex(&webp, &salt),
                    captured_at_ms: captured,
                    trigger: FrameTrigger::Scheduled,
                    scheduled_at_ms: Some(t),
                    nonce_id: Some(NONCE_ID.into()),
                },
                webp,
                salt,
            });
        }
        t = next_slot(&NONCE_KEY, t);
    }
    assert!(shots.len() >= 5, "{}", shots.len());
    shots
}

/// A device paired, given the test Capture Nonce, with `shots` sealed and
/// every window anchored.
async fn framed_device(rig: &Rig, shots: &[Shot]) -> (Chain, String) {
    let (key, token, device_id) = rig.paired(1).await;
    sqlx::query(
        "INSERT INTO capture_nonces (id, device_id, nonce, issued_at_ms) VALUES ($1,$2,$3,$4)",
    )
    .bind(NONCE_ID)
    .bind(&device_id)
    .bind(NONCE_KEY.as_slice())
    .bind(i64::try_from(NONCE_ISSUED).unwrap())
    .execute(&rig.server.pool)
    .await
    .unwrap();
    let records: Vec<FrameRecord> = shots.iter().map(|s| s.record.clone()).collect();
    let chain = seal_chain_framed(key, WINDOWS, honest_buckets, &records);
    rig.anchor(&token, &chain, 0..WINDOWS as usize, 30_000, 0)
        .await;
    (chain, token)
}

/// The signed bundle of `chain` listing `entries`.
fn framed_bundle(chain: &Chain, entries: Vec<FrameEntry>) -> AuditBundle {
    framed_bundle_at(chain, entries, T0 + WINDOWS * WINDOW)
}

fn framed_bundle_at(chain: &Chain, entries: Vec<FrameEntry>, exported_at_ms: u64) -> AuditBundle {
    build_bundle(
        &chain.key,
        BundleInput {
            project_id: PROJECT.into(),
            chains: vec![BundleChain {
                public_key: chain.key.verifying_key().to_hex(),
                links: chain.links.clone(),
            }],
            work_buckets: chain.buckets.concat(),
            commits: vec![],
            rollups: chain.rollups.clone(),
            frames: entries,
            exported_at_ms,
        },
    )
    .unwrap()
}

fn entries(shots: &[Shot], redact: &[usize]) -> Vec<FrameEntry> {
    shots
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let redacted = redact.contains(&i);
            FrameEntry {
                record: s.record.clone(),
                redacted,
                reason: redacted.then_some(RedactionReason::User),
            }
        })
        .collect()
}

fn files(shots: &[Shot], skip: &[usize]) -> Vec<(String, Vec<u8>, Vec<u8>)> {
    shots
        .iter()
        .enumerate()
        .filter(|(i, _)| !skip.contains(i))
        .map(|(_, s)| (s.record.frame_id.clone(), s.webp.clone(), s.salt.clone()))
        .collect()
}

fn archive_of(bundle: &AuditBundle, files: &[(String, Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    write_archive(&bundle.to_canonical_bytes(), files)
}

#[tokio::test]
async fn a_framed_archive_is_green_with_frame_figures_and_an_honest_schedule() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let shots = scheduled_shots();
    let (chain, token) = framed_device(&rig, &shots).await;
    let bundle = framed_bundle(&chain, entries(&shots, &[1]));
    let id = submit(&rig, &token, &archive_of(&bundle, &files(&shots, &[1]))).await;
    let d = decision(&rig, &id).await;
    assert_eq!(
        (d.colour.as_str(), d.failure),
        ("green", None),
        "{:?}",
        d.reasons
    );
    let v = &d.input["verification"];
    assert_eq!(v["frame_count"], shots.len());
    assert_eq!(v["redacted_owner_pct"], 100.0 / shots.len() as f64);
    assert_eq!(v["expired_pct"], 0.0);
    let t = &d.input["frame_timing"];
    assert_eq!(t["scheduled_frames"], shots.len());
    assert_eq!(t["timing_mismatches"], 0);
    let key: String = sqlx::query_scalar("SELECT blob_key FROM bundles WHERE id = $1")
        .bind(&id)
        .fetch_one(&rig.server.pool)
        .await
        .unwrap();
    assert_eq!(key, format!("bundles/{id}.traction-bundle"));
}

#[tokio::test]
async fn frame_tampering_is_caught_by_the_servers_verification() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let shots = scheduled_shots();
    let (chain, token) = framed_device(&rig, &shots).await;
    let honest = framed_bundle(&chain, entries(&shots, &[]));
    let all = files(&shots, &[]);
    let mut cases: Vec<(&str, Vec<u8>)> = Vec::new();

    let mut swapped = all.clone();
    let (a, b) = (swapped[0].clone(), swapped[1].clone());
    swapped[0] = (a.0, b.1, b.2);
    swapped[1] = (b.0, a.1, a.2);
    cases.push(("frame_hash_mismatch", archive_of(&honest, &swapped)));
    for salt in [false, true] {
        let mut flipped = all.clone();
        let file = if salt {
            &mut flipped[2].2
        } else {
            &mut flipped[2].1
        };
        file[7] ^= 0x01;
        cases.push(("frame_hash_mismatch", archive_of(&honest, &flipped)));
    }
    let stripped = files(&shots, &[3]);
    cases.push(("frame_missing", archive_of(&honest, &stripped)));
    let mut flipped = honest.clone();
    flipped.frames[3].redacted = true;
    flipped.frames[3].reason = Some(RedactionReason::User);
    cases.push(("manifest_frames_mismatch", archive_of(&flipped, &stripped)));
    let mut resigned = flipped.clone();
    resigned.manifest.body.frames_digest = Some(traction_core::frames_digest(&resigned.frames));
    resigned.manifest.body.redacted_count = Some(1);
    resigned.manifest.signature = traction_core::sign_manifest(
        &device_key(77),
        &serde_json::to_value(&resigned.manifest.body).unwrap(),
    )
    .unwrap();
    cases.push((
        "manifest_signature_invalid",
        archive_of(&resigned, &stripped),
    ));
    let mut dropped = honest.clone();
    dropped.frames.remove(2);
    cases.push((
        "manifest_frames_mismatch",
        archive_of(&dropped, &files(&shots, &[2])),
    ));
    // The device itself signs records lacking one Frame of a window.
    let mut fewer = entries(&shots, &[]);
    fewer.remove(4);
    let missing_record = framed_bundle(&chain, fewer);
    cases.push((
        "payload_hash_mismatch",
        archive_of(&missing_record, &files(&shots, &[4])),
    ));
    let mut extra = all.clone();
    extra.push(("1-00".into(), WEBPS[0].to_vec(), vec![9; 16]));
    cases.push(("frame_unexpected", archive_of(&honest, &extra)));
    cases.push(("malformed_bundle", zstd_rle_bomb(257 * 1024 * 1024)));
    let json = honest.to_canonical_bytes();
    let hostile = |extra: [u8; 512]| {
        let mut raw = tar(&[ArchiveFile {
            name: "bundle.json".into(),
            bytes: &json,
        }]);
        raw.truncate(raw.len() - 1024);
        raw.extend_from_slice(&extra);
        raw.resize(raw.len() + 1024, 0);
        compress(&raw)
    };
    cases.push((
        "malformed_bundle",
        hostile(header("../frames/1-00.webp", 0, b'0', "")),
    ));
    cases.push((
        "malformed_bundle",
        hostile(header("frames/1-00.webp", 0, b'2', "/etc/passwd")),
    ));
    // The bare JSON container is not accepted by `complete`.
    cases.push(("malformed_bundle", json.clone()));

    for (code, bytes) in cases {
        let id = submit(&rig, &token, &bytes).await;
        let d = decision(&rig, &id).await;
        assert_eq!(d.colour, "red", "{code}");
        assert_eq!(d.engine_id, "deterministic", "{code}");
        assert_eq!(d.failure.as_deref(), Some(code));
        assert_eq!(d.input["frame_timing"]["scheduled_frames"], 0, "{code}");
    }
}

/// One edit of a Frame Record.
type Tamper = Box<dyn FnOnce(&mut Shot)>;

/// Submits `shots` (one tampered by `tamper`) and returns the decision.
async fn schedule_case(url: &str, tamper: impl FnOnce(&mut Shot)) -> Decision {
    let rig = rig(url).await;
    let mut shots = scheduled_shots();
    tamper(&mut shots[2]);
    let (chain, token) = framed_device(&rig, &shots).await;
    let bundle = framed_bundle(&chain, entries(&shots, &[]));
    let id = submit(&rig, &token, &archive_of(&bundle, &files(&shots, &[]))).await;
    decision(&rig, &id).await
}

#[tokio::test]
async fn off_schedule_late_and_unknown_nonce_frames_are_yellow_never_red() {
    let Some(url) = database_url() else { return };
    let shift = |s: &mut Shot| {
        let slot = s.record.scheduled_at_ms.unwrap() + 1_000;
        s.record.scheduled_at_ms = Some(slot);
    };
    let late = |s: &mut Shot| {
        let captured = s.record.scheduled_at_ms.unwrap() + 100_001;
        s.record.captured_at_ms = captured;
        s.record.frame_id = frame_id(captured, 0).unwrap();
    };
    let unknown = |s: &mut Shot| s.record.nonce_id = Some("cn-never-issued".into());
    let cases: [(&str, Tamper); 3] = [
        ("shifted", Box::new(shift)),
        ("late", Box::new(late)),
        ("unknown nonce", Box::new(unknown)),
    ];
    for (what, tamper) in cases {
        let d = schedule_case(&url, tamper).await;
        assert_eq!(d.failure, None, "{what}: the bundle itself verifies");
        assert_eq!(d.colour, "yellow", "{what}: {:?}", d.reasons);
        assert!(
            d.reasons.contains(&"frame_timing_mismatch".to_owned()),
            "{what}"
        );
        assert_eq!(d.input["frame_timing"]["timing_mismatches"], 1, "{what}");
    }
}

#[tokio::test]
async fn verified_frames_reach_jev_with_the_danger_zone_header_and_none_on_red() {
    let Some(url) = database_url() else { return };
    let fake = typesafe::start().await;
    let ledger = tempfile::tempdir().unwrap();
    let mut jev = Config::parse("").unwrap().jev;
    jev.enabled = true;
    jev.base_url = fake.base.clone();
    jev.max_frames = 3;
    let spend_path = ledger.path().join("spend.json");
    jev.spend_ledger_file = spend_path.to_string_lossy().into_owned();
    let engine = traction_server::jev::JevEngine::new(
        jev,
        traction_server::config::Heuristic::default(),
        typesafe::API_KEY.into(),
        Arc::new(|| T0),
    )
    .unwrap();
    let rig = rig_with(&url, Some(Arc::new(engine))).await;
    let shots = scheduled_shots();
    let (chain, token) = framed_device(&rig, &shots).await;

    // Verified: up to `max_frames` real frames go out with the header.
    let honest = framed_bundle(&chain, entries(&shots, &[0]));
    submit(&rig, &token, &archive_of(&honest, &files(&shots, &[0]))).await;
    let seen = fake.seen();
    let with_assets: Vec<_> = seen
        .iter()
        .filter(|s| s.body.get("assets").is_some())
        .collect();
    assert_eq!(with_assets.len(), 1, "one frame request");
    assert_eq!(with_assets[0].danger_zone_images.as_deref(), Some("true"));
    assert_eq!(with_assets[0].body["assets"].as_object().unwrap().len(), 3);

    // A tampered (Red) bundle: Jev is never asked, so no frame leaves.
    let before = fake.seen().len();
    let mut swapped = files(&shots, &[0]);
    let (a, b) = (swapped[0].clone(), swapped[1].clone());
    swapped[0] = (a.0, b.1, b.2);
    swapped[1] = (b.0, a.1, a.2);
    let id = submit(&rig, &token, &archive_of(&honest, &swapped)).await;
    assert_eq!(decision(&rig, &id).await.colour, "red");
    assert_eq!(
        fake.seen().len(),
        before,
        "nothing sent for a failed bundle"
    );

    let (key, token, _) = rig.paired(2).await;
    let chain = seal_chain(key, 7, honest_buckets);
    rig.anchor(&token, &chain, 0..1, 30_000, 0).await;
    let id = upload(&rig, &token, &bundle_bytes(&chain, 7, None)).await;
    let spent = std::fs::read(&spend_path).unwrap();
    assert_tail_refused(&rig, &token, &id).await;
    assert_eq!(fake.seen().len(), before);
    assert_eq!(std::fs::read(spend_path).unwrap(), spent);
}

// ---- Submission Eligibility at complete and after (ADR 0002, 5a-1) ---------

/// Start and upload, without completing; returns the bundle id.
async fn upload(rig: &Rig, token: &str, bytes: &[u8]) -> String {
    rig.refresh_link_check().await;
    let started = start_bundle(rig, token, bytes.len() as u64).await;
    assert_eq!(started.status, 200, "{}", started.body);
    let started: BundleStartResponse = serde_json::from_str(&started.body).unwrap();
    let uploaded = put(started.put_url.clone(), bytes.to_vec()).await;
    assert_eq!(uploaded.status, 200, "{}", uploaded.body);
    started.bundle_id
}

async fn bundle_status(rig: &Rig, id: &str) -> String {
    sqlx::query_scalar("SELECT status FROM bundles WHERE id = $1")
        .bind(id)
        .fetch_one(&rig.server.pool)
        .await
        .unwrap()
}

async fn decisions_stored(rig: &Rig) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM triage_decisions")
        .fetch_one(&rig.server.pool)
        .await
        .unwrap()
}

/// Reads of the repo document by the installation token.
fn installation_repo_reads(rig: &Rig) -> usize {
    let recorded = rig.fake.state.recorded.lock().unwrap();
    recorded
        .requests
        .iter()
        .zip(&recorded.tokens)
        .filter(|(path, token)| {
            path.as_str() == format!("/repos/{}", gh::REPO)
                && token.as_str() == gh::INSTALLATION_TOKEN
        })
        .count()
}

fn error_code(reply: &Reply) -> String {
    serde_json::from_str::<Value>(&reply.body).unwrap()["error"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn sync_project(rig: &Rig, token: &str) -> Reply {
    post_json(
        format!("{}/v1/github/projects/{PROJECT}/sync", rig.server.base),
        Some(token.to_owned()),
        "{}".into(),
    )
    .await
}

async fn visibility_flagged(rig: &Rig, id: &str) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT repo_visibility_changed_at_ms IS NOT NULL FROM bundles WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&rig.server.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_repo_made_private_after_upload_start_is_refused_at_complete_and_retries_once_public() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 4, honest_buckets);
    rig.anchor(&token, &chain, 0..4, 30_000, 0).await;
    let id = upload(&rig, &token, &bundle_bytes(&chain, 4, None)).await;

    // Complete always asks GitHub, even with a fresh stored check.
    *rig.fake.state.repo_private.lock().unwrap() = true;
    let reads = installation_repo_reads(&rig);
    let refused = complete(&rig, &token, &id).await;
    assert_eq!(refused.status, 422, "{}", refused.body);
    assert_eq!(refused.body.trim(), r#"{"error":"repo_not_public"}"#);
    assert_eq!(installation_repo_reads(&rig), reads + 1);
    // Nothing was verified or decided; the bundle can be retried.
    assert_eq!(bundle_status(&rig, &id).await, "pending");
    assert_eq!(decisions_stored(&rig).await, 0);
    // A pending bundle is never stamped `repo_visibility_changed`: only
    // submitted bundles carry that reviewer flag.
    assert!(!visibility_flagged(&rig, &id).await);

    // Made public again, inside the URL's expiry: the same bundle completes.
    *rig.fake.state.repo_private.lock().unwrap() = false;
    let done = complete(&rig, &token, &id).await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert_eq!(bundle_status(&rig, &id).await, "submitted");
    assert_eq!(decision(&rig, &id).await.colour, "green");
}

#[tokio::test]
async fn a_private_answer_at_start_or_complete_stamps_submitted_bundles_not_pending_ones() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 4, honest_buckets);
    rig.anchor(&token, &chain, 0..4, 30_000, 0).await;
    let bytes = bundle_bytes(&chain, 4, None);
    let submitted = submit(&rig, &token, &bytes).await;
    let pending = upload(&rig, &token, &bytes).await;
    assert!(!visibility_flagged(&rig, &submitted).await);

    // Complete asks GitHub live: the private answer stamps the submitted
    // bundle and leaves the pending one alone.
    *rig.fake.state.repo_private.lock().unwrap() = true;
    assert_eq!(complete(&rig, &token, &pending).await.status, 422);
    assert!(visibility_flagged(&rig, &submitted).await);
    assert!(!visibility_flagged(&rig, &pending).await);
    assert_eq!(bundle_status(&rig, &pending).await, "pending");
    assert_eq!(
        audit(&rig, &submitted).await.flags["repo_visibility_changed"],
        true
    );

    // The start path: a stale stored check is redone live, and a private
    // answer there stamps submitted bundles too.
    sqlx::query("UPDATE bundles SET repo_visibility_changed_at_ms = NULL")
        .execute(&rig.server.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE linked_repos SET repo_private = FALSE, checked_at_ms = 0")
        .execute(&rig.server.pool)
        .await
        .unwrap();
    let refused = start_bundle(&rig, &token, bytes.len() as u64).await;
    assert_eq!(refused.status, 422, "{}", refused.body);
    assert!(visibility_flagged(&rig, &submitted).await);
    assert!(!visibility_flagged(&rig, &pending).await);
}

#[tokio::test]
async fn complete_fails_closed_and_retryable_when_github_cannot_be_reached() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 4, honest_buckets);
    rig.anchor(&token, &chain, 0..4, 30_000, 0).await;
    let id = upload(&rig, &token, &bundle_bytes(&chain, 4, None)).await;

    *rig.fake.state.repo_unavailable.lock().unwrap() = 1;
    let reply = complete(&rig, &token, &id).await;
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(error_code(&reply), "github_unavailable");
    let wait: u64 = reply.retry_after.expect("Retry-After").parse().unwrap();
    assert!(wait > 0);
    // Never passed silently, never marked failed: still pending, undecided.
    assert_eq!(bundle_status(&rig, &id).await, "pending");
    assert_eq!(decisions_stored(&rig).await, 0);

    // GitHub is back: the retry succeeds.
    let done = complete(&rig, &token, &id).await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert_eq!(bundle_status(&rig, &id).await, "submitted");
}

#[tokio::test]
async fn a_sync_that_finds_the_repo_private_after_submission_flags_it_and_changes_nothing_else() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 4, honest_buckets);
    rig.anchor(&token, &chain, 0..4, 30_000, 0).await;
    let id = submit(&rig, &token, &bundle_bytes(&chain, 4, None)).await;
    let before = decision(&rig, &id).await;
    assert_eq!(before.colour, "green");
    assert!(!visibility_flagged(&rig, &id).await);

    // A sync that still finds it public sets nothing.
    assert_eq!(sync_project(&rig, &token).await.status, 200);
    assert!(!visibility_flagged(&rig, &id).await);

    *rig.fake.state.repo_private.lock().unwrap() = true;
    assert_eq!(sync_project(&rig, &token).await.status, 200);
    assert!(visibility_flagged(&rig, &id).await);

    // The colour, reasons and engine are untouched and nothing is revoked.
    let after = decision(&rig, &id).await;
    assert_eq!(after.colour, before.colour);
    assert_eq!(after.reasons, before.reasons);
    assert_eq!(after.engine_id, before.engine_id);
    assert_eq!(after.failure, before.failure);
    assert_eq!(after.input, before.input);
    assert_eq!(bundle_status(&rig, &id).await, "submitted");
}

// ---- Step 5a, ticket 06: the audit report and its Anomaly Pins ----------

/// A `traction-rules/2` bucket: signed change evidence, no commits.
fn rules2_bucket(start: u64, mutations: u32, cloud: u32) -> WorkBucket {
    WorkBucket {
        ruleset_id: "traction-rules/2".into(),
        commits_human: 0,
        file_mutations: Some(mutations),
        agent_cloud_sec: Some(cloud),
        ..bucket(start, 40)
    }
}

/// Anchors windows `which` in `offline_buffered` mode (a backlog upload).
async fn anchor_offline(rig: &Rig, token: &str, chain: &Chain, which: std::ops::Range<usize>) {
    for i in which {
        let received = T0 + (i as u64 + 1) * WINDOW + 30_000;
        rig.now.store(received, Ordering::SeqCst);
        let reply = send_heartbeat(
            &rig.server,
            token,
            &heartbeat_for(
                chain,
                i,
                chain.buckets[i].clone(),
                SyncMode::OfflineBuffered,
                received,
            ),
        )
        .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
    }
}

struct Audit {
    pins: Vec<Value>,
    flags: Value,
}

async fn audit(rig: &Rig, bundle_id: &str) -> Audit {
    let (pins, flags): (Value, Value) =
        sqlx::query_as("SELECT pins, flags FROM submission_audits WHERE bundle_id = $1")
            .bind(bundle_id)
            .fetch_one(&rig.server.pool)
            .await
            .expect("a stored audit report");
    Audit {
        pins: pins.as_array().unwrap().clone(),
        flags,
    }
}

fn pins_of_kind<'a>(audit: &'a Audit, kind: &str) -> Vec<&'a Value> {
    audit.pins.iter().filter(|p| p["kind"] == kind).collect()
}

/// 80 minutes with time but no change except one mutation at minute 30:
/// runs of 30 and 49 minutes, both at the 30-minute default.
fn stretch_chain(key: DeviceSigningKey) -> Chain {
    seal_chain(key, 40, |s| {
        let first = (s - T0) / 60_000;
        let m = |minute: u64| u32::from(minute == 30);
        vec![
            rules2_bucket(s, m(first), 0),
            rules2_bucket(s + 60_000, m(first + 1), 0),
        ]
    })
}

#[tokio::test]
async fn a_green_submission_stores_an_empty_pin_list_and_the_owner_sees_only_submitted() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 4, honest_buckets);
    rig.anchor(&token, &chain, 0..4, 30_000, 0).await;
    let bytes = bundle_bytes(&chain, 4, None);

    rig.refresh_link_check().await;
    let started: BundleStartResponse =
        serde_json::from_str(&start_bundle(&rig, &token, bytes.len() as u64).await.body).unwrap();
    assert_eq!(put(started.put_url.clone(), bytes).await.status, 200);
    let done = complete(&rig, &token, &started.bundle_id).await;
    assert_eq!(done.status, 200);
    for secret in [
        "pins", "verdict", "green", "yellow", "red", "reason", "flag",
    ] {
        assert!(!done.body.contains(secret), "{secret} in {}", done.body);
    }
    let a = audit(&rig, &started.bundle_id).await;
    assert!(a.pins.is_empty());
    assert_eq!(a.flags["repo_visibility_changed"], false);
}

#[tokio::test]
async fn offline_cloud_minutes_give_a_pin_and_yellow_never_red() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 4, |s| {
        vec![rules2_bucket(s, 1, 20), rules2_bucket(s + 60_000, 1, 20)]
    });
    anchor_offline(&rig, &token, &chain, 0..4).await;
    let id = submit(&rig, &token, &bundle_bytes(&chain, 4, None)).await;
    let d = decision(&rig, &id).await;
    assert_eq!(d.colour, "yellow", "{:?}", d.reasons);
    assert!(
        d.reasons
            .contains(&"impossible_offline_cloud_session".to_owned())
    );
    let a = audit(&rig, &id).await;
    let runs = pins_of_kind(&a, "impossible_offline_cloud_session");
    assert_eq!(runs.len(), 1, "one run of adjacent minutes: {:?}", a.pins);
    assert_eq!(runs[0]["severity"], "yellow");
    assert_eq!(runs[0]["minutes"], 8);
    assert_eq!(runs[0]["magnitude"], 160);
    assert!(a.pins.iter().all(|p| p["severity"] != "red"));
}

#[tokio::test]
async fn offline_local_model_work_has_no_impossible_session_pin_or_reason() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    // `ollama` and manual time are never in `agent_cloud_sec`.
    let chain = seal_chain(key, 4, |s| {
        vec![rules2_bucket(s, 1, 0), rules2_bucket(s + 60_000, 1, 0)]
    });
    anchor_offline(&rig, &token, &chain, 0..4).await;
    let id = submit(&rig, &token, &bundle_bytes(&chain, 4, None)).await;
    let d = decision(&rig, &id).await;
    assert_eq!(d.failure, None, "{:?}", d.reasons);
    assert!(
        !d.reasons
            .contains(&"impossible_offline_cloud_session".to_owned()),
        "{:?}",
        d.reasons
    );
    let a = audit(&rig, &id).await;
    assert!(pins_of_kind(&a, "impossible_offline_cloud_session").is_empty());
    assert!(a.pins.iter().all(|p| p["severity"] != "red"));
}

#[tokio::test]
async fn redacted_over_the_threshold_is_a_yellow_pin_never_red() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let shots = scheduled_shots();
    let (chain, token) = framed_device(&rig, &shots).await;
    let redact: Vec<usize> = (0..shots.len()).filter(|i| i % 2 == 0).collect();
    let bundle = framed_bundle(&chain, entries(&shots, &redact));
    let id = submit(&rig, &token, &archive_of(&bundle, &files(&shots, &redact))).await;
    let d = decision(&rig, &id).await;
    assert_eq!(d.colour, "yellow", "{:?}", d.reasons);
    assert!(d.reasons.contains(&"redacted_share".to_owned()));
    let a = audit(&rig, &id).await;
    let share = pins_of_kind(&a, "redacted_share");
    assert_eq!(share.len(), 1);
    assert_eq!(share[0]["severity"], "yellow");
    assert!(a.pins.iter().all(|p| p["severity"] != "red"));
}

#[tokio::test]
async fn stretches_are_pinned_and_ranked_longest_first() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = stretch_chain(key);
    rig.anchor(&token, &chain, 0..40, 30_000, 0).await;
    let id = submit(&rig, &token, &bundle_bytes(&chain, 40, None)).await;
    let d = decision(&rig, &id).await;
    assert_eq!(d.colour, "yellow", "{:?}", d.reasons);
    assert!(d.reasons.contains(&"zero_change_stretch".to_owned()));
    let a = audit(&rig, &id).await;
    let stretches = pins_of_kind(&a, "zero_change_stretch");
    assert_eq!(stretches.len(), 2, "{:?}", a.pins);
    assert_eq!(stretches[0]["minutes"], 49);
    assert_eq!(stretches[1]["minutes"], 30);
    assert_eq!(a.pins[0]["minutes"], 49, "the longest stretch ranks first");
    assert!(a.pins.iter().all(|p| p["severity"] != "red"));
}

#[tokio::test]
async fn a_deterministic_failure_is_one_red_pin_with_its_code_before_any_engine_runs() {
    let Some(url) = database_url() else { return };
    let rig = rig_with(&url, Some(Arc::new(Always(TriageColour::Green)))).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 4, honest_buckets);
    rig.anchor(&token, &chain, 0..4, 30_000, 0).await;
    let id = submit(&rig, &token, &bundle_bytes(&chain, 2, None)).await;
    let d = decision(&rig, &id).await;
    assert_eq!(
        (d.colour.as_str(), d.engine_id.as_str()),
        ("red", "deterministic")
    );
    let a = audit(&rig, &id).await;
    assert_eq!(a.pins.len(), 1, "{:?}", a.pins);
    assert_eq!(a.pins[0]["kind"], "chain_failure");
    assert_eq!(a.pins[0]["severity"], "red");
    assert_eq!(a.pins[0]["reason_code"], "anchor_missing");
}

#[tokio::test]
async fn forged_timeline_marks_change_neither_the_pins_nor_the_colour() {
    let Some(url) = database_url() else { return };
    let mut results = Vec::new();
    let fake = typesafe::start().await;
    let ledger = tempfile::tempdir().unwrap();
    let mut jev = Config::parse("").unwrap().jev;
    jev.enabled = true;
    jev.base_url = fake.base.clone();
    jev.spend_ledger_file = ledger
        .path()
        .join("spend.json")
        .to_string_lossy()
        .into_owned();
    let engine = Arc::new(
        traction_server::jev::JevEngine::new(
            jev,
            traction_server::config::Heuristic::default(),
            typesafe::API_KEY.into(),
            Arc::new(|| T0),
        )
        .unwrap(),
    );
    for (seed, forge) in [(1u8, false), (2u8, true)] {
        // A fresh server each time: a second device of one user would overlap.
        let rig = rig_with(&url, Some(engine.clone())).await;
        let (key, token, device_id) = rig.paired(seed).await;
        let chain = stretch_chain(key);
        rig.anchor(&token, &chain, 0..40, 30_000, 0).await;
        if forge {
            // The unsigned marks claim heavy editing in every minute.
            let user: String = sqlx::query_scalar("SELECT user_id FROM devices WHERE id = $1")
                .bind(&device_id)
                .fetch_one(&rig.server.pool)
                .await
                .unwrap();
            for minute in 0..80u64 {
                sqlx::query(
                    "INSERT INTO timeline_marks (user_id, device_id, project_id,
                        minute_start_ms, mutations_manual, mutations_harness, turns_started,
                        tool_failures, harnesses)
                     VALUES ($1,$2,$3,$4,99,99,9,0,'{}')
                     ON CONFLICT DO NOTHING",
                )
                .bind(&user)
                .bind(&device_id)
                .bind(PROJECT)
                .bind(i64::try_from(T0 + minute * 60_000).unwrap())
                .execute(&rig.server.pool)
                .await
                .unwrap();
            }
        }
        let id = submit(&rig, &token, &bundle_bytes(&chain, 40, None)).await;
        let d = decision(&rig, &id).await;
        results.push((d.colour, d.reasons, audit(&rig, &id).await.pins));
    }
    assert_eq!(results[0], results[1]);
    assert_eq!(results[0].0, "yellow");

    let requests = fake.seen();
    assert_eq!(requests.len(), 2, "both submissions reached Jev");
    assert_eq!(requests[0].body, requests[1].body);
    let state = &requests[0].body["state"];
    assert!(
        state["windows"]
            .as_object()
            .unwrap()
            .values()
            .all(|window| {
                window["file_edits_and_commits"].is_number()
                    && [
                        "manual_file_edits",
                        "ai_file_edits",
                        "ai_turns_started",
                        "ai_tool_failures",
                    ]
                    .iter()
                    .all(|field| window.get(*field).is_none())
            })
    );
}

#[tokio::test]
async fn the_audit_report_holds_no_prompt_path_file_name_title_cwd_model_or_commit_message() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    // A pin-rich submission: offline cloud time and a long stretch.
    let chain = seal_chain(key, 20, |s| {
        vec![rules2_bucket(s, 0, 20), rules2_bucket(s + 60_000, 0, 20)]
    });
    anchor_offline(&rig, &token, &chain, 0..20).await;
    let id = submit(&rig, &token, &bundle_bytes(&chain, 20, None)).await;
    let a = audit(&rig, &id).await;
    assert!(a.pins.len() >= 2, "{:?}", a.pins);
    let text = format!("{}{}", Value::Array(a.pins.clone()), a.flags).to_lowercase();
    for forbidden in [
        "demo",
        "/home/u",
        "dir:aaaa",
        "prompt",
        "cwd",
        "model_id",
        "title",
        "commit_message",
        "octocat",
        ".rs",
    ] {
        assert!(!text.contains(forbidden), "{forbidden} in {text}");
    }
    // Every key of a pin is from the closed shape.
    for pin in &a.pins {
        for key in pin.as_object().unwrap().keys() {
            assert!(
                [
                    "kind",
                    "start_ms",
                    "end_ms",
                    "severity",
                    "reason_code",
                    "minutes",
                    "magnitude"
                ]
                .contains(&key.as_str()),
                "{key}"
            );
        }
    }
}

#[tokio::test]
async fn a_later_private_sync_sets_the_audit_flag_and_leaves_the_pins_and_colour_alone() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 4, honest_buckets);
    rig.anchor(&token, &chain, 0..4, 30_000, 0).await;
    let id = submit(&rig, &token, &bundle_bytes(&chain, 4, None)).await;
    assert_eq!(
        audit(&rig, &id).await.flags["repo_visibility_changed"],
        false
    );

    *rig.fake.state.repo_private.lock().unwrap() = true;
    rig.refresh_link_check().await;
    let synced = sync_project(&rig, &token).await;
    assert_eq!(synced.status, 200, "{}", synced.body);
    let a = audit(&rig, &id).await;
    assert_eq!(a.flags["repo_visibility_changed"], true);
    assert!(a.pins.is_empty());
    assert_eq!(decision(&rig, &id).await.colour, "green");
}

// ---- Step 5b: the reviewer read API and the Frame index ------------------

/// A reviewer session for the rig's dev user (listed under `[roles]`).
async fn reviewer_cookie(rig: &Rig) -> Vec<(&'static str, String)> {
    let reply = http(
        "GET",
        format!("{}/auth/review", rig.server.base),
        None,
        vec![],
        None,
    )
    .await;
    assert_eq!(reply.status, 302, "{}", reply.body);
    let session = reply
        .set_cookies
        .iter()
        .find(|c| c.starts_with("traction_review=") && c.contains("Path=/v1/review;"))
        .expect("session cookie");
    let value = session.split(';').next().unwrap().to_owned();
    vec![("cookie", value)]
}

async fn review_get(rig: &Rig, path: &str, cookie: &[(&'static str, String)]) -> Reply {
    http(
        "GET",
        format!("{}/v1/review{path}", rig.server.base),
        None,
        cookie.to_vec(),
        None,
    )
    .await
}

/// A raw GET: status, content type and body bytes (for the image route).
async fn review_get_raw(
    rig: &Rig,
    path: &str,
    cookie: &[(&'static str, String)],
) -> (u16, String, Vec<u8>) {
    let url = format!("{}/v1/review{path}", rig.server.base);
    let cookie = cookie[0].1.clone();
    tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let mut response = agent.get(&url).header("cookie", &cookie).call().unwrap();
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let bytes = response.body_mut().read_to_vec().unwrap();
        (status, content_type, bytes)
    })
    .await
    .unwrap()
}

/// CSP, nosniff and cache-control of a review GET.
async fn review_get_headers(
    rig: &Rig,
    path: &str,
    cookie: &[(&'static str, String)],
) -> (String, String, String) {
    let url = format!("{}/v1/review{path}", rig.server.base);
    let cookie = cookie[0].1.clone();
    tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let response = agent.get(&url).header("cookie", &cookie).call().unwrap();
        let h = |n: &str| {
            response
                .headers()
                .get(n)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned()
        };
        (
            h("content-security-policy"),
            h("x-content-type-options"),
            h("cache-control"),
        )
    })
    .await
    .unwrap()
}

async fn framed_submission(rig: &Rig, redact: &[usize]) -> (String, Vec<Shot>) {
    let shots = scheduled_shots();
    let (chain, token) = framed_device(rig, &shots).await;
    let bundle = framed_bundle(&chain, entries(&shots, redact));
    let id = submit(rig, &token, &archive_of(&bundle, &files(&shots, redact))).await;
    (id, shots)
}

#[tokio::test]
async fn every_review_read_route_is_reviewer_session_gated() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (id, shots) = framed_submission(&rig, &[]).await;
    let frame = &shots[0].record.frame_id;
    let paths = [
        "/submissions".to_owned(),
        format!("/submissions/{id}"),
        format!("/submissions/{id}/timeline"),
        format!("/submissions/{id}/frames"),
        format!("/submissions/{id}/frames/{frame}"),
    ];
    let (_, device_token, _) = rig.paired(2).await;
    for path in &paths {
        let anon = review_get(&rig, path, &[]).await;
        assert_eq!(anon.status, 401, "{path}");
        // A valid device bearer token (of a listed reviewer) opens nothing.
        let device = http(
            "GET",
            format!("{}/v1/review{path}", rig.server.base),
            Some(device_token.clone()),
            vec![],
            None,
        )
        .await;
        assert_eq!(device.status, 401, "{path}");
    }
    let cookie = reviewer_cookie(&rig).await;
    for path in &paths {
        let ok = review_get(&rig, path, &cookie).await;
        assert_eq!(ok.status, 200, "{path}: {}", ok.body);
    }
}

#[tokio::test]
async fn the_frame_index_is_stored_at_complete_from_the_verified_bundle() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (id, shots) = framed_submission(&rig, &[1]).await;
    let rows: Vec<(String, String, i64, String, String)> = sqlx::query_as(
        "SELECT frame_id, frame_hash, captured_at_ms, trigger, state FROM submission_frames
         WHERE bundle_id = $1 ORDER BY captured_at_ms",
    )
    .bind(&id)
    .fetch_all(&rig.server.pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), shots.len());
    for (row, shot) in rows.iter().zip(&shots) {
        assert_eq!(row.0, shot.record.frame_id);
        assert_eq!(row.1, shot.record.frame_hash);
        assert_eq!(row.2, shot.record.captured_at_ms as i64);
        assert_eq!(row.3, "scheduled");
    }
    assert_eq!(rows[1].4, "redacted");
    assert_eq!(rows[0].4, "available");
}

#[tokio::test]
async fn a_failed_verification_indexes_no_frames() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 4, honest_buckets);
    rig.anchor(&token, &chain, 0..4, 30_000, 0).await;
    let bad = submit(
        &rig,
        &token,
        &bundle_bytes(&chain, 4, Some(vec![bucket(T0, 60)])),
    )
    .await;
    assert_ne!(decision(&rig, &bad).await.failure, None);
    let none: i64 = sqlx::query_scalar("SELECT count(*) FROM submission_frames")
        .fetch_one(&rig.server.pool)
        .await
        .unwrap();
    assert_eq!(none, 0);

    // The reviewer still sees the failed bundle, with its failure and no Frames.
    let cookie = reviewer_cookie(&rig).await;
    let list = review_get(&rig, "/submissions", &cookie).await;
    let list: Value = serde_json::from_str(&list.body).unwrap();
    let rows = list["submissions"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["bundle_id"], bad.as_str());
    assert_eq!(rows[0]["colour"], "red");
    assert!(rows[0]["failure"].is_string());
    let index = review_get(&rig, &format!("/submissions/{bad}/frames"), &cookie).await;
    let index: Value = serde_json::from_str(&index.body).unwrap();
    assert!(index["frames"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn the_submissions_list_is_capped_and_pages_deterministically() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let mut ids = vec![];
    for n in 1..=3 {
        let (key, token, _) = rig.paired(n).await;
        let chain = seal_chain(key, 4, honest_buckets);
        rig.anchor(&token, &chain, 0..4, 30_000, 0).await;
        ids.push(submit(&rig, &token, &bundle_bytes(&chain, 4, None)).await);
    }
    let cookie = reviewer_cookie(&rig).await;
    let page = |q: &'static str| {
        let (rig, cookie) = (&rig, &cookie);
        async move {
            let r = review_get(rig, &format!("/submissions{q}"), cookie).await;
            assert_eq!(r.status, 200, "{q}: {}", r.body);
            serde_json::from_str::<Value>(&r.body).unwrap()
        }
    };
    let ids_of = |v: &Value| -> Vec<String> {
        v["submissions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["bundle_id"].as_str().unwrap().to_owned())
            .collect()
    };
    let all = page("").await;
    assert_eq!(all["limit"], 50);
    let all_ids = ids_of(&all);
    assert_eq!(all_ids.len(), 3);
    let first = page("?limit=2").await;
    assert_eq!(ids_of(&first), all_ids[..2]);
    assert_eq!(first["next_offset"], 2);
    let second = page("?limit=2&offset=2").await;
    assert_eq!(ids_of(&second), all_ids[2..]);
    assert!(second["next_offset"].is_null());
    // The hard maximum and the floor.
    assert_eq!(page("?limit=100000").await["limit"], 200);
    assert_eq!(page("?limit=0").await["limit"], 1);
}

#[tokio::test]
async fn the_list_report_timeline_and_index_read_back_without_raw_content() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (id, shots) = framed_submission(&rig, &[1]).await;
    let cookie = reviewer_cookie(&rig).await;

    let list = review_get(&rig, "/submissions", &cookie).await;
    let list: Value = serde_json::from_str(&list.body).unwrap();
    let rows = list["submissions"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row["bundle_id"], id.as_str());
    assert_eq!(row["colour"], "green");
    assert_eq!(row["verdict_state"], "unreviewed");
    assert_eq!(row["pin_count"], 0);
    assert!(row["reasons"].is_array());
    // The honest fixture: 4 windows x 2 minutes, Human Active 40 + 30 and 20 s of
    // Agent Compute per minute.
    assert_eq!(row["submitted_sec"], WINDOWS * (70 + 2 * 20));

    // Filters: colour, unreviewed.
    for (query, count) in [
        ("?colour=green", 1),
        ("?colour=red", 0),
        ("?colour=yellow", 0),
        ("?unreviewed=true", 1),
        ("?colour=green&unreviewed=true", 1),
        ("?unreviewed=false", 1),
    ] {
        let r = review_get(&rig, &format!("/submissions{query}"), &cookie).await;
        assert_eq!(r.status, 200, "{query}: {}", r.body);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["submissions"].as_array().unwrap().len(), count, "{query}");
    }
    let bad = review_get(&rig, "/submissions?colour=purple", &cookie).await;
    assert_eq!(bad.status, 422);

    let report = review_get(&rig, &format!("/submissions/{id}"), &cookie).await;
    let report: Value = serde_json::from_str(&report.body).unwrap();
    assert_eq!(report["colour"], "green");
    assert!(report["pins"].is_array());
    assert_eq!(report["flags"]["repo_visibility_changed"], false);
    assert_eq!(report["verdict_state"], "unreviewed");
    assert!(report["engine_id"].is_string());

    let timeline = review_get(&rig, &format!("/submissions/{id}/timeline"), &cookie).await;
    let timeline: Value = serde_json::from_str(&timeline.body).unwrap();
    assert_eq!(timeline["timeline_marks_integrity"], "unsigned");
    assert_eq!(timeline["minutes"].as_array().unwrap().len(), 8);

    let index = review_get(&rig, &format!("/submissions/{id}/frames"), &cookie).await;
    let index: Value = serde_json::from_str(&index.body).unwrap();
    let frames = index["frames"].as_array().unwrap();
    assert_eq!(frames.len(), shots.len());
    assert_eq!(frames[0]["state"], "available");
    assert_eq!(frames[1]["state"], "redacted");
    assert_eq!(frames[1]["badge"], "REDACTED_BY_USER");
    assert_eq!(frames[0]["frame_hash"], shots[0].record.frame_hash.as_str());
    assert_eq!(frames[0]["trigger"], "scheduled");

    // Canary: nothing from the heartbeat's Project metadata (paths, OS
    // username) appears in any review payload.
    for path in [
        "/submissions".to_owned(),
        format!("/submissions/{id}"),
        format!("/submissions/{id}/timeline"),
        format!("/submissions/{id}/frames"),
    ] {
        let r = review_get(&rig, &path, &cookie).await;
        for canary in ["/home/u/demo", "~/demo", "os_username"] {
            assert!(!r.body.contains(canary), "{path} leaks {canary}");
        }
    }
    let unknown = review_get(&rig, "/submissions/nope", &cookie).await;
    assert_eq!(unknown.status, 404);
}

#[tokio::test]
async fn a_frame_is_served_only_after_its_hash_is_rechecked() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (id, shots) = framed_submission(&rig, &[1]).await;
    let cookie = reviewer_cookie(&rig).await;
    let path = |n: usize| format!("/submissions/{id}/frames/{}", shots[n].record.frame_id);

    // Verified: the stored pixels, as an image.
    let (status, content_type, bytes) = review_get_raw(&rig, &path(0), &cookie).await;
    assert_eq!((status, content_type.as_str()), (200, "image/webp"));
    assert_eq!(bytes, shots[0].webp);
    let headers = review_get_headers(&rig, &path(0), &cookie).await;
    assert_eq!(headers.0, "default-src 'none'; sandbox");
    assert_eq!(headers.1, "nosniff");
    assert_eq!(headers.2, "no-store");

    // A user Redaction is a badge, never pixels.
    let redacted = review_get(&rig, &path(1), &cookie).await;
    assert_eq!(redacted.status, 200);
    let v: Value = serde_json::from_str(&redacted.body).unwrap();
    assert_eq!(v["state"], "REDACTED_BY_USER");

    let missing = review_get(&rig, &format!("/submissions/{id}/frames/1-00"), &cookie).await;
    assert_eq!(missing.status, 404);

    // Tampering with the stored blob (a well-formed archive of the same
    // bundle whose Frame 0 pixels are another image) is `frame_unverified`.
    let stored = rig
        ._blobs
        .path()
        .join(format!("bundles/{id}.traction-bundle"));
    let honest = std::fs::read(&stored).unwrap();
    let opened = traction_core::open_bundle(
        &honest,
        &traction_core::ArchiveLimits::for_blob_max(64 << 20),
    )
    .unwrap();
    let swapped: Vec<(String, Vec<u8>, Vec<u8>)> = shots
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != 1)
        .map(|(i, s)| {
            let webp = if i == 0 {
                WEBPS[1].to_vec()
            } else {
                s.webp.clone()
            };
            (s.record.frame_id.clone(), webp, s.salt.clone())
        })
        .collect();
    std::fs::write(&stored, archive_of(&opened.bundle, &swapped)).unwrap();
    let (status, content_type, bytes) = review_get_raw(&rig, &path(0), &cookie).await;
    assert_eq!(status, 409);
    assert!(
        content_type.starts_with("application/json"),
        "{content_type}"
    );
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["state"], "frame_unverified");
    assert!(!bytes.windows(4).any(|w| w == b"RIFF"), "no image bytes");
    // An intact Frame from the changed archive is also withheld.
    let (status, _, bytes) = review_get_raw(&rig, &path(2), &cookie).await;
    assert_eq!(status, 409);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["state"],
        "frame_unverified"
    );

    // A missing blob is `frame_unverified` too.
    std::fs::remove_file(&stored).unwrap();
    let (status, _, bytes) = review_get_raw(&rig, &path(0), &cookie).await;
    assert_eq!(status, 409);
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["state"], "frame_unverified");
}

#[tokio::test]
async fn expiry_badges_match_the_verification_report() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let mut shots = scheduled_shots();
    shots.truncate(2);
    let (chain, token) = framed_device(&rig, &shots).await;
    let mut frames = entries(&shots, &[0, 1]);
    for frame in &mut frames {
        frame.reason = Some(RedactionReason::Expired);
    }
    // The first Frame reaches retention at export. The second reaches it
    // only at verification, so the signed export time keeps it too young.
    let exported_at_ms = shots[0].record.captured_at_ms + VAULT_RETENTION_MS;
    rig.now.store(
        shots[1].record.captured_at_ms + VAULT_RETENTION_MS,
        Ordering::SeqCst,
    );
    let bundle = framed_bundle_at(&chain, frames, exported_at_ms);
    let id = submit(&rig, &token, &archive_of(&bundle, &[])).await;
    let cookie = reviewer_cookie(&rig).await;

    let report = review_get(&rig, &format!("/submissions/{id}"), &cookie).await;
    assert_eq!(report.status, 200, "{}", report.body);
    let report: Value = serde_json::from_str(&report.body).unwrap();
    let verification = &report["verification"];
    assert!(verification["failure"].is_null());
    assert_eq!(verification["frame_count"], 2);
    assert_eq!(verification["redacted_owner_pct"], 50.0);
    assert_eq!(verification["expired_pct"], 50.0);
    assert_eq!(verification["expired_claims_too_young"], 1);

    let index = review_get(&rig, &format!("/submissions/{id}/frames"), &cookie).await;
    assert_eq!(index.status, 200, "{}", index.body);
    let index: Value = serde_json::from_str(&index.body).unwrap();
    let frames = index["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 2);
    for ((frame, shot), badge) in frames
        .iter()
        .zip(&shots)
        .zip(["EXPIRED", "REDACTED_BY_USER"])
    {
        assert_eq!(frame["frame_id"], shot.record.frame_id.as_str());
        assert_eq!(frame["badge"], badge);
        let path = format!("/submissions/{id}/frames/{}", shot.record.frame_id);
        let reply = review_get(&rig, &path, &cookie).await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        let body: Value = serde_json::from_str(&reply.body).unwrap();
        assert_eq!(body["state"], badge);
    }
}

// ---- Step 5b, ticket 10: the review page's first paint and view data -----

async fn page_get(rig: &Rig, id: &str, cookie: &[(&'static str, String)]) -> Reply {
    http(
        "GET",
        format!("{}/review/submissions/{id}", rig.server.base),
        None,
        cookie.to_vec(),
        None,
    )
    .await
}

#[tokio::test]
async fn the_review_page_has_its_top_pin_in_the_first_paint_markup() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = stretch_chain(key);
    rig.anchor(&token, &chain, 0..40, 30_000, 0).await;
    let id = submit(&rig, &token, &bundle_bytes(&chain, 40, None)).await;
    let a = audit(&rig, &id).await;
    let top = &a.pins[0];
    assert_eq!(top["minutes"], 49);

    // Gated: anonymous and a device bearer token are refused.
    assert_eq!(page_get(&rig, &id, &[]).await.status, 401);
    let (_, device_token, _) = rig.paired(2).await;
    let device = http(
        "GET",
        format!("{}/review/submissions/{id}", rig.server.base),
        Some(device_token),
        vec![],
        None,
    )
    .await;
    assert_eq!(device.status, 401);

    let cookie = reviewer_cookie(&rig).await;
    let page = page_get(&rig, &id, &cookie).await;
    assert_eq!(page.status, 200, "{}", page.body);
    // No script ran: the ranked pin list is already markup, top pin first.
    let first = page
        .body
        .find("<li class=\"pin pin-yellow\"")
        .expect("top pin");
    let first_end = page.body[first..].find("</li>").unwrap();
    let li = &page.body[first..first + first_end];
    assert!(li.contains("zero_change_stretch"), "{li}");
    assert!(li.contains("49 min"), "{li}");
    assert!(
        li.contains(&format!("data-start-ms=\"{}\"", top["start_ms"])),
        "{li}"
    );
    assert!(
        li.contains(&format!("data-end-ms=\"{}\"", top["end_ms"])),
        "{li}"
    );
    assert_eq!(page.body.matches("<li class=\"pin ").count(), a.pins.len());
    assert!(page.body.contains("<code>zero_change_stretch</code>"));
    assert!(page.body.contains("/review/app.js"));
    let offer = format!(
        "<a id=\"corresponding-source\" href=\"{}\">Corresponding source</a>",
        traction_server::flamegraph::escape(env!("TRACTION_SOURCE_URL"))
    );
    assert_eq!(page.body.matches(&offer).count(), 1);
    // The source offer is navigational. Assets stay local and scripts external.
    let page_without_offer = page.body.replacen(&offer, "", 1);
    for banned in ["http://", "https://", "<script>", "onclick=", "javascript:"] {
        assert!(
            !page_without_offer.contains(banned),
            "page contains {banned}"
        );
    }
    for canary in ["/home/u/demo", "~/demo", "os_username"] {
        assert!(!page.body.contains(canary));
    }

    // The change track reads the signed `file_mutations` of each minute.
    let view = review_get(&rig, &format!("/submissions/{id}/view"), &cookie).await;
    let view: Value = serde_json::from_str(&view.body).unwrap();
    let rows = view["series"]["minutes"].as_array().unwrap();
    assert_eq!(rows.len(), 80);
    assert_eq!(rows[30]["file_mutations"], 1);
    assert_eq!(rows[0]["file_mutations"], 0);

    // A clean submission shows no pin and says so.
    let rig2 = rig_with(&url, None).await;
    let (key, token, _) = rig2.paired(1).await;
    let chain = seal_chain(key, 4, honest_buckets);
    rig2.anchor(&token, &chain, 0..4, 30_000, 0).await;
    let clean = submit(&rig2, &token, &bundle_bytes(&chain, 4, None)).await;
    let cookie = reviewer_cookie(&rig2).await;
    let page = page_get(&rig2, &clean, &cookie).await;
    assert_eq!(page.status, 200);
    assert!(!page.body.contains("pin-list"));
    assert!(
        page.body
            .contains("0 findings. Traction found nothing to flag.")
    );
    assert_eq!(page_get(&rig2, "nope", &cookie).await.status, 404);
}

#[tokio::test]
async fn the_view_carries_series_strip_and_frames_with_unsigned_labelled() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (id, shots) = framed_submission(&rig, &[1]).await;
    let path = format!("/submissions/{id}/view");
    assert_eq!(review_get(&rig, &path, &[]).await.status, 401);
    let (_, device_token, _) = rig.paired(2).await;
    let device = http(
        "GET",
        format!("{}/v1/review{path}", rig.server.base),
        Some(device_token),
        vec![],
        None,
    )
    .await;
    assert_eq!(device.status, 401);

    let cookie = reviewer_cookie(&rig).await;
    let reply = review_get(&rig, &path, &cookie).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let v: Value = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(v["report"]["colour"], "green");
    let series = &v["series"];
    assert_eq!(series["unsigned_label"], "unsigned");
    let rows = series["minutes"].as_array().unwrap();
    assert_eq!(rows.len(), 8);
    assert!(rows.iter().all(|r| r["human_sec"].as_i64().unwrap() <= 60));
    assert!(rows.iter().all(|r| r["unsigned"]["label"] == "unsigned"));
    assert!(series["strip"]["telemetry_tier"].is_string());
    let frames = v["frames"].as_array().unwrap();
    assert_eq!(frames.len(), shots.len());
    assert_eq!(frames[1]["badge"], "REDACTED_BY_USER");
    for canary in ["/home/u/demo", "~/demo", "os_username"] {
        assert!(!reply.body.contains(canary), "view leaks {canary}");
    }
}

#[tokio::test]
async fn an_alias_submission_exports_its_original_repo_even_after_relinking() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, device) = rig.paired(1).await;
    let owner: String = sqlx::query_scalar("SELECT user_id FROM devices WHERE id = $1")
        .bind(device)
        .fetch_one(&rig.server.pool)
        .await
        .unwrap();
    let other = format!("dir:{}", "b".repeat(64));
    sqlx::query("UPDATE linked_repos SET project_id = $2 WHERE user_id = $1")
        .bind(&owner)
        .bind(&other)
        .execute(&rig.server.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO project_aliases VALUES ($1, $2, $3, 1)")
        .bind(&owner)
        .bind(PROJECT)
        .bind(&other)
        .execute(&rig.server.pool)
        .await
        .unwrap();
    let chain = seal_chain(key, 4, honest_buckets);
    rig.anchor(&token, &chain, 0..4, 30_000, 0).await;
    let id = submit(&rig, &token, &bundle_bytes(&chain, 4, None)).await;
    // A new direct link takes precedence for future submissions.
    sqlx::query(
        "INSERT INTO linked_repos (user_id, project_id, github_repo_id, full_name,
                                   installation_id, linked_at_ms, repo_private, checked_at_ms)
         VALUES ($1, $2, 999, 'other/repo', 4242, 1, FALSE, 1)",
    )
    .bind(&owner)
    .bind(PROJECT)
    .execute(&rig.server.pool)
    .await
    .unwrap();
    let cookie = reviewer_cookie(&rig).await;
    let path = format!("/submissions/{id}/export");
    let reply = review_get(&rig, &path, &cookie).await;
    assert_eq!(reply.status, 200);
    let exported: Value = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(
        exported["repo_url"],
        "https://github.com/octocat/Hello-World"
    );

    *rig.fake.state.repo_private.lock().unwrap() = true;
    let reply = review_get(&rig, &path, &cookie).await;
    assert_eq!(reply.status, 200);
    let exported: Value = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(exported["repo_url"], Value::Null);
}

#[tokio::test]
async fn timeline_and_claim_use_only_the_verified_device_minutes_after_merge() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (a, a_token, _) = rig.paired(1).await;
    let (_, _, b_device) = rig.paired(2).await;
    let chain = seal_chain(a, 1, |start| {
        let mut b = bucket(start, 60);
        b.agent_compute_sec = 0;
        b.idle_autonomous_sec = 0;
        vec![b]
    });
    rig.anchor(&a_token, &chain, 0..1, 30_000, 0).await;
    let other = format!("dir:{}", "b".repeat(64));
    sqlx::query(
        "INSERT INTO work_buckets (user_id, device_id, project_id, minute_start_ms, ruleset_id,
             human_active_sec, agent_compute_sec, idle_autonomous_sec, permission_wait_ms,
             commits_human, commits_agent, injected_hid_detected, auto_approver_suspected,
             telemetry_tier, tier_limited, axis_steering, axis_specificity, axis_friction,
             axis_comfort_delta, verified_struggle, struggle_credit_sec, late_anchor, offline_buffered)
         SELECT user_id, $1, $2, minute_start_ms, ruleset_id,
             human_active_sec, agent_compute_sec, idle_autonomous_sec, permission_wait_ms,
             commits_human, commits_agent, injected_hid_detected, auto_approver_suspected,
             telemetry_tier, tier_limited, axis_steering, axis_specificity, axis_friction,
             axis_comfort_delta, verified_struggle, struggle_credit_sec, late_anchor, offline_buffered
         FROM work_buckets WHERE project_id = $3",
    ).bind(&b_device).bind(&other).bind(PROJECT).execute(&rig.server.pool).await.unwrap();
    sqlx::query(
        "INSERT INTO activity_rollups (user_id, device_id, window_start_ms, ruleset_id,
             minutes_observed, share_ide, share_terminal, share_browser, share_ai_desktop,
             share_other, switch_rate_milli, mean_cadence_entropy_milli, injected_ratio_milli, telemetry_tier)
         SELECT user_id, $1, window_start_ms, ruleset_id,
             minutes_observed, share_ide, share_terminal, share_browser, share_ai_desktop,
             share_other, switch_rate_milli, mean_cadence_entropy_milli, 990, telemetry_tier
         FROM activity_rollups",
    ).bind(&b_device).execute(&rig.server.pool).await.unwrap();
    let id = submit(&rig, &a_token, &bundle_bytes(&chain, 1, None)).await;
    let cookie = reviewer_cookie(&rig).await;
    let report = review_get(&rig, &format!("/submissions/{id}"), &cookie).await;
    let report: Value = serde_json::from_str(&report.body).unwrap();
    assert_eq!(report["submitted_sec"], 30);

    // Live rows and alias relationships may change after completion.
    sqlx::query("UPDATE work_buckets SET human_active_sec = 0, struggle_credit_sec = 0")
        .execute(&rig.server.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO project_aliases SELECT user_id, $1, $2, 1 FROM devices WHERE id = $3")
        .bind(&other)
        .bind(PROJECT)
        .bind(&b_device)
        .execute(&rig.server.pool)
        .await
        .unwrap();
    let path = format!(
        "/submissions/{id}/view?from_ms={}&to_ms={}",
        T0 - WINDOW,
        T0 + 2 * WINDOW
    );
    let view = review_get(&rig, &path, &cookie).await;
    assert_eq!(view.status, 200, "{}", view.body);
    let view: Value = serde_json::from_str(&view.body).unwrap();
    let minutes = view["series"]["minutes"].as_array().unwrap();
    assert_eq!(minutes.len(), 1);
    assert_eq!(minutes[0]["minute_start_ms"], T0);
    assert_eq!(minutes[0]["human_sec"], 30);
    assert_eq!(minutes[0]["agent_compute_sec"], 0);
    assert_eq!(
        view["series"]["strip"]["hid_injection_ratio_milli"],
        serde_json::json!(rollup(T0).injected_ratio_milli)
    );
}

#[tokio::test]
async fn the_reviewer_timeline_validates_ranges_and_can_page_past_seven_days() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let chain = seal_chain(key, 1, honest_buckets);
    rig.anchor(&token, &chain, 0..1, 30_000, 0).await;
    let id = submit(&rig, &token, &bundle_bytes(&chain, 1, None)).await;
    // Seed a sparse snapshot to isolate the review paging behaviour.
    let later = T0 + 9 * 24 * 60 * 60_000;
    sqlx::query(
        "UPDATE submission_audits SET timeline = jsonb_build_array(timeline->0,
            jsonb_set(timeline->1, '{minute_start_ms}', to_jsonb($2::bigint))) WHERE bundle_id = $1",
    ).bind(&id).bind(later as i64).execute(&rig.server.pool).await.unwrap();
    let cookie = reviewer_cookie(&rig).await;
    let path = format!("/submissions/{id}/view");
    let first = review_get(&rig, &path, &cookie).await;
    let first: Value = serde_json::from_str(&first.body).unwrap();
    assert_eq!(first["extent"]["to_ms"], later + 60_000);
    assert_eq!(first["series"]["minutes"].as_array().unwrap().len(), 1);
    let late = review_get(&rig, &format!("{path}?from_ms={later}"), &cookie).await;
    let late: Value = serde_json::from_str(&late.body).unwrap();
    assert_eq!(late["series"]["minutes"][0]["minute_start_ms"], later);
    for path in [
        format!("{path}?from_ms={}", u64::MAX),
        format!("{path}?from_ms=60000&to_ms=0"),
        "/submissions?offset=9223372036854775807".into(),
    ] {
        let reply = review_get(&rig, &path, &cookie).await;
        assert_eq!(reply.status, 422, "{path}: {}", reply.body);
    }
}

#[tokio::test]
async fn frame_routes_withhold_other_projects_and_shared_windows() {
    let Some(url) = database_url() else { return };
    let rig = rig(&url).await;
    let (key, token, _) = rig.paired(1).await;
    let other = format!("dir:{}", "b".repeat(64));
    let shots: Vec<Shot> = (0..3)
        .map(|i| {
            let captured = T0 + i * WINDOW + 10_000;
            let webp = varied_webp(i as usize);
            let salt = vec![i as u8; 16];
            Shot {
                record: FrameRecord {
                    frame_id: frame_id(captured, 0).unwrap(),
                    frame_hash: frame_hash_hex(&webp, &salt),
                    captured_at_ms: captured,
                    trigger: FrameTrigger::ToolFail,
                    scheduled_at_ms: None,
                    nonce_id: None,
                },
                webp,
                salt,
            }
        })
        .collect();
    let records = shots.iter().map(|s| s.record.clone()).collect::<Vec<_>>();
    let chain = seal_chain_framed(
        key,
        3,
        |start| {
            let mut other_bucket = bucket(start + 60_000, 20);
            other_bucket.project_id.clone_from(&other);
            match (start - T0) / WINDOW {
                0 => honest_buckets(start),
                1 => vec![other_bucket],
                _ => vec![bucket(start, 40), other_bucket],
            }
        },
        &records,
    );
    rig.anchor(&token, &chain, 0..3, 30_000, 0).await;
    let bundle = framed_bundle(&chain, entries(&shots, &[]));
    assert_eq!(
        bundle
            .frames
            .iter()
            .filter(|f| f.reason == Some(RedactionReason::OutOfScope))
            .count(),
        2
    );
    let id = submit(&rig, &token, &archive_of(&bundle, &files(&shots, &[1, 2]))).await;
    let cookie = reviewer_cookie(&rig).await;
    let index = review_get(&rig, &format!("/submissions/{id}/frames"), &cookie).await;
    let index: Value = serde_json::from_str(&index.body).unwrap();
    assert_eq!(index["frames"].as_array().unwrap().len(), 1);
    assert_eq!(index["frames"][0]["frame_id"], shots[0].record.frame_id);
    for shot in &shots[1..] {
        let path = format!("/submissions/{id}/frames/{}", shot.record.frame_id);
        assert_eq!(review_get(&rig, &path, &cookie).await.status, 404);
    }
}
