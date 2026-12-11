//! The Audit Bundle (`docs/protocol.md` section 5): one Project's rows, every
//! chain the device holds, the Frame entries of the exported windows
//! (`bundle_schema: 2`) and a manifest signed with the current Device Signing
//! Key. Pure: the daemon loads rows, links and Frames from SQLite and the
//! Vault and calls [`build_bundle`]; the `verify` CLI and the server call
//! [`verify_bundle`] (or [`open_bundle`] then [`verify_opened`]) on either
//! container, bare JSON or the `.traction-bundle` archive.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::archive::{ArchiveLimits, FrameFiles, is_archive, read_archive};
use super::{
    ChainError, ChainLink, DeviceSigningKey, FrameRecord, KeyId, KeyedChain, RowScope, RowSet,
    TAG_MANIFEST, VerifyPolicy, VerifyingKeyHex, canon, digest_hex, sign_manifest, verify_chains,
    verify_manifest,
};
use crate::{ActivityRollup, CommitObservation, TRACTION_RULES_1, WorkBucket};

/// The `bundle_schema` this build writes (Frames filled; Step 3c).
pub const BUNDLE_SCHEMA: u32 = 2;
/// The frame-less Step 3a schema, still read.
pub const BUNDLE_SCHEMA_V1: u32 = 1;

/// Vault retention (S2, Q11): Frames' pixels expire 45 days after capture.
/// The daemon's `VAULT_RETENTION` is this value; the verifier believes a
/// `reason: "expired"` claim only for Frames captured at least this long
/// before the earlier of export and trusted verification.
pub const VAULT_RETENTION_MS: u64 = 45 * 24 * 60 * 60 * 1000;

/// Whether a Frame claiming expiry is too young to have reached Vault retention.
/// Without a trusted verification time, the claim earns no age allowance.
pub fn expired_claim_too_young(
    captured_at_ms: u64,
    exported_at_ms: u64,
    verified_at_ms: Option<u64>,
) -> bool {
    let age_at_ms = exported_at_ms.min(verified_at_ms.unwrap_or(0));
    age_at_ms.saturating_sub(captured_at_ms) < VAULT_RETENTION_MS
}

/// Why an exported Frame carries no pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RedactionReason {
    /// A user Redaction, a hand-deleted or an undecryptable Vault file.
    User,
    /// Vault retention deleted the pixels (`pixels_state = expired`).
    Expired,
    /// The window belongs to another Project, multiple Projects or no Project.
    OutOfScope,
}

/// One Frame of the exported windows: its signed record and whether its
/// files ship. `redacted: false` has `reason: null` and both files;
/// `redacted: true` has a reason and no files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameEntry {
    pub record: FrameRecord,
    pub redacted: bool,
    pub reason: Option<RedactionReason>,
}

impl FrameEntry {
    fn consistent(&self) -> bool {
        self.redacted == self.reason.is_some()
    }
}

/// One key's chain: its self-asserted public key and every link, genesis to
/// tip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleChain {
    pub public_key: String,
    pub links: Vec<ChainLink>,
}

/// The chain tip a manifest commits to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestTip {
    pub key_id: KeyId,
    pub seq: u64,
    pub entry_hash: String,
}

/// The signed part of the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestBody {
    pub bundle_schema: u32,
    pub project_id: String,
    /// Step 5 fills this.
    pub linked_repo: Option<String>,
    /// The current (signing) key.
    pub key_id: KeyId,
    pub public_key: String,
    pub chain_count: usize,
    pub key_ids: Vec<KeyId>,
    pub first_window_ms: u64,
    pub tip: ManifestTip,
    pub link_count: usize,
    pub bucket_count: usize,
    pub ruleset_ids: Vec<String>,
    pub exported_at_ms: u64,
    /// `SHA-256(TAG_MANIFEST || canonical_json(chains))`, in hex.
    pub chains_digest: String,
    /// Schema 2: `SHA-256(TAG_MANIFEST || canonical_json(frames))`, in hex.
    /// Absent (not `null`) in schema 1, so 3a signatures are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames_digest: Option<String>,
    /// Schema 2: Frame entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_count: Option<usize>,
    /// Schema 2: entries with `reason: "user"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redacted_count: Option<usize>,
    /// Schema 2: entries with `reason: "expired"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expired_count: Option<usize>,
}

