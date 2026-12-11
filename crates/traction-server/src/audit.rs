//! The audit report stored beside the Triage decision at `complete` (Step 5a,
//! spec 5a-3): ranked Anomaly Pins and reviewer flags, one `submission_audits`
//! row per bundle.
//!
//! [`build_pins`] is a pure function of the anonymized [`TriageInput`], the
//! engine's [`Triage`] and the `[heuristic]` thresholds. It reads signed
//! fields, verified results, Frame figures, server timing flags and (through
//! the flags) GitHub facts only; the unsigned Timeline Marks never reach it
//! (ADR 0005), so forging them changes neither pins nor colour. Pins are
//! value-free: enums, timestamps and counts.

use traction_core::{AnomalyPin, PinKind, PinSeverity, rank_pins};

use crate::config::Heuristic;
use crate::decision::{Triage, TriageInput, reasons};
use crate::heuristic::{
    MinuteRun, at_least, impossible_offline_runs, injected_runs, injected_share,
    zero_change_stretches,
};

const MINUTE_MS: u64 = 60_000;

/// Engine reason codes that change the colour and have no stretch of their
/// own; each gets one pin spanning the submission.
const ENGINE_REASON_PINS: [&str; 8] = [
    reasons::CLOCK_SKEW,
    reasons::KEY_DISCONTINUITY,
    reasons::LATE_ANCHOR,
    reasons::FRAME_TIMING_MISMATCH,
    reasons::MULTI_DEVICE_OVERLAP,
    reasons::SELF_BUILT,
    reasons::LOW_CREDIT_RATIO,
    reasons::UNANCHORED_TAIL,
];

/// The submission's first minute and end, and its minute count.
fn span(input: &TriageInput) -> (u64, u64, u32) {
    let minutes = input.slots.iter().flat_map(|s| &s.minute_evidence);
    let (mut start, mut end, mut count) = (u64::MAX, 0, 0u32);
    for m in minutes {
        start = start.min(m.minute_start_ms);
        end = end.max(m.minute_start_ms + MINUTE_MS);
        count += 1;
    }
    if count == 0 {
        (0, 0, 0)
    } else {
        (start, end, count)
    }
}

fn from_run(
    run: &MinuteRun,
    kind: PinKind,
    severity: PinSeverity,
    code: &str,
    magnitude: u64,
) -> AnomalyPin {
    AnomalyPin {
        kind,
        start_ms: run.start_ms,
        end_ms: run.end_ms,
        severity,
        reason_code: code.to_owned(),
        minutes: run.minutes,
        magnitude: Some(magnitude),
    }
}

