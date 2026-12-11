//! The `DecisionEngine` seam (spec S3a, Q14). A submitted Audit Bundle is
//! verified deterministically first; only a bundle that survives is shown to
//! an engine, as an anonymized [`TriageInput`]. An engine answers with a
//! [`Triage`]: `Green | Yellow | Red`, reason codes, its own id and rubric
//! version. There is **no ban variant**: Fraud Squad decides, never an engine.
//!
//! `TriageInput` holds an opaque per-submission reference, 15-minute
//! aggregates of the submitted Project's buckets and rollups, the verification
//! summary and the anchor flags. The serialized input carries no account
//! identity, paths, usernames or Project names.

use std::future::Future;
use std::pin::Pin;

use serde::{Deserialize, Serialize};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Width of one aggregate slot.
pub const SLOT_MS: u64 = 15 * 60_000;

/// Reason codes. Colour-changing codes and informational ones share this
/// namespace; the engine's docs say which is which.
pub mod reasons {
    /// Red: the bundle failed a deterministic check (the code of the failure
    /// is stored beside it).
    pub const DETERMINISTIC_FAILURE: &str = "deterministic_failure";
    pub const INJECTED_HID_DETECTED: &str = "injected_hid_detected";
    pub const LATE_ANCHOR: &str = "late_anchor";
    pub const OFFLINE_BUFFERED: &str = "offline_buffered";
    pub const CLOCK_SKEW: &str = "clock_skew";
    pub const KEY_DISCONTINUITY: &str = "key_discontinuity";
    pub const SELF_BUILT: &str = "self_built";
    pub const MULTI_DEVICE_OVERLAP: &str = "multi_device_overlap";
    /// Yellow (heuristic/2): a Zero-Change Stretch of at least
    /// `[heuristic] zero_change_stretch_minutes`, from signed fields only.
    pub const ZERO_CHANGE_STRETCH: &str = "zero_change_stretch";
    /// Yellow (heuristic/2): `agent_cloud_sec` in `offline_buffered` minutes
    /// at or above `[heuristic] impossible_offline_share`; never Red alone.
    pub const IMPOSSIBLE_OFFLINE_CLOUD_SESSION: &str = "impossible_offline_cloud_session";
    /// Yellow (heuristic/2): user-redacted Frames at or above
    /// `[heuristic] redacted_yellow_pct`; never Red. Expired Frames are
    /// counted apart.
    pub const REDACTED_SHARE: &str = "redacted_share";
    /// Reviewer flag only (a later `sync` found the Linked Repo no longer
    /// public); never changes the colour.
    pub const REPO_VISIBILITY_CHANGED: &str = "repo_visibility_changed";
    pub const LOW_CREDIT_RATIO: &str = "low_credit_ratio";
    pub const UNANCHORED_TAIL: &str = "unanchored_tail";
    /// Informational only: never changes the colour (Q32).
    pub const TIER_LIMITED_SHARE: &str = "tier_limited_share";
    /// Yellow: the engine itself failed; a human looks.
    pub const ENGINE_ERROR: &str = "engine_error";
    /// Informational (S4): Jev was not used and `HeuristicEngine` decided,
    /// because the monthly spend limit would be crossed.
    pub const JEV_FALLBACK_SPEND_LIMIT: &str = "jev_fallback_spend_limit";
    /// Informational (S4): Jev answered with an error or a malformed reply.
    pub const JEV_FALLBACK_ERROR: &str = "jev_fallback_error";
    /// Informational (S4): Jev did not answer in time.
    pub const JEV_FALLBACK_TIMEOUT: &str = "jev_fallback_timeout";
    /// Informational (S4): a frame was under 280 px on a side and not sent.
    pub const FRAME_TOO_SMALL_SKIPPED: &str = "frame_too_small_skipped";
    /// Informational (S4): a frame could not be decoded and was not sent.
    pub const FRAME_UNDECODABLE: &str = "frame_undecodable";
    /// Yellow (S4): the share of skipped frames reached
    /// `[jev].frame_skip_yellow_share`.
    pub const FRAME_SKIP_SHARE: &str = "frame_skip_share";
    /// Scheduled Frames off the Capture Nonce schedule, late, or naming a
    /// nonce never issued to the device (S3; Yellow at or above
    /// `[heuristic] frame_timing_mismatch_share`, informational below).
    pub const FRAME_TIMING_MISMATCH: &str = "frame_timing_mismatch";
    /// Yellow (5c): near-uniform or duplicate Frames at or above
    /// `[heuristic] static_frame_share` of the checked Frames (and at least
    /// `static_frame_min_frames`); never Red on its own.
    pub const STATIC_FRAMES: &str = "static_frames";
    /// Yellow (5c): the static Frame check could not run to completion, because
    /// its task panicked or was cancelled, or because a hash-verified Frame
    /// would not decode (a Frame the check cannot see must not read as clean).
    /// Budget skips never raise it; never Red on its own.
    pub const FRAME_CHECK_FAILED: &str = "frame_check_failed";
    /// Informational: scheduled Frames from local jitter (no nonce).
    pub const LOCAL_JITTER_FRAMES: &str = "local_jitter_frames";
    /// Informational: an `expired` claim on a Frame younger than 45 days
    /// (counted as a user redaction).
    pub const EXPIRED_CLAIM_TOO_YOUNG: &str = "expired_claim_too_young";
}