/// A manifest body plus its signature (`"signature"` sits beside the body
/// fields in the JSON).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub body: ManifestBody,
    pub signature: String,
}

impl Manifest {
    fn body_value(&self) -> Value {
        serde_json::to_value(&self.body).expect("manifest body serializes")
    }
}

impl Serialize for Manifest {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut value = self.body_value();
        if let Some(map) = value.as_object_mut() {
            map.insert(
                "signature".to_owned(),
                Value::String(self.signature.clone()),
            );
        }
        value.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Manifest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut value = Value::deserialize(deserializer)?;
        let signature = value
            .as_object_mut()
            .and_then(|map| map.remove("signature"))
            .and_then(|s| s.as_str().map(str::to_owned))
            .ok_or_else(|| serde::de::Error::custom("manifest has no signature"))?;
        let body = ManifestBody::deserialize(value).map_err(serde::de::Error::custom)?;
        Ok(Self { body, signature })
    }
}

/// One Project's rows: Work Buckets and, per window, commit object ids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectRowsSection {
    pub work_buckets: Vec<WorkBucket>,
    /// Window start (ms) -> sorted, de-duplicated commit object ids.
    pub commit_oids: BTreeMap<u64, Vec<String>>,
}

/// Device-wide Activity Rollups (counts only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceRowsSection {
    pub activity_rollups: Vec<ActivityRollup>,
}

/// The Audit Bundle (`bundle.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditBundle {
    pub manifest: Manifest,
    pub chains: Vec<BundleChain>,
    pub project_rows: ProjectRowsSection,
    pub device_rows: DeviceRowsSection,
    /// Schema 2: every Frame of the exported windows, sorted by `frame_id`
    /// (empty in schema 1).
    pub frames: Vec<FrameEntry>,
}

impl AuditBundle {
    /// The bundle as canonical JSON bytes (sorted keys, no whitespace).
    pub fn to_canonical_bytes(&self) -> Vec<u8> {
        canon(self)
    }
}

/// Why a bundle could not be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BundleBuildError {
    /// The device holds no chain yet.
    NoChains,
    /// The signing key is not the key of the newest chain.
    KeyIsNotCurrent,
}

impl BundleBuildError {
    /// A stable reason code.
    pub fn code(self) -> &'static str {
        match self {
            BundleBuildError::NoChains => "no_chains",
            BundleBuildError::KeyIsNotCurrent => "key_is_not_current",
        }
    }
}

impl std::fmt::Display for BundleBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for BundleBuildError {}

/// What [`build_bundle`] packages. `chains` are ordered by genesis window.
pub struct BundleInput {
    pub project_id: String,
    pub chains: Vec<BundleChain>,
    /// This Project's rows only (the builder drops any other Project's).
    pub work_buckets: Vec<WorkBucket>,
    pub commits: Vec<CommitObservation>,
    pub rollups: Vec<ActivityRollup>,
    /// Every Frame of the chains' windows, as the daemon decided before
    /// export (any order).
    pub frames: Vec<FrameEntry>,
    pub exported_at_ms: u64,
}

/// The manifest's `frames_digest`: `SHA-256(TAG_MANIFEST ||
/// canonical_json(frames))`, in hex, over the entries as listed.
pub fn frames_digest(frames: &[FrameEntry]) -> String {
    digest_hex(TAG_MANIFEST, &frames)
}

fn count_reason(frames: &[FrameEntry], reason: RedactionReason) -> usize {
    frames.iter().filter(|f| f.reason == Some(reason)).count()
}

