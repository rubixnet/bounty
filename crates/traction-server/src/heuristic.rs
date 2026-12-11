//! `HeuristicEngine`: the deterministic, zero-network default
//! [`DecisionEngine`] (spec S3a, Q21 and Q32). It is a pure function of the
//! [`TriageInput`] and the `[heuristic]` thresholds; it opens no socket and
//! reads no clock.
//!
//! Rules (colour is the worst one that fires):
//! - **Red**: `injected_hid_detected` time at or above `red_injected_share`
//!   of the submitted time (see [`injected_share`]); `late_anchor`
//!   windows at or above `red_late_share` of the submitted realtime windows.
//!   (The deterministic failures are Red before any engine runs; the engine
//!   also returns Red for one, defensively.) **The injection rule can only
//!   trigger today on Linux X11**, the one presence backend with an
//!   injection signal (`docs/protocol.md` 2b).
//! - **Yellow**: `clock_skew`; a key
//!   discontinuity; `self_built`; Project minutes shared with another device
//!   at or above `multi_device_overlap_share`; a Zero-Change Stretch of at
//!   least `zero_change_stretch_minutes` (see [`zero_change_stretches`]); an
//!   Impossible Offline Cloud Session share at or above
//!   `impossible_offline_share` (see [`impossible_offline_runs`]; never Red
//!   alone, and pure local-model or manual offline time never counts);
//!   user-redacted Frames at or above `redacted_yellow_pct` (never Red;
//!   Expired Frames are counted apart); Credited Time at or below
//!   `yellow_credit_ratio` of Human Active Time; and, so that a small amount
//!   of a Red signal is still seen by a human, any `late_anchor` window or
//!   injected minute below the Red share, and an unanchored chain tail.
//! - `heuristic/2` replaced the unsigned-marks `long_run_without_marks`
//!   rule: the new detectors read signed Work Bucket fields only (ADR 0005).
//! - **Frames (Step 3c)**: scheduled Frames with a `frame_timing_mismatch`
//!   at or above `frame_timing_mismatch_share` of the nonce-scheduled Frames
//!   are Yellow, never Red; fewer are informational, as are local-jitter
//!   Frames and too-young `expired` claims.
//! - **Green**: none of the above. Green is a fast-track human confirmation,
//!   never an automatic approval.
//! - **Telemetry Tier never changes the colour.** `tier_limited_share` is an
//!   informational reason code only (macOS and Windows ship `reduced`,
//!   Wayland ships `none`; a tier rule would keep those users out of Green).

use crate::config::Heuristic;
use crate::decision::{
    BoxFuture, DecisionEngine, EngineError, MinuteEvidence, Slot, Triage, TriageColour,
    TriageInput, reasons,
};

/// Version of the rule set; bump when a rule changes.
pub const RUBRIC_VERSION: &str = "heuristic/3";
pub const ENGINE_ID: &str = "heuristic";

const MINUTE_MS: u64 = 60_000;

/// A run of consecutive Project minutes found by a detector. `end_ms` is
/// exclusive (the end of the last minute).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MinuteRun {
    pub start_ms: u64,
    pub end_ms: u64,
    pub minutes: u32,
    /// Ranking weight: the seconds of cloud Agent Compute Time for an
    /// offline run, the minutes for a stretch.
    pub magnitude: u64,
}

/// Every minute of every slot, ordered by time.
fn minutes_in_order(slots: &[Slot]) -> Vec<&MinuteEvidence> {
    let mut all: Vec<&MinuteEvidence> = slots.iter().flat_map(|s| &s.minute_evidence).collect();
    all.sort_by_key(|m| m.minute_start_ms);
    all
}

/// Maximal runs of adjacent minutes for which `weight` is `Some`; a minute
/// without a weight, or a missing minute, ends the run.
fn runs_of(
    slots: &[Slot],
    weight: impl Fn(&MinuteEvidence) -> Option<u64>,
    include_minutes: u32,
    magnitude_is_weight: bool,
) -> Vec<MinuteRun> {
    let mut runs: Vec<MinuteRun> = Vec::new();
    let mut open: Option<MinuteRun> = None;
    for m in minutes_in_order(slots) {
        let Some(w) = weight(m) else {
            runs.extend(open.take());
            continue;
        };
        let add = if magnitude_is_weight { w } else { 1 };
        open = match open {
            Some(mut run) if run.end_ms == m.minute_start_ms => {
                run.end_ms += MINUTE_MS;
                run.minutes += 1;
                run.magnitude += add;
                Some(run)
            }
            previous => {
                runs.extend(previous);
                Some(MinuteRun {
                    start_ms: m.minute_start_ms,
                    end_ms: m.minute_start_ms + MINUTE_MS,
                    minutes: 1,
                    magnitude: add,
                })
            }
        };
    }
    runs.extend(open);
    runs.retain(|r| r.minutes >= include_minutes);
    runs
}

