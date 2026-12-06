//! The reviewer's Verdict (GLOSSARY): approve, deflate or flag a submission,
//! recorded append-only. This module is the pure part, so it runs on every
//! OS: the closed reason-code set, the request rules, and the state machine
//! "the latest Verdict wins". A Verdict never changes a Work Bucket, Anchor,
//! Triage decision or Logged Hours; it is a separate record.

use serde::{Deserialize, Serialize};

/// The three decisions a reviewer can record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerdictKind {
    Approve,
    /// Approves fewer hours than submitted (`approved_sec < submitted_sec`).
    Deflate,
    Flag,
}

impl VerdictKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Deflate => "deflate",
            Self::Flag => "flag",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "approve" => Some(Self::Approve),
            "deflate" => Some(Self::Deflate),
            "flag" => Some(Self::Flag),
            _ => None,
        }
    }
}

/// The closed set of reason codes. No free text ever stands in for one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    VerifiedClean,
    ZeroChangeStretch,
    ImpossibleOfflineCloudSession,
    SyntheticInput,
    ChainFailure,
    RepoVisibilityChanged,
    VisualProofFailure,
    OtherReviewed,
}

impl ReasonCode {
    /// Every code, in the order the UI lists them.
    pub const ALL: [ReasonCode; 8] = [
        Self::VerifiedClean,
        Self::ZeroChangeStretch,
        Self::ImpossibleOfflineCloudSession,
        Self::SyntheticInput,
        Self::ChainFailure,
        Self::RepoVisibilityChanged,
        Self::VisualProofFailure,
        Self::OtherReviewed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::VerifiedClean => "verified_clean",
            Self::ZeroChangeStretch => "zero_change_stretch",
            Self::ImpossibleOfflineCloudSession => "impossible_offline_cloud_session",
            Self::SyntheticInput => "synthetic_input",
            Self::ChainFailure => "chain_failure",
            Self::RepoVisibilityChanged => "repo_visibility_changed",
            Self::VisualProofFailure => "visual_proof_failure",
            Self::OtherReviewed => "other_reviewed",
        }
    }
}

/// What a reviewer sends.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerdictRequest {
    pub kind: VerdictKind,
    pub reasons: Vec<ReasonCode>,
    #[serde(default)]
    pub approved_sec: Option<u64>,
    #[serde(default)]
    pub note: Option<String>,
}

/// Why a request was refused. Each has a stable code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerdictError {
    NoReason,
    /// `approved_sec` was sent with something other than `deflate`.
    ApprovedSecNotAllowed,
    /// `deflate` without `approved_sec`.
    ApprovedSecRequired,
    /// `deflate` whose `approved_sec` is not below `submitted_sec`.
    NotADeflation,
    NoteTooLong,
}

impl VerdictError {
    pub fn code(self) -> &'static str {
        match self {
            Self::NoReason => "reason_required",
            Self::ApprovedSecNotAllowed => "approved_sec_not_allowed",
            Self::ApprovedSecRequired => "approved_sec_required",
            Self::NotADeflation => "approved_sec_not_below_submitted",
            Self::NoteTooLong => "note_too_long",
        }
    }
}

/// A request that passed [`validate`]: reasons de-duplicated and sorted, an
/// empty note dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidVerdict {
    pub kind: VerdictKind,
    pub reasons: Vec<ReasonCode>,
    pub approved_sec: Option<u64>,
    pub note: Option<String>,
}

/// Checks a request against the submission's `submitted_sec` and the
/// `[review] note_max_chars` cap (counted in characters).
pub fn validate(
    request: VerdictRequest,
    submitted_sec: u64,
    note_max_chars: usize,
) -> Result<ValidVerdict, VerdictError> {
    let mut reasons = request.reasons;
    reasons.sort();
    reasons.dedup();
    if reasons.is_empty() {
        return Err(VerdictError::NoReason);
    }
    match (request.kind, request.approved_sec) {
        (VerdictKind::Deflate, None) => return Err(VerdictError::ApprovedSecRequired),
        (VerdictKind::Deflate, Some(approved)) if approved >= submitted_sec => {
            return Err(VerdictError::NotADeflation);
        }
        (VerdictKind::Approve | VerdictKind::Flag, Some(_)) => {
            return Err(VerdictError::ApprovedSecNotAllowed);
        }
        _ => {}
    }
    let note = request
        .note
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty());
    if note
        .as_ref()
        .is_some_and(|n| n.chars().count() > note_max_chars)
    {
        return Err(VerdictError::NoteTooLong);
    }
    Ok(ValidVerdict {
        kind: request.kind,
        reasons,
        approved_sec: request.approved_sec,
        note,
    })
}

/// A submission's review state, from its latest Verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VerdictState {
    Unreviewed,
    Approved,
    Deflated,
    Flagged,
}

impl VerdictState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unreviewed => "unreviewed",
            Self::Approved => "approved",
            Self::Deflated => "deflated",
            Self::Flagged => "flagged",
        }
    }
}