fn rulesets(chains: &[BundleChain]) -> Vec<String> {
    chains
        .iter()
        .flat_map(|chain| &chain.links)
        .map(|link| link.header.ruleset_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn project_frame_windows(chains: &[BundleChain], project_id: &str) -> BTreeSet<u64> {
    chains
        .iter()
        .flat_map(|chain| &chain.links)
        .filter(|link| link.payload.discloses_frames_to(project_id))
        .map(|link| link.header.window_start_ms)
        .collect()
}

/// Build and sign a bundle. `key` must be the newest chain's key.
pub fn build_bundle(
    key: &DeviceSigningKey,
    input: BundleInput,
) -> Result<AuditBundle, BundleBuildError> {
    let last = input.chains.last().ok_or(BundleBuildError::NoChains)?;
    let first = input.chains.first().ok_or(BundleBuildError::NoChains)?;
    if last.public_key != key.verifying_key().to_hex() {
        return Err(BundleBuildError::KeyIsNotCurrent);
    }
    let tip_link = last.links.last().ok_or(BundleBuildError::NoChains)?;
    let first_link = first.links.first().ok_or(BundleBuildError::NoChains)?;
    let width = TRACTION_RULES_1.activity_rollup_ms;
    let first_window = first_link.header.window_start_ms;
    let sealed_windows: BTreeSet<u64> = input
        .chains
        .iter()
        .flat_map(|chain| &chain.links)
        .map(|link| link.header.window_start_ms)
        .collect();
    let sealed = |time: u64| sealed_windows.contains(&(time / width * width));

    let mut work_buckets: Vec<WorkBucket> = input
        .work_buckets
        .into_iter()
        .filter(|b| b.project_id == input.project_id && sealed(b.minute_start_ms))
        .collect();
    work_buckets.sort_by_key(|b| b.minute_start_ms);
    let mut commit_oids: BTreeMap<u64, Vec<String>> = BTreeMap::new();
    for commit in input
        .commits
        .iter()
        .filter(|c| c.project_id == input.project_id && sealed(c.observed_ms))
    {
        commit_oids
            .entry(commit.observed_ms / width * width)
            .or_default()
            .push(commit.commit_oid.clone());
    }
    for oids in commit_oids.values_mut() {
        oids.sort();
        oids.dedup();
    }
    let mut activity_rollups: Vec<ActivityRollup> = input
        .rollups
        .into_iter()
        .filter(|r| sealed(r.window_start_ms))
        .collect();
    activity_rollups.sort_by_key(|r| r.window_start_ms);

    let ruleset_ids = rulesets(&input.chains);
    let disclosed = project_frame_windows(&input.chains, &input.project_id);
    let mut frames = input.frames;
    frames.retain(|f| sealed(f.record.captured_at_ms));
    for frame in &mut frames {
        if !disclosed.contains(&frame.record.window_start_ms()) {
            frame.redacted = true;
            frame.reason = Some(RedactionReason::OutOfScope);
        }
    }
    frames.sort_by(|a, b| a.record.frame_id.cmp(&b.record.frame_id));

    let body = ManifestBody {
        bundle_schema: BUNDLE_SCHEMA,
        project_id: input.project_id,
        linked_repo: None,
        key_id: key.key_id(),
        public_key: key.verifying_key().to_hex(),
        chain_count: input.chains.len(),
        key_ids: input
            .chains
            .iter()
            .filter_map(|c| VerifyingKeyHex::parse(&c.public_key).ok())
            .map(|k| k.key_id())
            .collect(),
        first_window_ms: first_window,
        tip: ManifestTip {
            key_id: tip_link.header.key_id.clone(),
            seq: tip_link.header.seq,
            entry_hash: tip_link.entry_hash.clone(),
        },
        link_count: input.chains.iter().map(|c| c.links.len()).sum(),
        bucket_count: work_buckets.len(),
        ruleset_ids,
        exported_at_ms: input.exported_at_ms,
        chains_digest: digest_hex(TAG_MANIFEST, &input.chains),
        frames_digest: Some(frames_digest(&frames)),
        frame_count: Some(frames.len()),
        redacted_count: Some(count_reason(&frames, RedactionReason::User)),
        expired_count: Some(count_reason(&frames, RedactionReason::Expired)),
    };
    let body_value = serde_json::to_value(&body).expect("manifest body serializes");
    let signature = sign_manifest(key, &body_value).expect("manifest body has no floats");
    Ok(AuditBundle {
        manifest: Manifest { body, signature },
        chains: input.chains,
        project_rows: ProjectRowsSection {
            work_buckets,
            commit_oids,
        },
        device_rows: DeviceRowsSection { activity_rollups },
        frames,
    })
}

/// Why a bundle failed to verify.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum BundleError {
    /// The bytes are not a well-formed bundle or archive of a known schema,
    /// or the archive broke a cap or the name allowlist.
    Malformed,
    /// The bundle parsed but failed a manifest or chain check.
    Chain(ChainError),
    /// `frames_digest` or a Frame count does not match the entries.
    ManifestFramesMismatch,
    /// An unredacted entry lacks its WebP or salt file.
    FrameMissing { frame_id: String },
    /// An unredacted entry's files do not hash to its `frame_hash`.
    FrameHashMismatch { frame_id: String },
    /// A Frame file has no unredacted entry.
    FrameUnexpected { frame_id: String },
}

impl BundleError {
    /// A stable reason code.
    pub fn code(&self) -> &'static str {
        match self {
            BundleError::Malformed => "malformed_bundle",
            BundleError::Chain(error) => error.code(),
            BundleError::ManifestFramesMismatch => "manifest_frames_mismatch",
            BundleError::FrameMissing { .. } => "frame_missing",
            BundleError::FrameHashMismatch { .. } => "frame_hash_mismatch",
            BundleError::FrameUnexpected { .. } => "frame_unexpected",
        }
    }

    /// The Frame the error names, when it names one.
    pub fn frame_id(&self) -> Option<&str> {
        match self {
            BundleError::FrameMissing { frame_id }
            | BundleError::FrameHashMismatch { frame_id }
            | BundleError::FrameUnexpected { frame_id } => Some(frame_id),
            _ => None,
        }
    }
}

