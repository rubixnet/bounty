//! `ProjectDbExporter` (spec 5b-4): hands one submission's value-free export
//! record to a project database. This module holds the seam, the record and
//! the default [`JsonAuditExporter`] (no network, no Jev, no R2).
//!
//! The record is built by [`build_record`] from the anonymized Triage input,
//! the stored Triage decision, the latest Verdict's kind, reasons and
//! `approved_sec`, and the public repo URL (public only because ADR 0002
//! refuses private repos). The reviewer's note, paths, usernames, device ids,
//! Frame pixels and Timeline Marks are not parameters, so they cannot reach it.

mod airtable;
mod json;

use std::future::Future;
use std::pin::Pin;

use serde::Serialize;

pub use airtable::UnifiedProjectsDbExporter;
pub use json::JsonAuditExporter;

use crate::decision::TriageInput;
use crate::review_api::submitted_sec;
use crate::verdict::{ReasonCode, VerdictKind};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Why an export failed. A retryable error may succeed if tried again
/// (network, disk); a terminal one never will for this record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportError {
    Retryable(String),
    Terminal(String),
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Retryable(m) => write!(f, "retryable export error: {m}"),
            Self::Terminal(m) => write!(f, "terminal export error: {m}"),
        }
    }
}

impl std::error::Error for ExportError {}

/// A project database a submission's record can be exported to.
pub trait ProjectDbExporter: Send + Sync {
    /// Stable name for logs.
    fn name(&self) -> &'static str;
    /// Exports one record. Exporting the same record twice must not
    /// duplicate anything.
    fn export<'a>(&'a self, record: &'a ExportRecord) -> BoxFuture<'a, Result<(), ExportError>>;
}

/// The latest Verdict, value-free: no reviewer identity, no note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerdictSummary {
    pub kind: VerdictKind,
    pub reasons: Vec<ReasonCode>,
    pub decided_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TriageSummary {
    pub colour: String,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerificationResult {
    pub verified: bool,
    pub failure_code: Option<String>,
}

/// One submission's export record. Plain data; every field is a number, an
/// enum code, a public repo URL or a bundle id.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExportRecord {
    pub bundle_id: String,
    pub logged_sec: u64,
    pub logged_hours: f64,
    /// `approve`: all logged seconds; `deflate`: its `approved_sec`; `flag`
    /// or no Verdict: none.
    pub approved_sec: Option<u64>,
    pub approved_hours: Option<f64>,
    pub verdict: Option<VerdictSummary>,
    pub triage: TriageSummary,
    pub repo_url: Option<String>,
    pub verification: VerificationResult,
    pub engine_id: String,
    pub rubric_version: String,
}

impl ExportRecord {
    /// Whether the export run (directory write, project database) applies:
    /// only for a latest `approve` or `deflate`. A `flag` shows in the JSON
    /// audit report on request only.
    pub fn exportable(&self) -> bool {
        matches!(
            self.verdict.as_ref().map(|v| v.kind),
            Some(VerdictKind::Approve | VerdictKind::Deflate)
        )
    }
}

/// What the Triage decision row holds.
pub struct StoredTriage<'a> {
    pub colour: &'a str,
    pub reasons: &'a [String],
    pub engine_id: &'a str,
    pub rubric_version: &'a str,
}

/// The latest Verdict row's non-note columns.
pub struct StoredVerdict<'a> {
    pub kind: &'a str,
    pub reasons: &'a [String],
    pub approved_sec: Option<i64>,
    pub created_at_ms: i64,
}

fn hours(sec: u64) -> f64 {
    // Seconds to hours, two decimals: coarse on purpose.
    ((sec as f64) / 36.0).round() / 100.0
}