/// Zero-Change Stretches: maximal runs of consecutive Project minutes, each
/// with `human_active_sec + agent_compute_sec > 0` and
/// `file_mutations + commits_human + commits_agent == 0`, of at least
/// `min_minutes`. A minute with no time breaks a run (idle is not a
/// stretch), and so does a `traction-rules/1` minute, whose change evidence
/// is absent rather than zero. Signed fields only.
pub fn zero_change_stretches(slots: &[Slot], min_minutes: u32) -> Vec<MinuteRun> {
    runs_of(
        slots,
        |m| (m.time_sec > 0 && m.change_count == Some(0)).then_some(1),
        min_minutes.max(1),
        false,
    )
}

/// Impossible Offline Cloud Sessions: runs of minutes the server tagged
/// `offline_buffered` that hold signed cloud Agent Compute Time. A cloud
/// model cannot run with no network. `ollama` and manual time are never in
/// `agent_cloud_sec`, so they yield nothing. The magnitude is the cloud
/// seconds of the run.
pub fn impossible_offline_runs(slots: &[Slot]) -> Vec<MinuteRun> {
    runs_of(
        slots,
        |m| match (m.offline_buffered, m.agent_cloud_sec) {
            (true, Some(cloud)) if cloud > 0 => Some(u64::from(cloud)),
            _ => None,
        },
        1,
        true,
    )
}

/// Runs of adjacent minutes whose signed bucket carries
/// `injected_hid_detected`; the magnitude is the minutes of the run.
pub fn injected_runs(slots: &[Slot]) -> Vec<MinuteRun> {
    runs_of(slots, |m| m.injected_hid.then_some(1), 1, false)
}

/// `(injected seconds, whole seconds)` for the `red_injected_share` rule.
///
/// A minute flagged `injected_hid_detected` credits no Human Active Time (the
/// flag withholds it), so a share of Human Active Time alone could never
/// fire for a jiggler. Where a slot carries its signed minutes, an injected
/// minute counts its whole `time_sec` (the time the jiggler vouched for) on
/// both sides; a slot without minute evidence falls back to its injected
/// Human Active Time. Signed fields only.
pub(crate) fn injected_share(slots: &[Slot]) -> (u64, u64) {
    let (mut injected, mut whole) = (0u64, 0u64);
    for slot in slots {
        let flagged: u64 = slot
            .minute_evidence
            .iter()
            .filter(|m| m.injected_hid)
            .map(|m| u64::from(m.time_sec))
            .sum();
        whole += u64::from(slot.human_active_sec) + flagged;
        injected += if flagged > 0 {
            flagged
        } else {
            u64::from(slot.injected_human_active_sec)
        };
    }
    (injected, whole)
}

/// `(cloud seconds in offline minutes, all cloud seconds)` of the Project.
pub fn offline_cloud_seconds(slots: &[Slot]) -> (u64, u64) {
    let mut offline = 0;
    let mut total = 0;
    for m in minutes_in_order(slots) {
        let cloud = u64::from(m.agent_cloud_sec.unwrap_or(0));
        total += cloud;
        if m.offline_buffered {
            offline += cloud;
        }
    }
    (offline, total)
}

#[derive(Debug, Clone)]
pub struct HeuristicEngine {
    config: Heuristic,
}

impl HeuristicEngine {
    pub fn new(config: Heuristic) -> Self {
        Self { config }
    }