impl From<ChainError> for BundleError {
    fn from(error: ChainError) -> Self {
        BundleError::Chain(error)
    }
}

impl std::fmt::Display for BundleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for BundleError {}

/// What a reviewer pins or expects when verifying a bundle.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BundlePolicy {
    /// Pinned public keys; `None` is trust on first use.
    pub trusted_keys: Option<Vec<VerifyingKeyHex>>,
    /// A tip learned out of band: `(key_id, seq, entry_hash)`.
    pub expected_tip: Option<(KeyId, u64, String)>,
    /// Trusted verifier or receipt time. Without it an expiry claim earns
    /// no age allowance. The signed export time also bounds the age.
    pub verified_at_ms: Option<u64>,
    /// Caps applied while opening an archive.
    pub limits: ArchiveLimits,
}

/// Which container the bundle came in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BundleContainer {
    /// Bare canonical JSON (`.traction-bundle.json`): Frame records and
    /// entries only, so the Frame file checks cannot run.
    Json,
    /// The `.traction-bundle` archive (`tar.zst`).
    Archive,
}

/// A parsed, not yet verified, bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedBundle {
    pub bundle: AuditBundle,
    pub container: BundleContainer,
    /// `frame_id` -> files found in the archive (empty for JSON).
    pub files: BTreeMap<String, FrameFiles>,
}

impl OpenedBundle {
    /// The verified files of an unredacted Frame: `(webp, salt)`. Only
    /// meaningful after [`verify_opened`] succeeded.
    pub fn frame_files(&self, frame_id: &str) -> Option<(&[u8], &[u8])> {
        let files = self.files.get(frame_id)?;
        Some((files.webp.as_deref()?, files.salt.as_deref()?))
    }
}

/// Frame figures computed from the entries, never from the manifest.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameSummary {
    pub frame_count: usize,
    /// `reason: "user"` entries, plus `"expired"` claims that are too young.
    pub redacted_user: usize,
    /// `reason: "expired"` entries old enough to have expired.
    pub expired: usize,
    /// Advisory `expired_claim_too_young`: `"expired"` entries captured less
    /// than [`VAULT_RETENTION_MS`] before `exported_at_ms`.
    pub expired_claims_too_young: usize,
}