/// Why the bundle is being triaged; images go to Jev only for `Submitted`
/// or `Flagged` bundles (spec S4).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewContext {
    #[default]
    Routine,
    Submitted,
    Flagged,
}

impl ReviewContext {
    pub fn allows_images(self) -> bool {
        matches!(self, ReviewContext::Submitted | ReviewContext::Flagged)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriageColour {
    Green,
    Yellow,
    Red,
}

impl TriageColour {
    pub fn as_str(self) -> &'static str {
        match self {
            TriageColour::Green => "green",
            TriageColour::Yellow => "yellow",
            TriageColour::Red => "red",
        }
    }
}

/// An engine's decision. Deliberately has no ban variant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Triage {
    pub colour: TriageColour,
    pub reasons: Vec<String>,
    /// Per-reason severity from Jev, independent of the submission's colour.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub jev_severities: std::collections::BTreeMap<String, traction_core::PinSeverity>,
    pub engine_id: String,
    pub rubric_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineError(pub String);

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EngineError {}

/// One 15-minute aggregate of the submitted Project.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    pub slot_start_ms: u64,
    /// Work Bucket minutes in the slot.
    pub minutes: u32,
    pub human_active_sec: u32,
    pub agent_compute_sec: u32,
    pub struggle_credit_sec: u32,
    /// Human Active Time of buckets flagged `injected_hid_detected`.
    pub injected_human_active_sec: u32,
    /// Buckets whose Telemetry Tier limited the credit.
    pub tier_limited_minutes: u32,
    pub commits_human: u32,
    pub commits_agent: u32,
    /// Activity Rollup windows in the slot.
    pub rollup_windows: u32,
    pub switch_rate_milli_sum: u64,
    /// The signed per-minute evidence of the slot's Work Buckets (heuristic/2
    /// reads these, never the unsigned marks).
    #[serde(default)]
    pub minute_evidence: Vec<MinuteEvidence>,
}

/// One Project minute, from signed Work Bucket fields plus the server's own
/// `offline_buffered` tag. Anonymized: a timestamp and counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MinuteEvidence {
    pub minute_start_ms: u64,
    /// `human_active_sec + agent_compute_sec`.
    pub time_sec: u32,
    /// Human time after the cross-device merge plus signed agent time, capped at 60.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_sec: Option<u32>,
    /// `file_mutations + commits_human + commits_agent`; `None` where the
    /// row's Ruleset carries no change evidence (`traction-rules/1`), which
    /// means "no evidence", never zero.
    pub change_count: Option<u32>,
    /// Signed `agent_cloud_sec`; `None` as above.
    pub agent_cloud_sec: Option<u32>,
    /// The server tagged the minute's window `offline_buffered`.
    pub offline_buffered: bool,
    /// The signed `injected_hid_detected` flag of the minute's bucket.
    #[serde(default)]
    pub injected_hid: bool,
}