    /// The synchronous core of [`DecisionEngine::triage`].
    pub fn evaluate(&self, input: &TriageInput) -> Triage {
        let c = &self.config;
        let flags = &input.flags;
        let mut red = Vec::new();
        let mut yellow = Vec::new();
        let mut info = Vec::new();

        if let Some(failure) = &input.verification.failure {
            red.push(reasons::DETERMINISTIC_FAILURE.to_owned());
            red.push(failure.clone());
        }

        let (injected, whole) = injected_share(&input.slots);
        if injected > 0
            || minutes_in_order(&input.slots)
                .iter()
                .any(|m| m.injected_hid)
        {
            if at_least(injected, whole, c.red_injected_share) {
                red.push(reasons::INJECTED_HID_DETECTED.to_owned());
            } else {
                yellow.push(reasons::INJECTED_HID_DETECTED.to_owned());
            }
        }

        if flags.late_anchor_windows > 0 {
            if at_least(
                u64::from(flags.late_anchor_windows),
                u64::from(flags.realtime_windows),
                c.red_late_share,
            ) {
                red.push(reasons::LATE_ANCHOR.to_owned());
            } else {
                yellow.push(reasons::LATE_ANCHOR.to_owned());
            }
        }

        if flags.offline_buffered_windows > 0 {
            info.push(reasons::OFFLINE_BUFFERED.to_owned());
        }
        if flags.clock_skew {
            yellow.push(reasons::CLOCK_SKEW.to_owned());
        }
        if input.verification.key_discontinuities > 0 {
            yellow.push(reasons::KEY_DISCONTINUITY.to_owned());
        }
        if flags.self_built {
            yellow.push(reasons::SELF_BUILT.to_owned());
        }
        if flags.multi_device_overlap_minutes > 0
            && at_least(
                u64::from(flags.multi_device_overlap_minutes),
                u64::from(flags.active_minutes),
                c.multi_device_overlap_share,
            )
        {
            yellow.push(reasons::MULTI_DEVICE_OVERLAP.to_owned());
        }
        if !zero_change_stretches(&input.slots, c.zero_change_stretch_minutes).is_empty() {
            yellow.push(reasons::ZERO_CHANGE_STRETCH.to_owned());
        }
        let (offline_cloud, all_cloud) = offline_cloud_seconds(&input.slots);
        if offline_cloud > 0 && at_least(offline_cloud, all_cloud, c.impossible_offline_share) {
            yellow.push(reasons::IMPOSSIBLE_OFFLINE_CLOUD_SESSION.to_owned());
        }
        let redacted = input.verification.redacted_user_pct;
        if redacted > 0.0 && redacted >= c.redacted_yellow_pct {
            yellow.push(reasons::REDACTED_SHARE.to_owned());
        }
        let credit: u64 = input
            .slots
            .iter()
            .map(|s| u64::from(s.struggle_credit_sec))
            .sum();
        if at_most(credit, input.human_active_sec(), c.yellow_credit_ratio) {
            yellow.push(reasons::LOW_CREDIT_RATIO.to_owned());
        }
        if flags.unanchored_tail_links > 0 {
            yellow.push(reasons::UNANCHORED_TAIL.to_owned());
        }

        let timing = &input.frame_timing;
        if timing.timing_mismatches > 0 {
            if at_least(
                u64::from(timing.timing_mismatches),
                u64::from(timing.scheduled_frames),
                c.frame_timing_mismatch_share,
            ) {
                yellow.push(reasons::FRAME_TIMING_MISMATCH.to_owned());
            } else {
                info.push(reasons::FRAME_TIMING_MISMATCH.to_owned());
            }
        }
        let st = &input.frame_static;
        if st.checked_frames >= c.static_frame_min_frames
            && at_least(
                u64::from(st.static_frames),
                u64::from(st.checked_frames),
                c.static_frame_share,
            )
        {
            yellow.push(reasons::STATIC_FRAMES.to_owned());
        }
        // A check that did not run, or a verified Frame it could not decode,
        // must not read as clean: Yellow, never Red on its own.
        if st.check_failed || st.undecodable_frames > 0 {
            yellow.push(reasons::FRAME_CHECK_FAILED.to_owned());
        }
        if timing.local_jitter_frames > 0 {
            info.push(reasons::LOCAL_JITTER_FRAMES.to_owned());
        }
        if input.verification.expired_claims_too_young > 0 {
            info.push(reasons::EXPIRED_CLAIM_TOO_YOUNG.to_owned());
        }

        if input.slots.iter().any(|s| s.tier_limited_minutes > 0) {
            info.push(reasons::TIER_LIMITED_SHARE.to_owned());
        }

        let colour = if !red.is_empty() {
            TriageColour::Red
        } else if !yellow.is_empty() {
            TriageColour::Yellow
        } else {
            TriageColour::Green
        };
        let mut all = red;
        all.extend(yellow);
        all.extend(info);
        Triage {
            colour,
            reasons: all,
            jev_severities: Default::default(),
            engine_id: ENGINE_ID.into(),
            rubric_version: RUBRIC_VERSION.into(),
        }
    }
}

/// `part / whole >= share`, in integers where possible (`whole` of 0 never
/// reaches a share).
pub(crate) fn at_least(part: u64, whole: u64, share: f64) -> bool {
    whole > 0 && (part as f64) >= (whole as f64) * share
}