impl FrameSummary {
    fn pct(part: usize, whole: usize) -> f64 {
        if whole == 0 {
            0.0
        } else {
            part as f64 * 100.0 / whole as f64
        }
    }

    /// User redactions as a percentage (0–100) of all Frames.
    pub fn redacted_user_pct(&self) -> f64 {
        Self::pct(self.redacted_user, self.frame_count)
    }

    /// Expired Frames as a percentage (0–100) of all Frames.
    pub fn expired_pct(&self) -> f64 {
        Self::pct(self.expired, self.frame_count)
    }
}

/// What a successful bundle verification found.
#[derive(Debug, Clone, PartialEq)]
pub struct BundleReport {
    pub bundle_schema: u32,
    pub chain: super::ChainReport,
    pub frames: FrameSummary,
    /// Whether each unredacted Frame's files were checked (archive only).
    pub frame_files_checked: bool,
}

/// Parse bundle bytes in either container (zstd archive or bare JSON)
/// under `limits`. Structural checks only; nothing is verified yet.
pub fn open_bundle(bytes: &[u8], limits: &ArchiveLimits) -> Result<OpenedBundle, BundleError> {
    let (json, files, container) = if is_archive(bytes) {
        let contents = read_archive(bytes, limits).map_err(|_| BundleError::Malformed)?;
        (
            contents.bundle_json,
            contents.frames,
            BundleContainer::Archive,
        )
    } else {
        (bytes.to_vec(), BTreeMap::new(), BundleContainer::Json)
    };
    let bundle: AuditBundle = serde_json::from_slice(&json).map_err(|_| BundleError::Malformed)?;
    let opened = OpenedBundle {
        bundle,
        container,
        files,
    };
    check_structure(&opened)?;
    Ok(opened)
}

fn check_structure(opened: &OpenedBundle) -> Result<(), BundleError> {
    let bundle = &opened.bundle;
    let body = &bundle.manifest.body;
    let schema_2_fields = [
        body.frames_digest.is_some(),
        body.frame_count.is_some(),
        body.redacted_count.is_some(),
        body.expired_count.is_some(),
    ];
    let well_formed = match body.bundle_schema {
        BUNDLE_SCHEMA_V1 => bundle.frames.is_empty() && schema_2_fields.iter().all(|f| !f),
        BUNDLE_SCHEMA => {
            schema_2_fields.iter().all(|f| *f)
                && bundle.frames.iter().all(FrameEntry::consistent)
                && bundle
                    .frames
                    .windows(2)
                    .all(|w| w[0].record.frame_id < w[1].record.frame_id)
        }
        _ => false,
    };
    if !well_formed
        || ((body.bundle_schema == BUNDLE_SCHEMA_V1 || opened.container == BundleContainer::Json)
            && !opened.files.is_empty())
    {
        return Err(BundleError::Malformed);
    }
    Ok(())
}

/// [`open_bundle`] then [`verify_opened`].
pub fn verify_bundle(bytes: &[u8], policy: &BundlePolicy) -> Result<BundleReport, BundleError> {
    verify_opened(&open_bundle(bytes, &policy.limits)?, policy)
}