/// The ranked Anomaly Pins of one submission. Green with nothing to flag is
/// an empty list.
pub fn build_pins(input: &TriageInput, triage: &Triage, c: &Heuristic) -> Vec<AnomalyPin> {
    if let Some(failure) = &input.verification.failure {
        // A deterministic failure is Red before any engine runs: the one pin
        // is the failure itself, with its stable code.
        return vec![AnomalyPin {
            kind: PinKind::ChainFailure,
            start_ms: 0,
            end_ms: 0,
            severity: PinSeverity::Red,
            reason_code: failure.clone(),
            minutes: 0,
            magnitude: None,
        }];
    }
    let fired = |code: &str| triage.reasons.iter().any(|r| r == code);
    let (start, end, minutes) = span(input);
    let whole =
        |kind: PinKind, severity: PinSeverity, code: &str, magnitude: Option<u64>| AnomalyPin {
            kind,
            start_ms: start,
            end_ms: end,
            severity,
            reason_code: code.to_owned(),
            minutes,
            magnitude,
        };
    let mut pins = Vec::new();

    // `% redacted`: one pin when over the share (Yellow, never Red).
    let redacted = input.verification.redacted_user_pct;
    if redacted > 0.0 && redacted >= c.redacted_yellow_pct {
        pins.push(whole(
            PinKind::RedactedShare,
            PinSeverity::Yellow,
            reasons::REDACTED_SHARE,
            Some(redacted.round() as u64),
        ));
    }

    // Impossible Offline Cloud Session: one pin per run. Yellow only when
    // the engine found the share over the threshold; below it the run is
    // shown as information. Never Red.
    let offline_severity = if fired(reasons::IMPOSSIBLE_OFFLINE_CLOUD_SESSION) {
        PinSeverity::Yellow
    } else {
        PinSeverity::Info
    };
    for run in impossible_offline_runs(&input.slots) {
        pins.push(from_run(
            &run,
            PinKind::ImpossibleOfflineCloudSession,
            offline_severity,
            reasons::IMPOSSIBLE_OFFLINE_CLOUD_SESSION,
            run.magnitude,
        ));
    }

    // Synthetic HID: one pin per run of injected minutes; severity follows
    // the engine's unchanged Red/Yellow share rule.
    let (injected, human) = injected_share(&input.slots);
    let hid_severity = if at_least(injected, human, c.red_injected_share) {
        PinSeverity::Red
    } else {
        PinSeverity::Yellow
    };
    for run in injected_runs(&input.slots) {
        pins.push(from_run(
            &run,
            PinKind::SyntheticHid,
            hid_severity,
            reasons::INJECTED_HID_DETECTED,
            run.magnitude,
        ));
    }

    // Zero-Change Stretch: one pin per stretch, ranked by length.
    for run in zero_change_stretches(&input.slots, c.zero_change_stretch_minutes) {
        pins.push(from_run(
            &run,
            PinKind::ZeroChangeStretch,
            PinSeverity::Yellow,
            reasons::ZERO_CHANGE_STRETCH,
            run.magnitude,
        ));
    }

    // Static Frames (attack 3): one pin, ranked by the number of static Frames.
    if fired(reasons::STATIC_FRAMES) {
        pins.push(whole(
            PinKind::StaticFrames,
            PinSeverity::Yellow,
            reasons::STATIC_FRAMES,
            Some(u64::from(input.frame_static.static_frames)),
        ));
    }

    // A failed or blind Frame check (attack 3 evasion): one pin, ranked by the
    // number of Frames it could not decode.
    if fired(reasons::FRAME_CHECK_FAILED) {
        pins.push(whole(
            PinKind::FrameCheckFailed,
            PinSeverity::Yellow,
            reasons::FRAME_CHECK_FAILED,
            Some(u64::from(input.frame_static.undecodable_frames)),
        ));
    }

    // Colour-changing engine reasons with no stretch of their own.
    let flags = &input.flags;
    let timing = &input.frame_timing;
    for code in ENGINE_REASON_PINS {
        if !fired(code) {
            continue;
        }
        let (severity, magnitude) = match code {
            reasons::LATE_ANCHOR => (
                if at_least(
                    u64::from(flags.late_anchor_windows),
                    u64::from(flags.realtime_windows),
                    c.red_late_share,
                ) {
                    PinSeverity::Red
                } else {
                    PinSeverity::Yellow
                },
                Some(u64::from(flags.late_anchor_windows)),
            ),
            reasons::FRAME_TIMING_MISMATCH => (
                // Below the share the code is informational.
                if at_least(
                    u64::from(timing.timing_mismatches),
                    u64::from(timing.scheduled_frames),
                    c.frame_timing_mismatch_share,
                ) {
                    PinSeverity::Yellow
                } else {
                    PinSeverity::Info
                },
                Some(u64::from(timing.timing_mismatches)),
            ),
            reasons::KEY_DISCONTINUITY => (
                PinSeverity::Yellow,
                Some(u64::from(input.verification.key_discontinuities)),
            ),
            reasons::MULTI_DEVICE_OVERLAP => (
                PinSeverity::Yellow,
                Some(u64::from(flags.multi_device_overlap_minutes)),
            ),
            reasons::UNANCHORED_TAIL => (
                PinSeverity::Yellow,
                Some(u64::from(flags.unanchored_tail_links)),
            ),
            _ => (PinSeverity::Yellow, None),
        };
        pins.push(whole(PinKind::EngineReason, severity, code, magnitude));
    }

    for (code, &severity) in &triage.jev_severities {
        pins.push(whole(PinKind::EngineReason, severity, code, None));
    }
    for code in [reasons::ENGINE_ERROR, reasons::FRAME_SKIP_SHARE] {
        if fired(code) {
            pins.push(whole(
                PinKind::EngineReason,
                PinSeverity::Yellow,
                code,
                None,
            ));
        }
    }

    rank_pins(&mut pins);
    pins
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision::{AnchorFlags, MinuteEvidence, Slot, TriageColour, VerificationSummary};
    use crate::heuristic::HeuristicEngine;

    fn evidence(i: u64) -> MinuteEvidence {
        MinuteEvidence {
            minute_start_ms: 1_800_000_000_000 + i * MINUTE_MS,
            time_sec: 55,
            claimed_sec: None,
            change_count: Some(2),
            agent_cloud_sec: Some(0),
            offline_buffered: false,
            injected_hid: false,
        }
    }

    fn input_of(minutes: Vec<MinuteEvidence>) -> TriageInput {
        TriageInput {
            submission_ref: "ref".into(),
            verification: VerificationSummary::default(),
            flags: AnchorFlags::default(),
            slots: vec![Slot {
                minutes: u32::try_from(minutes.len()).unwrap(),
                human_active_sec: 40 * u32::try_from(minutes.len()).unwrap(),
                struggle_credit_sec: 40 * u32::try_from(minutes.len()).unwrap(),
                minute_evidence: minutes,
                ..Slot::default()
            }],
            review: Default::default(),
            frame_timing: Default::default(),
            frame_static: Default::default(),
            frames: vec![],
        }
    }

    fn pins_of(input: &TriageInput) -> (Triage, Vec<AnomalyPin>) {
        let c = Heuristic::default();
        let triage = HeuristicEngine::new(c.clone()).evaluate(input);
        let pins = build_pins(input, &triage, &c);
        (triage, pins)
    }

    #[test]
    fn offline_local_compute_is_informational() {
        let mut minute = evidence(0);
        minute.offline_buffered = true;
        let mut input = input_of(vec![minute]);
        input.flags.offline_buffered_windows = 1;
        let (triage, pins) = pins_of(&input);
        assert_eq!(triage.colour, TriageColour::Green);
        assert_eq!(triage.reasons, [reasons::OFFLINE_BUFFERED]);
        assert!(pins.is_empty());
    }

    #[test]
    fn signed_injection_without_time_still_sets_the_yellow_floor() {
        let mut minute = evidence(0);
        minute.injected_hid = true;
        minute.time_sec = 0;
        let (triage, pins) = pins_of(&input_of(vec![minute]));
        assert_eq!(triage.colour, TriageColour::Yellow);
        assert_eq!(pins[0].kind, PinKind::SyntheticHid);
        assert_eq!(pins[0].severity, PinSeverity::Yellow);
    }

    #[test]
    fn honest_work_has_no_pins() {
        let (triage, pins) = pins_of(&input_of((0..40).map(evidence).collect()));
        assert_eq!(triage.colour, TriageColour::Green, "{:?}", triage.reasons);
        assert!(pins.is_empty());
    }

    #[test]
    fn static_frames_over_the_share_are_one_yellow_pin_and_below_it_nothing() {
        let mut input = input_of((0..40).map(evidence).collect());
        input.frame_static = crate::decision::FrameStatic {
            checked_frames: 8,
            static_frames: 4,
            duplicate_frames: 4,
            uniform_frames: 0,
            skipped_frames: 0,
            ..Default::default()
        };
        let (triage, pins) = pins_of(&input);
        assert_eq!(triage.colour, TriageColour::Yellow);
        let pin = pins
            .iter()
            .find(|p| p.kind == PinKind::StaticFrames)
            .expect("a static frames pin");
        assert_eq!(pin.reason_code, reasons::STATIC_FRAMES);
        assert_eq!(pin.severity, PinSeverity::Yellow);
        assert_eq!(pin.magnitude, Some(4));
        // Below the share, and below the minimum count, it stays silent.
        input.frame_static.static_frames = 3;
        assert!(pins_of(&input).1.is_empty());
        input.frame_static = crate::decision::FrameStatic {
            checked_frames: 3,
            static_frames: 3,
            ..Default::default()
        };
        assert!(pins_of(&input).1.is_empty());
    }

    #[test]
    fn a_failed_or_undecodable_frame_check_is_one_yellow_pin_and_a_budget_skip_nothing() {
        let mut input = input_of((0..40).map(evidence).collect());
        input.frame_static = crate::decision::FrameStatic {
            checked_frames: 2,
            skipped_frames: 3,
            undecodable_frames: 3,
            ..Default::default()
        };
        let (triage, pins) = pins_of(&input);
        assert_eq!(triage.colour, TriageColour::Yellow);
        let pin = pins
            .iter()
            .find(|p| p.kind == PinKind::FrameCheckFailed)
            .expect("a frame check failed pin");
        assert_eq!(pin.reason_code, reasons::FRAME_CHECK_FAILED);
        assert_eq!(pin.severity, PinSeverity::Yellow);
        assert_eq!(pin.magnitude, Some(3));
        input.frame_static = crate::decision::FrameStatic {
            check_failed: true,
            skipped_frames: 9,
            ..Default::default()
        };
        let pins = pins_of(&input).1;
        assert!(pins.iter().any(|p| p.kind == PinKind::FrameCheckFailed));
        // Budget skips alone are a deliberate bound, not a failure.
        input.frame_static = crate::decision::FrameStatic {
            checked_frames: 3,
            skipped_frames: 50,
            ..Default::default()
        };
        assert!(pins_of(&input).1.is_empty());
    }

    #[test]
    fn a_failure_is_one_red_pin_with_its_code() {
        let mut input = input_of(vec![]);
        input.verification.failure = Some("anchor_mismatch".into());
        let triage = crate::decision::Triage {
            colour: TriageColour::Red,
            reasons: vec!["deterministic_failure".into(), "anchor_mismatch".into()],
            jev_severities: Default::default(),
            engine_id: "deterministic".into(),
            rubric_version: "verification/1".into(),
        };
        let pins = build_pins(&input, &triage, &Heuristic::default());
        assert_eq!(pins.len(), 1);
        assert_eq!(pins[0].kind, PinKind::ChainFailure);
        assert_eq!(pins[0].severity, PinSeverity::Red);
        assert_eq!(pins[0].reason_code, "anchor_mismatch");
    }

    #[test]
    fn two_stretches_are_ranked_longest_first_and_synthetic_hid_runs_get_pins() {
        let mut minutes: Vec<MinuteEvidence> = (0..100).map(evidence).collect();
        for i in (0..32).chain(60..95) {
            minutes[i].change_count = Some(0);
        }
        minutes[10].injected_hid = true;
        minutes[11].injected_hid = true;
        let mut input = input_of(minutes);
        input.slots[0].injected_human_active_sec = 1;
        let (triage, pins) = pins_of(&input);
        assert_eq!(triage.colour, TriageColour::Yellow, "{:?}", triage.reasons);
        let stretches: Vec<&AnomalyPin> = pins
            .iter()
            .filter(|p| p.kind == PinKind::ZeroChangeStretch)
            .collect();
        assert_eq!(stretches.len(), 2);
        assert_eq!(stretches[0].minutes, 35);
        assert_eq!(stretches[1].minutes, 32);
        let hid: Vec<&AnomalyPin> = pins
            .iter()
            .filter(|p| p.kind == PinKind::SyntheticHid)
            .collect();
        assert_eq!(hid.len(), 1);
        assert_eq!((hid[0].minutes, hid[0].severity), (2, PinSeverity::Yellow));
        assert!(
            pins.windows(2).all(|w| w[0].severity >= w[1].severity),
            "ranked by severity first"
        );
    }

    #[test]
    fn engine_reasons_without_a_stretch_of_their_own_get_a_pin_each() {
        let mut input = input_of((0..5).map(evidence).collect());
        input.flags.clock_skew = true;
        input.verification.key_discontinuities = 1;
        input.flags.late_anchor_windows = 1;
        input.flags.realtime_windows = 100;
        let (_, pins) = pins_of(&input);
        let codes: Vec<&str> = pins.iter().map(|p| p.reason_code.as_str()).collect();
        for want in ["clock_skew", "key_discontinuity", "late_anchor"] {
            assert!(codes.contains(&want), "{want} in {codes:?}");
        }
        assert!(pins.iter().all(|p| p.kind == PinKind::EngineReason));
    }

    #[test]
    fn pins_are_value_free() {
        let mut input = input_of((0..40).map(evidence).collect());
        input.flags.clock_skew = true;
        let (_, pins) = pins_of(&input);
        let text = serde_json::to_string(&pins).unwrap();
        for forbidden in ["path", "title", "cwd", "model", "prompt", "commit"] {
            assert!(!text.contains(forbidden), "{forbidden} in {text}");
        }
    }
}