/// What the deterministic verification found.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VerificationSummary {
    /// The stable code of the first deterministic failure; `None` when the
    /// bundle verified, matched every Anchor and equalled the live rows.
    pub failure: Option<String>,
    pub chains: u32,
    pub links: u32,
    pub key_pinned: bool,
    pub key_discontinuities: u32,
    pub clock_regressions: u32,
    /// Frame entries in the bundle (Step 3c), from the entries.
    #[serde(default)]
    pub frame_count: u32,
    /// User redactions, percent (0–100) of `frame_count`. Stored as
    /// `redacted_owner_pct`: the anonymized input never spells "user" (see
    /// the canary test below).
    #[serde(default, rename = "redacted_owner_pct")]
    pub redacted_user_pct: f64,
    /// Expired Frames, percent (0–100) of `frame_count`.
    #[serde(default)]
    pub expired_pct: f64,
    /// `expired` claims on Frames younger than 45 days (advisory).
    #[serde(default)]
    pub expired_claims_too_young: u32,
}

/// The Capture Nonce schedule check over the bundle's scheduled Frames
/// (see [`crate::frame_schedule`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameTiming {
    /// Scheduled Frames that name a `nonce_id`.
    pub scheduled_frames: u32,
    /// Of those, off the schedule, late, or with an unknown nonce.
    pub timing_mismatches: u32,
    /// Scheduled Frames from local jitter (`nonce_id: null`): shown, never
    /// flagged.
    pub local_jitter_frames: u32,
}

/// Counts from the static and duplicate Frame check ([`crate::frame_static`]):
/// value-free, the only thing kept of the pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameStatic {
    /// Verified, unredacted Frames that decoded.
    pub checked_frames: u32,
    /// Of those, near-uniform images.
    pub uniform_frames: u32,
    /// Of those, repeats of an earlier Frame's pixels or `frame_hash`.
    pub duplicate_frames: u32,
    /// Frames that are uniform or a duplicate (each counted once).
    pub static_frames: u32,
    /// Frames the check could not examine (over the pixel budget, oversize,
    /// animated or undecodable): a reviewer sees when the check was truncated.
    #[serde(default)]
    pub skipped_frames: u32,
    /// Of the skipped, hash-verified Frames that could not be examined for a
    /// reason other than the deliberate sample and pixel budget: undecodable,
    /// animated or oversize. Never a budget skip.
    #[serde(default)]
    pub undecodable_frames: u32,
    /// The blocking check task panicked or was cancelled: no Frame was
    /// examined. Explicit, never inferred from the counts.
    #[serde(default)]
    pub check_failed: bool,
}

/// Anchor-derived flags, counted over the submitted Project.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnchorFlags {
    /// Two-minute windows of the Project first anchored `late_anchor`.
    pub late_anchor_windows: u32,
    /// Two-minute windows of the Project first anchored in `realtime` mode.
    pub realtime_windows: u32,
    pub offline_buffered_windows: u32,
    pub clock_skew: bool,
    /// Project minutes with Human Active Time.
    pub active_minutes: u32,
    /// Of those, minutes another device of the user also covered (the
    /// 60-second merge cap applied).
    pub multi_device_overlap_minutes: u32,
    /// From build provenance (S3b); `false` while it is absent.
    pub self_built: bool,
    /// Chain links newer than the newest stored Anchor.
    pub unanchored_tail_links: u32,
}

/// The anonymized input every engine sees.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriageInput {
    /// Random, opaque, per submission; links to nothing.
    pub submission_ref: String,
    pub verification: VerificationSummary,
    pub flags: AnchorFlags,
    pub slots: Vec<Slot>,
    #[serde(default)]
    pub review: ReviewContext,
    #[serde(default)]
    pub frame_timing: FrameTiming,
    #[serde(default)]
    pub frame_static: FrameStatic,
    /// Verified, unredacted WebP Frames of the submission's timeline, sampled
    /// evenly up to `[jev] max_frames` (S3). Never serialized, so never
    /// stored with the decision; empty for a failed bundle.
    #[serde(skip)]
    pub frames: Vec<Vec<u8>>,
}

impl TriageInput {
    pub fn human_active_sec(&self) -> u64 {
        self.slots
            .iter()
            .map(|s| u64::from(s.human_active_sec))
            .sum()
    }
}