/// Verify an opened bundle, in this order (first failure wins):
///
/// 1. the manifest signature under its own key (`manifest_signature_invalid`);
/// 2. the manifest names what it ships: `chain_count`/`key_ids`
///    (`manifest_chains_mismatch`), then `frames_digest` and the three Frame
///    counts against the entries (`manifest_frames_mismatch`);
/// 3. [`verify_chains`] over this Project's rows and the Frame records per
///    window (empty for schema 1), pinned to the manifest tip;
/// 4. the manifest's other counts and digests (`manifest_chains_mismatch`),
///    the verified tip signer and any external pin;
/// 5. every Frame is in a sealed window and has the correct disclosure state;
/// 6. archive only: every unredacted entry has both files hashing to its
///    `frame_hash` (`frame_missing`, `frame_hash_mismatch`), and no file
///    lacks an unredacted entry (`frame_unexpected`).
pub fn verify_opened(
    opened: &OpenedBundle,
    policy: &BundlePolicy,
) -> Result<BundleReport, BundleError> {
    let bundle = &opened.bundle;
    let body = &bundle.manifest.body;

    check_structure(opened)?;

    // 1. The manifest signature, under the manifest's own (self-asserted) key.
    let manifest_key = VerifyingKeyHex::parse(&body.public_key)?;
    let body_value = serde_json::to_value(body).map_err(|_| BundleError::Malformed)?;
    if manifest_key.key_id() != body.key_id {
        return Err(ChainError::ManifestSignatureInvalid.into());
    }
    verify_manifest(&manifest_key, &body_value, &bundle.manifest.signature)?;

    // 2. The manifest names the chains and the Frame entries it ships.
    let keys = bundle
        .chains
        .iter()
        .map(|c| VerifyingKeyHex::parse(&c.public_key))
        .collect::<Result<Vec<_>, _>>()?;
    let key_ids: Vec<KeyId> = keys.iter().map(VerifyingKeyHex::key_id).collect();
    if body.chain_count != bundle.chains.len() || body.key_ids != key_ids {
        return Err(ChainError::ManifestChainsMismatch.into());
    }
    let schema_2 = body.bundle_schema == BUNDLE_SCHEMA;
    if schema_2
        && (body.frames_digest.as_deref() != Some(&frames_digest(&bundle.frames))
            || body.frame_count != Some(bundle.frames.len())
            || body.redacted_count != Some(count_reason(&bundle.frames, RedactionReason::User))
            || body.expired_count != Some(count_reason(&bundle.frames, RedactionReason::Expired)))
    {
        return Err(BundleError::ManifestFramesMismatch);
    }

    // 3. The rows: this Project's only; the bundle is complete for it.
    if bundle
        .project_rows
        .work_buckets
        .iter()
        .any(|b| b.project_id != body.project_id)
    {
        return Err(BundleError::Malformed);
    }
    let width = TRACTION_RULES_1.activity_rollup_ms;
    let mut commits = Vec::new();
    for (window, oids) in &bundle.project_rows.commit_oids {
        if window % width != 0 {
            return Err(BundleError::Malformed);
        }
        for oid in oids {
            commits.push(CommitObservation {
                project_id: body.project_id.clone(),
                commit_oid: oid.clone(),
                observed_ms: *window,
            });
        }
    }
    let rows = RowSet {
        scope: RowScope::Project(body.project_id.clone()),
        work_buckets: bundle.project_rows.work_buckets.clone(),
        commits,
        rollups: bundle.device_rows.activity_rollups.clone(),
        // Schema 1 asserts an empty Frame set for every link.
        frames: Some(bundle.frames.iter().map(|f| f.record.clone()).collect()),
    };

    // 4. The chains against the rows, pinned to the manifest tip.
    let chains: Vec<KeyedChain> = bundle
        .chains
        .iter()
        .zip(&keys)
        .map(|(c, key)| KeyedChain {
            key: key.clone(),
            links: c.links.clone(),
        })
        .collect();
    let chain_policy = VerifyPolicy {
        trusted_keys: policy.trusted_keys.clone(),
        expected_tip: Some((body.tip.seq, body.tip.entry_hash.clone())),
        ..VerifyPolicy::default()
    };
    let report = verify_chains(&chains, &rows, &chain_policy)?;

    // 5. Everything else the manifest counted or digested.
    let first_window = report.chains.first().map(|c| c.first_window_ms);
    let link_count: usize = chains.iter().map(|c| c.links.len()).sum();
    if keys.last() != Some(&manifest_key)
        || report.chains.last().map(|chain| &chain.key_id) != Some(&body.tip.key_id)
        || body.key_id != body.tip.key_id
        || !report.chains.iter().map(|c| &c.key_id).eq(&body.key_ids)
        || body.ruleset_ids != rulesets(&bundle.chains)
        || body.link_count != link_count
        || body.bucket_count != bundle.project_rows.work_buckets.len()
        || Some(body.first_window_ms) != first_window
        || body.chains_digest != digest_hex(TAG_MANIFEST, &bundle.chains)
    {
        return Err(ChainError::ManifestChainsMismatch.into());
    }

    // 6. With pinned keys, the manifest's signer must be pinned too.
    if let Some(trusted) = &policy.trusted_keys
        && !trusted.contains(&manifest_key)
    {
        return Err(ChainError::UnknownKey {
            seq: body.tip.seq,
            key_id: body.key_id.clone(),
        }
        .into());
    }

    // 7. A tip the reviewer learned elsewhere.
    if let (Some((key_id, seq, hash)), Some(last)) = (&policy.expected_tip, report.chains.last())
        && (*key_id != last.key_id || *seq != last.tip.0 || *hash != last.tip.1)
    {
        return Err(ChainError::TipMismatch {
            expected_seq: *seq,
            found_seq: last.tip.0,
        }
        .into());
    }

    let sealed: BTreeSet<u64> = chains
        .iter()
        .flat_map(|chain| &chain.links)
        .map(|link| link.header.window_start_ms)
        .collect();
    let disclosed = project_frame_windows(&bundle.chains, &body.project_id);
    for entry in &bundle.frames {
        let window_start_ms = entry.record.window_start_ms();
        if !sealed.contains(&window_start_ms) {
            return Err(ChainError::UnanchoredRow { window_start_ms }.into());
        }
        let out_of_scope = !disclosed.contains(&window_start_ms);
        if out_of_scope != (entry.reason == Some(RedactionReason::OutOfScope)) {
            return Err(BundleError::ManifestFramesMismatch);
        }
    }

    // 8. The Frame files (archive only).
    let frame_files_checked = opened.container == BundleContainer::Archive;
    if frame_files_checked {
        for entry in bundle.frames.iter().filter(|f| !f.redacted) {
            let id = &entry.record.frame_id;
            let Some((webp, salt)) = opened.frame_files(id) else {
                return Err(BundleError::FrameMissing {
                    frame_id: id.clone(),
                });
            };
            if salt.len() != super::FRAME_SALT_LEN
                || super::frame_hash_hex(webp, salt) != entry.record.frame_hash
            {
                return Err(BundleError::FrameHashMismatch {
                    frame_id: id.clone(),
                });
            }
        }
        let unredacted: std::collections::BTreeSet<&str> = bundle
            .frames
            .iter()
            .filter(|f| !f.redacted)
            .map(|f| f.record.frame_id.as_str())
            .collect();
        if let Some(id) = opened
            .files
            .keys()
            .find(|id| !unredacted.contains(id.as_str()))
        {
            return Err(BundleError::FrameUnexpected {
                frame_id: id.clone(),
            });
        }
    }

    Ok(BundleReport {
        bundle_schema: body.bundle_schema,
        chain: report,
        frames: summarize_frames(
            bundle
                .frames
                .iter()
                .filter(|f| disclosed.contains(&f.record.window_start_ms())),
            body.exported_at_ms,
            policy.verified_at_ms,
        ),
        frame_files_checked,
    })
}

/// Frame figures from the entries (spec S3): an `"expired"` claim on a
/// Frame younger than [`VAULT_RETENTION_MS`] counts as a user redaction.
fn summarize_frames<'a>(
    frames: impl Iterator<Item = &'a FrameEntry>,
    exported_at_ms: u64,
    verified_at_ms: Option<u64>,
) -> FrameSummary {
    let mut summary = FrameSummary::default();
    for entry in frames {
        summary.frame_count += 1;
        match entry.reason {
            Some(RedactionReason::User) => summary.redacted_user += 1,
            Some(RedactionReason::Expired) => {
                if expired_claim_too_young(
                    entry.record.captured_at_ms,
                    exported_at_ms,
                    verified_at_ms,
                ) {
                    summary.redacted_user += 1;
                    summary.expired_claims_too_young += 1;
                } else {
                    summary.expired += 1;
                }
            }
            Some(RedactionReason::OutOfScope) | None => {}
        }
    }
    summary
}