fn at_most(part: u64, whole: u64, share: f64) -> bool {
    whole > 0 && (part as f64) <= (whole as f64) * share
}

impl DecisionEngine for HeuristicEngine {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }

    fn triage<'a>(&'a self, input: &'a TriageInput) -> BoxFuture<'a, Result<Triage, EngineError>> {
        Box::pin(async move { Ok(self.evaluate(input)) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decision::{AnchorFlags, SLOT_MS, Slot, VerificationSummary};

    fn engine() -> HeuristicEngine {
        HeuristicEngine::new(Heuristic::default())
    }

    /// A busy slot with marks and a healthy credit: ordinary honest work.
    fn honest_slot(index: u64) -> Slot {
        Slot {
            slot_start_ms: index * SLOT_MS,
            minutes: 15,
            human_active_sec: 600,
            agent_compute_sec: 300,
            struggle_credit_sec: 400,
            commits_human: 1,
            ..Slot::default()
        }
    }

    fn green_input() -> TriageInput {
        TriageInput {
            submission_ref: "r".into(),
            verification: VerificationSummary {
                chains: 1,
                links: 9,
                key_pinned: true,
                ..VerificationSummary::default()
            },
            flags: AnchorFlags {
                realtime_windows: 20,
                active_minutes: 45,
                ..AnchorFlags::default()
            },
            slots: (0..3).map(honest_slot).collect(),
            review: crate::decision::ReviewContext::Submitted,
            frame_timing: Default::default(),
            frame_static: Default::default(),
            frames: Vec::new(),
        }
    }

    fn verdict_of(input: &TriageInput) -> (TriageColour, Vec<String>) {
        let triage = engine().evaluate(input);
        assert_eq!(triage.engine_id, "heuristic");
        assert_eq!(triage.rubric_version, RUBRIC_VERSION);
        (triage.colour, triage.reasons)
    }

    #[test]
    fn honest_work_is_green_with_no_reasons() {
        assert_eq!(verdict_of(&green_input()), (TriageColour::Green, vec![]));
    }

    #[test]
    fn a_deterministic_failure_is_red() {
        let mut input = green_input();
        input.verification.failure = Some("tip_mismatch".into());
        let (colour, reasons) = verdict_of(&input);
        assert_eq!(colour, TriageColour::Red);
        assert!(reasons.contains(&"tip_mismatch".to_owned()));
    }

    #[test]
    fn injected_input_is_red_at_the_share_and_yellow_below_it() {
        let mut input = green_input();
        // 1800 s of Human Active Time in total; 10% is 180 s.
        input.slots[0].injected_human_active_sec = 180;
        assert_eq!(verdict_of(&input).0, TriageColour::Red);
        input.slots[0].injected_human_active_sec = 179;
        let (colour, reasons) = verdict_of(&input);
        assert_eq!(colour, TriageColour::Yellow);
        assert_eq!(reasons, ["injected_hid_detected"]);
    }

    #[test]
    fn a_jiggled_minute_credits_no_human_time_yet_still_counts_toward_the_share() {
        // Jiggled minutes hold Agent Compute only (the flag withholds Human
        // Active Time), so the share is read from the signed minutes.
        let mut input = green_input();
        let hid = |i: u64, injected: bool| MinuteEvidence {
            injected_hid: injected,
            ..minute(i, 60, Some(1))
        };
        // 1800 s of Human Active Time; the share is of 1800 s + injected.
        // 2 of 22 minutes injected: 120 s of 1920 s is below 10%.
        let mut minutes: Vec<MinuteEvidence> = (0..20).map(|i| hid(i, false)).collect();
        minutes.extend([hid(20, true), hid(21, true)]);
        input.slots[0].minute_evidence = minutes.clone();
        let (colour, reasons) = verdict_of(&input);
        assert_eq!(colour, TriageColour::Yellow, "{reasons:?}");
        assert!(reasons.contains(&"injected_hid_detected".to_owned()));
        // 4 injected minutes: 240 s of 2040 s is above 10%.
        minutes.extend([hid(22, true), hid(23, true)]);
        input.slots[0].minute_evidence = minutes;
        let (colour, reasons) = verdict_of(&input);
        assert_eq!(colour, TriageColour::Red, "{reasons:?}");
    }

    #[test]
    fn late_anchors_are_red_at_the_share_and_yellow_below_it() {
        let mut input = green_input();
        input.flags.late_anchor_windows = 1; // 1 of 20 realtime windows = 5%
        assert_eq!(
            verdict_of(&input),
            (TriageColour::Red, vec!["late_anchor".into()])
        );
        input.flags.realtime_windows = 21;
        assert_eq!(
            verdict_of(&input),
            (TriageColour::Yellow, vec!["late_anchor".into()])
        );
    }

    #[test]
    fn each_yellow_signal_alone_makes_yellow() {
        type Edit = fn(&mut TriageInput);
        let cases: [(&str, Edit); 6] = [
            ("clock_skew", |i| i.flags.clock_skew = true),
            ("key_discontinuity", |i| {
                i.verification.key_discontinuities = 1
            }),
            ("self_built", |i| i.flags.self_built = true),
            ("multi_device_overlap", |i| {
                i.flags.multi_device_overlap_minutes = 5
            }),
            ("low_credit_ratio", |i| {
                for s in &mut i.slots {
                    s.struggle_credit_sec = 90; // 15% of 600
                }
            }),
            ("unanchored_tail", |i| i.flags.unanchored_tail_links = 2),
        ];
        for (code, edit) in cases {
            let mut input = green_input();
            edit(&mut input);
            let (colour, reasons) = verdict_of(&input);
            assert_eq!(colour, TriageColour::Yellow, "{code}");
            assert_eq!(reasons, [code], "{code}");
        }
    }

    #[test]
    fn the_overlap_share_and_credit_ratio_boundaries() {
        let mut input = green_input();
        input.flags.multi_device_overlap_minutes = 4; // 4/45 < 10%
        assert_eq!(verdict_of(&input).0, TriageColour::Green);
        input.flags.multi_device_overlap_minutes = 5; // 5/45 >= 10%
        assert_eq!(verdict_of(&input).0, TriageColour::Yellow);
        let mut input = green_input();
        for s in &mut input.slots {
            s.struggle_credit_sec = 91; // just above 15%
        }
        assert_eq!(verdict_of(&input).0, TriageColour::Green);
    }

    #[test]
    fn injected_agent_seconds_do_not_enter_the_credit_denominator() {
        let mut input = green_input();
        input.slots.truncate(1);
        input.slots[0].struggle_credit_sec = 91;
        let mut injected = minute(0, 60, Some(1));
        injected.injected_hid = true;
        input.slots[0].minute_evidence.push(injected);
        let (_, codes) = verdict_of(&input);
        assert!(codes.contains(&reasons::INJECTED_HID_DETECTED.to_owned()));
        assert!(!codes.contains(&reasons::LOW_CREDIT_RATIO.to_owned()));
    }

    /// One minute of evidence at index `i` (minutes since the epoch).
    fn minute(i: u64, time_sec: u32, change: Option<u32>) -> MinuteEvidence {
        MinuteEvidence {
            minute_start_ms: i * MINUTE_MS,
            time_sec,
            claimed_sec: None,
            change_count: change,
            agent_cloud_sec: change.map(|_| 0),
            offline_buffered: false,
            injected_hid: false,
        }
    }

    /// Slots of 15 minutes holding `minutes`, as the server builds them.
    fn slots_of(minutes: Vec<MinuteEvidence>) -> Vec<Slot> {
        let mut slots: std::collections::BTreeMap<u64, Slot> = Default::default();
        for m in minutes {
            let start = m.minute_start_ms / crate::decision::SLOT_MS * crate::decision::SLOT_MS;
            let slot = slots.entry(start).or_insert_with(|| Slot {
                slot_start_ms: start,
                ..Slot::default()
            });
            slot.minutes += 1;
            slot.minute_evidence.push(m);
        }
        slots.into_values().collect()
    }

    #[test]
    fn a_stretch_is_found_at_n_minutes_and_not_at_n_minus_one() {
        for (len, found) in [(29u64, false), (30, true), (31, true)] {
            let slots = slots_of((100..100 + len).map(|i| minute(i, 40, Some(0))).collect());
            let runs = zero_change_stretches(&slots, 30);
            assert_eq!(!runs.is_empty(), found, "{len} minutes");
            if found {
                assert_eq!(
                    runs,
                    [MinuteRun {
                        start_ms: 100 * MINUTE_MS,
                        end_ms: (100 + len) * MINUTE_MS,
                        minutes: len as u32,
                        magnitude: len,
                    }]
                );
            }
        }
    }

    #[test]
    fn a_no_time_minute_a_change_or_a_gap_breaks_a_stretch() {
        let base = |cut: u64, replacement: Option<MinuteEvidence>| {
            let mut minutes: Vec<_> = (0..60).map(|i| minute(i, 40, Some(0))).collect();
            match replacement {
                Some(m) => minutes[cut as usize] = m,
                None => {
                    minutes.remove(cut as usize);
                }
            }
            slots_of(minutes)
        };
        // Cut at 29: runs of 29 and 30 minutes, so the second still counts.
        assert_eq!(
            zero_change_stretches(&base(29, Some(minute(29, 0, Some(0)))), 30).len(),
            1,
            "idle breaks the run"
        );
        assert_eq!(
            zero_change_stretches(&base(30, Some(minute(30, 0, Some(0)))), 31).len(),
            0
        );
        assert_eq!(
            zero_change_stretches(&base(30, Some(minute(30, 40, Some(1)))), 31).len(),
            0,
            "a mutation or commit breaks the run"
        );
        assert_eq!(zero_change_stretches(&base(30, None), 31).len(), 0, "a gap");
        assert_eq!(zero_change_stretches(&base(30, None), 30).len(), 1);
    }

    #[test]
    fn a_stretch_straddles_slots_and_agent_only_time_counts() {
        // Minutes 10..50 span the slots at minutes 0, 15, 30 and 45.
        let minutes = (10..50)
            .map(|i| MinuteEvidence {
                time_sec: 0,
                ..minute(i, 0, Some(0))
            })
            .map(|mut m| {
                m.time_sec = 0;
                m
            })
            .collect::<Vec<_>>();
        assert!(zero_change_stretches(&slots_of(minutes), 30).is_empty());
        // Agent Compute Time alone is time: the caller sums it into `time_sec`.
        let minutes = (10..50).map(|i| minute(i, 25, Some(0))).collect();
        let slots = slots_of(minutes);
        assert!(slots.len() >= 3);
        let runs = zero_change_stretches(&slots, 30);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].minutes, 40);
    }

    #[test]
    fn rules_1_rows_with_absent_evidence_never_form_a_stretch() {
        let slots = slots_of((0..120).map(|i| minute(i, 40, None)).collect());
        assert!(zero_change_stretches(&slots, 30).is_empty());
        let mut input = green_input();
        input.slots = slots;
        assert_eq!(verdict_of(&input).0, TriageColour::Green);
    }

    #[test]
    fn a_stretch_is_yellow_and_names_its_reason() {
        let mut input = green_input();
        input.slots = slots_of((0..30).map(|i| minute(i, 40, Some(0))).collect());
        assert_eq!(
            verdict_of(&input),
            (TriageColour::Yellow, vec!["zero_change_stretch".into()])
        );
        input.slots = slots_of((0..29).map(|i| minute(i, 40, Some(0))).collect());
        assert_eq!(verdict_of(&input).0, TriageColour::Green);
    }

    fn cloud_minute(i: u64, cloud: u32, offline: bool) -> MinuteEvidence {
        MinuteEvidence {
            minute_start_ms: i * MINUTE_MS,
            time_sec: cloud,
            claimed_sec: None,
            change_count: Some(1),
            agent_cloud_sec: Some(cloud),
            offline_buffered: offline,
            injected_hid: false,
        }
    }

    #[test]
    fn offline_cloud_minutes_group_into_runs_and_are_yellow_at_the_share() {
        // 100 s online cloud, then two offline minutes (10 s each), a gap,
        // then one more offline minute: 30 s offline of 130 s is above 10%.
        let slots = slots_of(vec![
            cloud_minute(0, 100, false),
            cloud_minute(1, 10, true),
            cloud_minute(2, 10, true),
            cloud_minute(5, 10, true),
        ]);
        let runs = impossible_offline_runs(&slots);
        assert_eq!(
            runs,
            [
                MinuteRun {
                    start_ms: MINUTE_MS,
                    end_ms: 3 * MINUTE_MS,
                    minutes: 2,
                    magnitude: 20
                },
                MinuteRun {
                    start_ms: 5 * MINUTE_MS,
                    end_ms: 6 * MINUTE_MS,
                    minutes: 1,
                    magnitude: 10
                },
            ]
        );
        let mut input = green_input();
        input.slots = slots;
        assert_eq!(
            verdict_of(&input),
            (
                TriageColour::Yellow,
                vec!["impossible_offline_cloud_session".into()]
            )
        );
    }

    #[test]
    fn the_offline_cloud_share_boundary_and_it_is_never_red() {
        let with_offline = |offline: u32| {
            let mut input = green_input();
            input.slots = slots_of(vec![
                cloud_minute(0, 900 - offline, false),
                cloud_minute(5, offline, true),
            ]);
            verdict_of(&input)
        };
        // 10% of 1000 s is 100 s; use totals of 1000.
        let at = |offline: u32| {
            let mut input = green_input();
            input.slots = slots_of(vec![
                cloud_minute(0, 1000 - offline, false),
                cloud_minute(5, offline, true),
            ]);
            verdict_of(&input).0
        };
        assert_eq!(at(100), TriageColour::Yellow);
        assert_eq!(at(99), TriageColour::Green);
        // Everything offline is still only Yellow.
        assert_eq!(with_offline(900).0, TriageColour::Yellow);
        let mut input = green_input();
        input.slots = slots_of(vec![cloud_minute(0, 600, true)]);
        assert_eq!(verdict_of(&input).0, TriageColour::Yellow);
    }

    #[test]
    fn offline_local_model_and_manual_time_yield_nothing() {
        // `agent_cloud_sec` is zero for an `ollama` minute and for manual
        // work, however much Agent Compute Time or Human Active Time there is.
        let slots = slots_of(
            (0..20)
                .map(|i| MinuteEvidence {
                    minute_start_ms: i * MINUTE_MS,
                    time_sec: 55,
                    claimed_sec: None,
                    change_count: Some(2),
                    agent_cloud_sec: Some(0),
                    offline_buffered: true,
                    injected_hid: false,
                })
                .collect(),
        );
        assert!(impossible_offline_runs(&slots).is_empty());
        let mut input = green_input();
        input.slots = slots;
        let (colour, why) = verdict_of(&input);
        assert_eq!(colour, TriageColour::Green, "{why:?}");
        // Rules/1 rows (absent evidence) are not offline cloud either.
        let slots = slots_of(vec![MinuteEvidence {
            minute_start_ms: 0,
            time_sec: 55,
            claimed_sec: None,
            change_count: None,
            agent_cloud_sec: None,
            offline_buffered: true,
            injected_hid: false,
        }]);
        assert!(impossible_offline_runs(&slots).is_empty());
    }

    #[test]
    fn a_mixed_minute_counts_only_its_cloud_seconds() {
        // Ticket 04: an overlap minute's cloud seconds are cloud, local-only
        // seconds stay local. 5 s cloud of 60 s of agent time, offline.
        let slots = slots_of(vec![
            MinuteEvidence {
                time_sec: 60,
                agent_cloud_sec: Some(5),
                ..cloud_minute(0, 5, true)
            },
            cloud_minute(3, 995, false),
        ]);
        assert_eq!(offline_cloud_seconds(&slots), (5, 1000));
        let mut input = green_input();
        input.slots = slots;
        assert_eq!(verdict_of(&input).0, TriageColour::Green, "0.5% < 10%");
    }

    #[test]
    fn redacted_share_is_yellow_at_the_threshold_never_red_and_expired_is_apart() {
        let with = |redacted: f64, expired: f64| {
            let mut input = green_input();
            input.verification.frame_count = 20;
            input.verification.redacted_user_pct = redacted;
            input.verification.expired_pct = expired;
            verdict_of(&input)
        };
        assert_eq!(
            with(25.0, 0.0),
            (TriageColour::Yellow, vec!["redacted_share".into()])
        );
        assert_eq!(with(24.9, 0.0).0, TriageColour::Green);
        assert_eq!(with(100.0, 0.0).0, TriageColour::Yellow, "never Red");
        assert_eq!(
            with(0.0, 100.0).0,
            TriageColour::Green,
            "expired counted apart"
        );
        assert_eq!(with(10.0, 90.0).0, TriageColour::Green);
    }

    #[test]
    fn the_thresholds_come_from_config() {
        let engine = HeuristicEngine::new(Heuristic {
            zero_change_stretch_minutes: 10,
            redacted_yellow_pct: 5.0,
            impossible_offline_share: 0.5,
            ..Heuristic::default()
        });
        let mut input = green_input();
        input.slots = slots_of((0..10).map(|i| minute(i, 40, Some(0))).collect());
        input.verification.frame_count = 20;
        input.verification.redacted_user_pct = 5.0;
        let triage = engine.evaluate(&input);
        assert_eq!(triage.reasons, ["zero_change_stretch", "redacted_share"]);
    }

    #[test]
    fn telemetry_tier_never_changes_the_colour() {
        let mut input = green_input();
        for s in &mut input.slots {
            s.tier_limited_minutes = 15;
        }
        let (colour, reasons) = verdict_of(&input);
        assert_eq!(colour, TriageColour::Green);
        assert_eq!(reasons, ["tier_limited_share"]);
        // And it does not hide or soften a Yellow either.
        input.flags.clock_skew = true;
        let (colour, reasons) = verdict_of(&input);
        assert_eq!(colour, TriageColour::Yellow);
        assert_eq!(reasons, ["clock_skew", "tier_limited_share"]);
    }

    #[test]
    fn red_lists_the_yellow_reasons_too() {
        let mut input = green_input();
        input.flags.late_anchor_windows = 5;
        input.flags.clock_skew = true;
        let (colour, reasons) = verdict_of(&input);
        assert_eq!(colour, TriageColour::Red);
        assert_eq!(reasons, ["late_anchor", "clock_skew"]);
    }

    #[test]
    fn no_human_time_means_no_ratio_rules() {
        let mut input = green_input();
        input.slots = vec![];
        input.flags.active_minutes = 0;
        assert_eq!(verdict_of(&input).0, TriageColour::Green);
    }

    /// Zero network: the engine completes when polled outside any runtime
    /// (a tokio socket or timer would panic there), and its source names no
    /// networking crate.
    #[test]
    fn the_engine_runs_with_no_network_and_no_runtime() {
        use std::future::Future;
        use std::task::{Context, Poll, Waker};
        let engine = engine();
        let input = green_input();
        let mut future = Box::pin(engine.triage(&input));
        let mut cx = Context::from_waker(Waker::noop());
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(Ok(triage)) => assert_eq!(triage.colour, TriageColour::Green),
            other => panic!("the engine must finish on its first poll: {other:?}"),
        }
        let source = include_str!("heuristic.rs");
        let code = source.split("#[cfg(test)]").next().unwrap();
        for banned in [
            "ureq",
            "std::net",
            "tokio::net",
            "reqwest",
            "hyper",
            "TcpStream",
        ] {
            assert!(!code.contains(banned), "{banned} in the engine");
        }
    }

    #[test]
    fn frame_timing_mismatches_are_yellow_at_the_share_and_never_red() {
        let with = |mismatches: u32, scheduled: u32| {
            let mut input = green_input();
            input.frame_timing = crate::decision::FrameTiming {
                scheduled_frames: scheduled,
                timing_mismatches: mismatches,
                local_jitter_frames: 3,
            };
            verdict_of(&input)
        };
        let (colour, why) = with(1, 10);
        assert_eq!(colour, TriageColour::Yellow);
        assert!(why.contains(&reasons::FRAME_TIMING_MISMATCH.to_owned()));
        let (colour, why) = with(10, 10);
        assert_eq!(colour, TriageColour::Yellow, "never Red on its own");
        assert!(why.contains(&reasons::LOCAL_JITTER_FRAMES.to_owned()));
        let (colour, why) = with(1, 11);
        assert_eq!(colour, TriageColour::Green, "below the share: shown only");
        assert!(why.contains(&reasons::FRAME_TIMING_MISMATCH.to_owned()));
        let (colour, why) = with(0, 10);
        assert_eq!(colour, TriageColour::Green);
        assert_eq!(why, vec![reasons::LOCAL_JITTER_FRAMES.to_owned()]);
    }

    #[test]
    fn a_failed_or_undecodable_frame_check_is_yellow_and_never_red() {
        let with = |st: crate::decision::FrameStatic| {
            let mut input = green_input();
            input.frame_static = st;
            verdict_of(&input)
        };
        let (colour, why) = with(crate::decision::FrameStatic {
            check_failed: true,
            skipped_frames: 5,
            ..Default::default()
        });
        assert_eq!(colour, TriageColour::Yellow);
        assert!(why.contains(&reasons::FRAME_CHECK_FAILED.to_owned()));
        let (colour, why) = with(crate::decision::FrameStatic {
            checked_frames: 9,
            skipped_frames: 1,
            undecodable_frames: 1,
            ..Default::default()
        });
        assert_eq!(colour, TriageColour::Yellow, "never Red on its own");
        assert!(why.contains(&reasons::FRAME_CHECK_FAILED.to_owned()));
        // Frames skipped only for the budget are a deliberate bound.
        let (colour, why) = with(crate::decision::FrameStatic {
            checked_frames: 9,
            skipped_frames: 40,
            ..Default::default()
        });
        assert_eq!(colour, TriageColour::Green);
        assert!(!why.contains(&reasons::FRAME_CHECK_FAILED.to_owned()));
    }
}