/// Builds the record. `repo_url` is the public Linked Repo URL if the
/// Project has a public one.
pub fn build_record(
    bundle_id: &str,
    input: &TriageInput,
    triage: &StoredTriage<'_>,
    verdict: Option<StoredVerdict<'_>>,
    repo_url: Option<String>,
) -> ExportRecord {
    let logged = submitted_sec(input);
    let verdict = verdict.and_then(|v| {
        let kind = VerdictKind::parse(v.kind)?;
        let reasons = v
            .reasons
            .iter()
            .filter_map(|r| {
                ReasonCode::ALL
                    .iter()
                    .copied()
                    .find(|code| code.as_str() == r)
            })
            .collect();
        let approved = match kind {
            VerdictKind::Approve => Some(logged),
            VerdictKind::Deflate => v
                .approved_sec
                .and_then(|a| u64::try_from(a).ok())
                .map(|a| a.min(logged)),
            VerdictKind::Flag => None,
        };
        Some((
            VerdictSummary {
                kind,
                reasons,
                decided_at_ms: v.created_at_ms,
            },
            approved,
        ))
    });
    let (verdict, approved_sec) = match verdict {
        Some((summary, approved)) => (Some(summary), approved),
        None => (None, None),
    };
    ExportRecord {
        bundle_id: bundle_id.to_owned(),
        logged_sec: logged,
        logged_hours: hours(logged),
        approved_sec,
        approved_hours: approved_sec.map(hours),
        verdict,
        triage: TriageSummary {
            colour: triage.colour.to_owned(),
            reasons: triage.reasons.to_vec(),
        },
        repo_url,
        verification: VerificationResult {
            verified: input.verification.failure.is_none(),
            failure_code: input.verification.failure.clone(),
        },
        engine_id: triage.engine_id.to_owned(),
        rubric_version: triage.rubric_version.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision::{MinuteEvidence, Slot};

    fn input(failure: Option<&str>) -> TriageInput {
        let slot = Slot {
            minutes: 60,
            minute_evidence: (0..60)
                .map(|m| MinuteEvidence {
                    minute_start_ms: m * 60_000,
                    time_sec: 60,
                    claimed_sec: Some(60),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let mut input = TriageInput {
            submission_ref: "ref".into(),
            verification: Default::default(),
            flags: Default::default(),
            slots: vec![slot],
            review: Default::default(),
            frame_timing: Default::default(),
            frame_static: Default::default(),
            frames: vec![],
        };
        input.verification.failure = failure.map(str::to_owned);
        input
    }

    fn triage() -> StoredTriage<'static> {
        StoredTriage {
            colour: "yellow",
            reasons: &[],
            engine_id: "heuristic",
            rubric_version: "r2",
        }
    }

    fn verdict(kind: &'static str, approved: Option<i64>) -> StoredVerdict<'static> {
        StoredVerdict {
            kind,
            reasons: &[],
            approved_sec: approved,
            created_at_ms: 9,
        }
    }

    #[test]
    fn approve_approves_everything_logged_and_deflate_its_own_seconds() {
        let i = input(None);
        let r = build_record("b", &i, &triage(), Some(verdict("approve", None)), None);
        assert_eq!((r.logged_sec, r.approved_sec), (3600, Some(3600)));
        assert_eq!((r.logged_hours, r.approved_hours), (1.0, Some(1.0)));
        assert!(r.exportable());
        let r = build_record(
            "b",
            &i,
            &triage(),
            Some(verdict("deflate", Some(1800))),
            None,
        );
        assert_eq!(r.approved_hours, Some(0.5));
        assert!(r.exportable());
    }

    #[test]
    fn a_flag_or_no_verdict_approves_nothing_and_is_not_exportable() {
        let i = input(None);
        let flag = build_record("b", &i, &triage(), Some(verdict("flag", None)), None);
        assert_eq!(flag.approved_sec, None);
        assert!(!flag.exportable());
        assert!(flag.verdict.is_some());
        let none = build_record("b", &i, &triage(), None, None);
        assert!(!none.exportable() && none.verdict.is_none());
    }

    #[test]
    fn verification_failure_is_carried_as_a_code() {
        let r = build_record("b", &input(Some("chain_broken")), &triage(), None, None);
        assert!(!r.verification.verified);
        assert_eq!(r.verification.failure_code.as_deref(), Some("chain_broken"));
        let ok = build_record("b", &input(None), &triage(), None, None);
        assert!(ok.verification.verified);
    }

    #[test]
    fn the_record_has_exactly_the_allowed_keys() {
        let r = build_record(
            "b",
            &input(None),
            &triage(),
            Some(verdict("approve", None)),
            Some("https://github.com/o/r".into()),
        );
        let value = serde_json::to_value(&r).unwrap();
        let mut keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "approved_hours",
                "approved_sec",
                "bundle_id",
                "engine_id",
                "logged_hours",
                "logged_sec",
                "repo_url",
                "rubric_version",
                "triage",
                "verdict",
                "verification"
            ]
        );
        let mut verdict_keys: Vec<_> = value["verdict"].as_object().unwrap().keys().collect();
        verdict_keys.sort();
        assert_eq!(verdict_keys, ["decided_at_ms", "kind", "reasons"]);
    }
}