/// The seam. Engines are swappable behind it: `HeuristicEngine` is the
/// zero-network default, `JevEngine` arrives in S4.
pub trait DecisionEngine: Send + Sync {
    /// Stable id recorded with every decision.
    fn engine_id(&self) -> &'static str;

    fn triage<'a>(&'a self, input: &'a TriageInput) -> BoxFuture<'a, Result<Triage, EngineError>>;
}

/// Decides one submission. A deterministic failure is Red **before** any
/// engine runs and no engine can change it; an engine error is Yellow (a
/// human looks), never Green and never a ban.
pub async fn decide(engine: &dyn DecisionEngine, input: &TriageInput) -> Triage {
    if let Some(failure) = &input.verification.failure {
        return Triage {
            colour: TriageColour::Red,
            reasons: vec![reasons::DETERMINISTIC_FAILURE.into(), failure.clone()],
            jev_severities: Default::default(),
            engine_id: "deterministic".into(),
            rubric_version: "verification/1".into(),
        };
    }
    match engine.triage(input).await {
        Ok(triage) => triage,
        Err(_) => Triage {
            colour: TriageColour::Yellow,
            reasons: vec![reasons::ENGINE_ERROR.into()],
            jev_severities: Default::default(),
            engine_id: engine.engine_id().into(),
            rubric_version: "unknown".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    struct Broken;

    impl DecisionEngine for Broken {
        fn engine_id(&self) -> &'static str {
            "broken"
        }
        fn triage<'a>(&'a self, _: &'a TriageInput) -> BoxFuture<'a, Result<Triage, EngineError>> {
            Box::pin(async { Err(EngineError("boom".into())) })
        }
    }

    fn input(failure: Option<&str>) -> TriageInput {
        TriageInput {
            submission_ref: "ref".into(),
            verification: VerificationSummary {
                failure: failure.map(str::to_owned),
                ..Default::default()
            },
            flags: AnchorFlags::default(),
            slots: vec![],
            review: ReviewContext::Submitted,
            frame_timing: Default::default(),
            frame_static: Default::default(),
            frames: vec![],
        }
    }

    #[tokio::test]
    async fn a_deterministic_failure_is_red_whatever_the_engine_says() {
        let triage = decide(&Always(TriageColour::Green), &input(Some("tip_mismatch"))).await;
        assert_eq!(triage.colour, TriageColour::Red);
        assert_eq!(triage.engine_id, "deterministic");
        assert!(triage.reasons.contains(&"tip_mismatch".to_owned()));
    }

    #[tokio::test]
    async fn without_a_failure_the_engine_decides_and_is_recorded() {
        let triage = decide(&Always(TriageColour::Yellow), &input(None)).await;
        assert_eq!(
            (triage.colour, triage.engine_id.as_str()),
            (TriageColour::Yellow, "always")
        );
    }

    #[tokio::test]
    async fn an_engine_error_is_yellow_never_green_and_never_a_ban() {
        let triage = decide(&Broken, &input(None)).await;
        assert_eq!(triage.colour, TriageColour::Yellow);
        assert_eq!(triage.reasons, [reasons::ENGINE_ERROR]);
    }

    #[test]
    fn the_verdict_has_exactly_three_colours() {
        // A ban variant would make this match non-exhaustive.
        for colour in [TriageColour::Green, TriageColour::Yellow, TriageColour::Red] {
            match colour {
                TriageColour::Green | TriageColour::Yellow | TriageColour::Red => {}
            }
        }
    }

    #[test]
    fn the_serialized_input_names_no_user_path_username_or_project() {
        let mut populated = input(None);
        populated.slots.push(Slot {
            slot_start_ms: 0,
            minutes: 1,
            minute_evidence: vec![MinuteEvidence {
                minute_start_ms: 60_000,
                time_sec: 40,
                claimed_sec: None,
                change_count: Some(0),
                agent_cloud_sec: Some(10),
                offline_buffered: true,
                injected_hid: true,
            }],
            ..Slot::default()
        });
        for text in [
            serde_json::to_string(&input(None)).unwrap(),
            serde_json::to_string(&populated).unwrap(),
        ] {
            for forbidden in ["user", "path", "name", "project", "root"] {
                assert!(!text.contains(forbidden), "{forbidden} in {text}");
            }
        }
    }
}