/// The state machine: no Verdict is `Unreviewed`; otherwise the kind of the
/// Verdict with the highest log position wins, whatever came before.
pub fn state_of(log: &[(i64, VerdictKind)]) -> VerdictState {
    match log.iter().max_by_key(|(position, _)| *position) {
        None => VerdictState::Unreviewed,
        Some((_, VerdictKind::Approve)) => VerdictState::Approved,
        Some((_, VerdictKind::Deflate)) => VerdictState::Deflated,
        Some((_, VerdictKind::Flag)) => VerdictState::Flagged,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(kind: VerdictKind, approved: Option<u64>) -> VerdictRequest {
        VerdictRequest {
            kind,
            reasons: vec![ReasonCode::VerifiedClean],
            approved_sec: approved,
            note: None,
        }
    }

    #[test]
    fn the_reason_codes_are_closed_and_cover_the_required_set() {
        let names: Vec<_> = ReasonCode::ALL.iter().map(|r| r.as_str()).collect();
        for needed in [
            "verified_clean",
            "zero_change_stretch",
            "impossible_offline_cloud_session",
            "synthetic_input",
            "chain_failure",
            "repo_visibility_changed",
            "visual_proof_failure",
            "other_reviewed",
        ] {
            assert!(names.contains(&needed), "{needed}");
        }
        for code in ReasonCode::ALL {
            let json = serde_json::to_string(&code).unwrap();
            assert_eq!(json, format!("\"{}\"", code.as_str()));
        }
        assert!(serde_json::from_str::<ReasonCode>("\"made_up\"").is_err());
        assert!(serde_json::from_str::<VerdictKind>("\"ban\"").is_err());
    }

    #[test]
    fn a_deflation_must_approve_strictly_fewer_seconds_than_submitted() {
        let ok = validate(request(VerdictKind::Deflate, Some(99)), 100, 2000).unwrap();
        assert_eq!(ok.approved_sec, Some(99));
        assert_eq!(
            validate(request(VerdictKind::Deflate, Some(100)), 100, 2000),
            Err(VerdictError::NotADeflation)
        );
        assert_eq!(
            validate(request(VerdictKind::Deflate, Some(101)), 100, 2000),
            Err(VerdictError::NotADeflation)
        );
        assert_eq!(
            validate(request(VerdictKind::Deflate, None), 100, 2000),
            Err(VerdictError::ApprovedSecRequired)
        );
        assert!(validate(request(VerdictKind::Deflate, Some(0)), 100, 2000).is_ok());
        assert_eq!(
            validate(request(VerdictKind::Deflate, Some(0)), 0, 2000),
            Err(VerdictError::NotADeflation)
        );
    }

    #[test]
    fn approve_and_flag_carry_no_approved_seconds() {
        for kind in [VerdictKind::Approve, VerdictKind::Flag] {
            assert!(validate(request(kind, None), 100, 2000).is_ok());
            assert_eq!(
                validate(request(kind, Some(5)), 100, 2000),
                Err(VerdictError::ApprovedSecNotAllowed)
            );
        }
    }

    #[test]
    fn a_reason_is_required_and_duplicates_collapse() {
        let mut none = request(VerdictKind::Approve, None);
        none.reasons.clear();
        assert_eq!(validate(none, 100, 2000), Err(VerdictError::NoReason));
        let mut twice = request(VerdictKind::Flag, None);
        twice.reasons = vec![ReasonCode::SyntheticInput; 3];
        let valid = validate(twice, 100, 2000).unwrap();
        assert_eq!(valid.reasons, vec![ReasonCode::SyntheticInput]);
    }

    #[test]
    fn the_note_is_trimmed_dropped_when_empty_and_capped_in_characters() {
        let mut r = request(VerdictKind::Approve, None);
        r.note = Some("   ".into());
        assert_eq!(validate(r.clone(), 100, 5).unwrap().note, None);
        r.note = Some("  hello ".into());
        assert_eq!(
            validate(r.clone(), 100, 5).unwrap().note.as_deref(),
            Some("hello")
        );
        r.note = Some("hellos".into());
        assert_eq!(validate(r.clone(), 100, 5), Err(VerdictError::NoteTooLong));
        // Characters, not bytes: five multi-byte characters fit a cap of 5.
        r.note = Some("ééééé".into());
        assert!(validate(r, 100, 5).is_ok());
    }

    #[test]
    fn unknown_fields_and_values_are_refused() {
        let bad = r#"{"kind":"approve","reasons":["verified_clean"],"ban":true}"#;
        assert!(serde_json::from_str::<VerdictRequest>(bad).is_err());
        let bad = r#"{"kind":"approve","reasons":["because"]}"#;
        assert!(serde_json::from_str::<VerdictRequest>(bad).is_err());
    }

    #[test]
    fn the_latest_verdict_wins_whatever_the_order_it_is_listed_in() {
        use VerdictKind::*;
        assert_eq!(state_of(&[]), VerdictState::Unreviewed);
        assert_eq!(state_of(&[(1, Flag)]), VerdictState::Flagged);
        assert_eq!(state_of(&[(1, Flag), (2, Approve)]), VerdictState::Approved);
        assert_eq!(
            state_of(&[(3, Deflate), (1, Approve), (2, Flag)]),
            VerdictState::Deflated
        );
        assert_eq!(state_of(&[(2, Approve), (1, Flag)]), VerdictState::Approved);
    }
}
