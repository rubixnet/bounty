//! The Struggle Flamegraph's data and first-paint markup (spec 5b-2), as pure
//! functions so they run on all 3 OSes without a database.
//!
//! - [`build_series`] reads the submitted timeline for the synchronized tracks
//!   and the Session Audit Strip. Separate fields let the page label unsigned
//!   Timeline Marks alongside signed figures.
//! - [`ranked_pins`] orders stored Anomaly Pins with the shared ranking.
//! - [`render_pins`] and [`review_page`] render the first-paint markup, so the
//!   top Anomaly Pin is on screen with no script and no interaction.
//!
//! Nothing here sees a path, title, prompt or file name: it reads only signed
//! bucket fields, value-free pin fields and `unsigned` mark counts.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use traction_core::{AnomalyPin, MINUTE_MS, PinKind, PinSeverity, rank_pins};

use crate::decision::{TriageInput, reasons};

/// Stored pins in the shared ranking order (severity, magnitude, start).
/// A stored list that no longer parses yields no pins rather than an error.
pub fn ranked_pins(stored: &Value) -> Vec<AnomalyPin> {
    let mut pins: Vec<AnomalyPin> = serde_json::from_value(stored.clone()).unwrap_or_default();
    rank_pins(&mut pins);
    pins
}

/// Presents the existing informational Triage reason on the review page.
/// Its range covers the buffered minutes recorded at submission time.
pub(crate) fn offline_sync_finding(input: &TriageInput) -> Option<AnomalyPin> {
    let mut buffered = input
        .slots
        .iter()
        .flat_map(|slot| &slot.minute_evidence)
        .filter(|minute| minute.offline_buffered);
    let first = buffered.next()?.minute_start_ms;
    let (start, last, minutes) = buffered.fold((first, first, 1u32), |(start, last, n), minute| {
        (
            start.min(minute.minute_start_ms),
            last.max(minute.minute_start_ms),
            n + 1,
        )
    });
    Some(AnomalyPin {
        kind: PinKind::EngineReason,
        severity: PinSeverity::Info,
        reason_code: reasons::OFFLINE_BUFFERED.into(),
        start_ms: start,
        end_ms: last.saturating_add(MINUTE_MS),
        minutes,
        magnitude: None,
    })
}

fn int(v: &Value, key: &str) -> i64 {
    v.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn opt(v: &Value, key: &str) -> Option<i64> {
    v.get(key).and_then(Value::as_i64)
}

/// Human, verified-Agent and Unverified Autonomous seconds of one minute,
/// merged under the 60 s cap: Human Active Time first, then Unverified
/// Autonomous Time (a subset of Agent Compute Time), then the rest of the
/// Agent Compute Time. The three never sum above 60.
pub fn merge_under_cap(human: i64, agent: i64, unverified: i64) -> (i64, i64, i64) {
    let human = human.clamp(0, 60);
    let agent = agent.max(0);
    let unverified = unverified.clamp(0, agent).min(60 - human);
    let verified = (agent - unverified.min(agent)).min(60 - human - unverified);
    (human, verified.max(0), unverified)
}

const TIERS: [&str; 4] = ["full", "reduced", "idle_only", "none"];

fn weakest_tier(tiers: &BTreeSet<String>) -> Option<&'static str> {
    TIERS.iter().rev().find(|t| tiers.contains(**t)).copied()
}

fn sum_of(items: &[Value], key: &str) -> i64 {
    items.iter().map(|b| int(b, key)).sum()
}

fn arr<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
}

/// The series for the tracks, strip and scrubber from a submission timeline page.
pub fn build_series(timeline: &Value) -> Value {
    let mut tiers: BTreeSet<String> = BTreeSet::new();
    let mut rollups: Vec<&Value> = Vec::new();
    let mut seen_windows: BTreeSet<(String, i64)> = BTreeSet::new();
    let mut injected_minutes = 0_i64;
    let mut minutes = Vec::new();
    for minute in arr(timeline, "minutes") {
        let start = int(minute, "minute_start_ms");
        let buckets = arr(minute, "work_buckets");
        let marks = arr(minute, "timeline_marks");
        let commits = arr(minute, "commits");
        let (human, agent, unverified) = merge_under_cap(
            sum_of(buckets, "human_active_sec"),
            sum_of(buckets, "agent_compute_sec"),
            sum_of(buckets, "idle_autonomous_sec"),
        );
        let file_mutations = buckets
            .iter()
            .filter_map(|b| opt(b, "file_mutations"))
            .reduce(|a, b| a + b);
        let friction = buckets
            .iter()
            .map(|b| int(b, "axis_friction"))
            .max()
            .unwrap_or(0);
        let injected = buckets
            .iter()
            .any(|b| b.get("injected_hid_detected") == Some(&Value::Bool(true)));
        injected_minutes += i64::from(injected);
        for b in buckets {
            if let Some(t) = b.get("telemetry_tier").and_then(Value::as_str) {
                tiers.insert(t.to_owned());
            }
        }
        for r in arr(minute, "activity_rollups") {
            let key = (
                r.get("device_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                int(r, "window_start_ms"),
            );
            if seen_windows.insert(key) {
                rollups.push(r);
            }
        }
        let mut harnesses: BTreeSet<&str> = BTreeSet::new();
        for m in marks {
            harnesses.extend(arr(m, "harnesses").iter().filter_map(Value::as_str));
        }
        minutes.push(json!({
            "minute_start_ms": start,
            "human_sec": human,
            "agent_sec": agent,
            "agent_compute_sec": sum_of(buckets, "agent_compute_sec"),
            "unverified_sec": unverified,
            "idle_autonomous_sec": sum_of(buckets, "idle_autonomous_sec"),
            "file_mutations": file_mutations,
            "commits_human": sum_of(buckets, "commits_human"),
            "commits_agent": sum_of(buckets, "commits_agent"),
            "github_commits": commits.len(),
            "friction": friction,
            "injected_hid": injected,
            "flags": minute.get("flags").cloned().unwrap_or_else(|| json!([])),
            "unsigned": {
                "label": "unsigned",
                "mutations_manual": sum_of(marks, "mutations_manual"),
                "mutations_harness": sum_of(marks, "mutations_harness"),
                "tool_failures": sum_of(marks, "tool_failures"),
                "turns_started": sum_of(marks, "turns_started"),
                "harnesses": harnesses,
            },
        }));
    }

    // Session Audit Strip: minutes-observed-weighted means over distinct
    // device windows.
    let weight = |r: &&Value| int(r, "minutes_observed").max(0);
    let total: i64 = rollups.iter().map(weight).sum();
    let mean = |f: &dyn Fn(&Value) -> Option<i64>| -> Option<i64> {
        let (num, den) = rollups.iter().fold((0_i64, 0_i64), |(n, d), r| match f(r) {
            Some(x) => (n + x * weight(r), d + weight(r)),
            None => (n, d),
        });
        (den > 0).then(|| (num + den / 2) / den)
    };
    let share = |key: &'static str| {
        mean(&move |r| {
            r.get("category_share_milli")
                .and_then(|c| c.get(key))
                .and_then(Value::as_i64)
        })
    };
    for r in &rollups {
        if let Some(t) = r.get("telemetry_tier").and_then(Value::as_str) {
            tiers.insert(t.to_owned());
        }
    }
    let strip = json!({
        "minutes_observed": total,
        "window_switch_rate_milli": mean(&|r| opt(r, "switch_rate_milli")),
        "category_share_milli": {
            "ide": share("ide"), "terminal": share("terminal"), "browser": share("browser"),
            "ai_desktop": share("ai_desktop"), "other": share("other"),
        },
        "cadence_entropy_milli": mean(&|r| opt(r, "mean_cadence_entropy_milli")),
        "hid_injection_ratio_milli": mean(&|r| opt(r, "injected_ratio_milli")),
        "injected_hid_minutes": injected_minutes,
        "telemetry_tier": weakest_tier(&tiers),
    });
    json!({
        "from_ms": timeline.get("from_ms").cloned().unwrap_or(Value::Null),
        "to_ms": timeline.get("to_ms").cloned().unwrap_or(Value::Null),
        "unsigned_label": "unsigned",
        "minutes": minutes,
        "strip": strip,
    })
}

/// Minimal HTML text escaping (the pages are CSP-locked, this is the second
/// layer).
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn name_of<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn pin_copy(pin: &AnomalyPin) -> (&'static str, &'static str) {
    match (pin.kind, pin.reason_code.as_str()) {
        (PinKind::ChainFailure, _) => (
            "Submission evidence could not be verified",
            "An integrity check failed. Open Technical details to see which check to investigate.",
        ),
        (PinKind::RedactedShare, _) => (
            "Many screenshots were removed by the submitter",
            "The submitter chose to hide these screenshots. Use the remaining timeline evidence to review the work.",
        ),
        (PinKind::ImpossibleOfflineCloudSession, _) => (
            "Cloud AI time marked offline",
            "Traction recorded cloud AI activity during this period, which the server marked as offline. Check the activity around this time.",
        ),
        (PinKind::SyntheticHid, _) => (
            "Simulated keyboard or mouse input detected",
            "The device flagged simulated input in this period. Check the timeline for other evidence of human activity.",
        ),
        (PinKind::ZeroChangeStretch, _) => (
            "Activity without file changes",
            "Traction recorded activity during this stretch without any recorded file changes or commits. Check what was running during this time.",
        ),
        (PinKind::StaticFrames, _) => (
            "Screenshots repeat or show little detail",
            "Several checked screenshots were nearly uniform or repeated. Review the screenshots alongside the recorded activity.",
        ),
        (PinKind::FrameCheckFailed, _) => (
            "Screenshot check incomplete",
            "Traction could not finish checking screenshots for repeats or low detail. Review the evidence that is available.",
        ),
        (PinKind::EngineReason, reasons::OFFLINE_BUFFERED) => (
            "Activity synced later",
            "This activity was uploaded later in a batch. Manual work and local AI can legitimately happen offline.",
        ),
        (PinKind::EngineReason, reasons::SELF_BUILT) => (
            "Build signature unavailable",
            "Traction could not verify a CI build signature for the daemon that collected this activity. This finding calls for a routine spot check.",
        ),
        (PinKind::EngineReason, reasons::CLOCK_SKEW) => (
            "Device and server clocks disagreed",
            "The recorded times differ from what the server expected. Check the order of activity on the timeline.",
        ),
        (PinKind::EngineReason, reasons::KEY_DISCONTINUITY) => (
            "Device signing history has a break",
            "The device's signed history contains a break. Review the evidence around the change.",
        ),
        (PinKind::EngineReason, reasons::LATE_ANCHOR) => (
            "Live activity records arrived late",
            "The server received some records marked as live after their expected arrival time. Check the timing of the work.",
        ),
        (PinKind::EngineReason, reasons::FRAME_TIMING_MISMATCH) => (
            "Screenshot timing differed from the schedule",
            "Some screenshots did not match the server's timing checks. Compare the submitted screenshots with the timeline.",
        ),
        (PinKind::EngineReason, reasons::MULTI_DEVICE_OVERLAP) => (
            "Activity overlapped on multiple devices",
            "More than one device recorded activity at the same time. Check the timeline when assessing the submitted hours.",
        ),
        (PinKind::EngineReason, reasons::LOW_CREDIT_RATIO) => (
            "Limited evidence of productive struggle",
            "Traction assigned little Productive Struggle credit relative to Human Active Time. Look for changes, testing, and debugging on the timeline.",
        ),
        (PinKind::EngineReason, reasons::UNANCHORED_TAIL) => (
            "Recent activity was submitted before sync",
            "The most recent records had no matching server receipt at submission. Check the end of the timeline.",
        ),
        (PinKind::EngineReason, reasons::ENGINE_ERROR) => (
            "Automated review could not finish",
            "An automated check failed to return a result. Review the available evidence manually.",
        ),
        (PinKind::EngineReason, reasons::FRAME_SKIP_SHARE) => (
            "Some screenshots were skipped during automated review",
            "The automated review could use only some of the supplied screenshots. Check the available screenshots and activity together.",
        ),
        (PinKind::EngineReason, _) => (
            "Finding needs a closer look",
            "A review check flagged this submission. Check the timeline for context and open Technical details for the exact reason code.",
        ),
    }
}

/// The ranked pin list as first-paint markup. Each button carries the
/// interval in `data-start-ms` / `data-end-ms` for the page script.
pub fn render_pins(pins: &[AnomalyPin]) -> String {
    if pins.is_empty() {
        return "<p id=\"no-pins\">0 findings. Traction found nothing to flag.</p>".into();
    }
    let mut out = format!(
        "<p id=\"pin-count\"><strong>{} {}</strong></p>\
         <p>Traction found activity or build details worth checking. Findings are ranked within \
         this submission. Select a finding to inspect its time range on the timeline.</p>\
         <ol id=\"pin-list\" role=\"list\">",
        pins.len(),
        if pins.len() == 1 {
            "finding"
        } else {
            "findings"
        },
    );
    for (rank, p) in pins.iter().enumerate() {
        let (title, description) = pin_copy(p);
        let severity = match p.severity {
            PinSeverity::Info => "Informational",
            PinSeverity::Yellow => "Yellow",
            PinSeverity::Red => "Red",
        };
        out.push_str(&format!(
            "<li class=\"pin pin-{sev}\"><button type=\"button\" data-start-ms=\"{start}\" \
             data-end-ms=\"{end}\"><span class=\"rank\">Rank #{rank}</span> \
             <strong class=\"pin-title\">{title}</strong> \
             <span class=\"pin-meta\">Severity {severity} · Duration {minutes} min</span> \
             <span class=\"pin-description\">{description}</span></button>\
             <details class=\"pin-details\"><summary>Technical details</summary>\
             <div>Pin type <code class=\"kind\">{kind}</code></div>\
             <div>Reason code <code class=\"reason\">{reason}</code></div>\
             {magnitude}</details></li>",
            rank = rank + 1,
            sev = name_of(&p.severity),
            start = p.start_ms,
            end = p.end_ms,
            kind = name_of(&p.kind),
            reason = escape(&p.reason_code),
            minutes = p.minutes,
            magnitude = p
                .magnitude
                .map_or(String::new(), |m| format!("<div>Ranking weight {m}</div>")),
        ));
    }
    out.push_str("</ol>");
    out
}

/// The server-rendered review page of one submission. The pin list is in the
/// markup; the page script (`/review/app.js`) adds the tracks and scrubber
/// from `/v1/review/submissions/{id}/view`.
pub fn review_page(
    bundle_id: &str,
    colour: &str,
    reasons: &[String],
    pins: &[AnomalyPin],
    note_max_chars: usize,
) -> String {
    let reason_codes = reasons
        .iter()
        .map(|r| format!("<code>{}</code>", escape(r)))
        .collect::<Vec<_>>()
        .join(" ");
    let triage_details = if reason_codes.is_empty() {
        String::new()
    } else {
        format!("<details><summary>Triage reason codes</summary><p>{reason_codes}</p></details>")
    };
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<title>Traction review: submission</title>\n\
<link rel=\"stylesheet\" href=\"/review/style.css\">\n</head>\n\
<body data-bundle=\"{id}\" data-note-max=\"{note_max_chars}\">\n\
<header><h1>Traction review</h1><a href=\"/review/\">All submissions</a></header>\n\
<main>\n\
<section aria-labelledby=\"pins-h\"><h2 id=\"pins-h\">Anomaly Pins</h2>\n\
<p>Triage <strong class=\"colour colour-{colour}\">{colour}</strong></p>\n\
{pins}\n{triage_details}\n<ul id=\"report-facts\"></ul>\n</section>\n\
<section aria-labelledby=\"tracks-h\"><h2 id=\"tracks-h\">Struggle Flamegraph</h2>\n\
<p id=\"status\">Loading the tracks.</p>\n\
<button id=\"previous-page\" type=\"button\" hidden>Previous timeline page</button>\n\
<button id=\"next-page\" type=\"button\" hidden>Next timeline page</button>\n\
<div id=\"strip\" aria-label=\"Session Audit Strip\"></div>\n\
<div id=\"tracks\" tabindex=\"0\" role=\"group\" \
aria-label=\"Tracks. Arrow keys move the cursor, Page Up and Page Down change pages, plus and minus zoom, Escape resets.\"></div>\n\
</section>\n\
<section aria-labelledby=\"frame-h\"><h2 id=\"frame-h\">Frame Scrubber</h2>\n\
<div id=\"scrubber\"></div>\n</section>\n\
<section aria-labelledby=\"verdict-h\"><h2 id=\"verdict-h\">Verdict</h2>\n\
<div id=\"verdict\"></div>\n</section>\n\
</main>\n<script src=\"/review/app.js\"></script>\n</body>\n</html>\n",
        id = escape(bundle_id),
        colour = escape(colour),
        pins = render_pins(pins),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use traction_core::{PinKind, PinSeverity};

    fn pin(kind: PinKind, severity: PinSeverity, magnitude: u64, start: u64) -> AnomalyPin {
        AnomalyPin {
            kind,
            start_ms: start,
            end_ms: start + 60_000,
            severity,
            reason_code: "zero_change_stretch".into(),
            minutes: 1,
            magnitude: Some(magnitude),
        }
    }

    #[test]
    fn pins_rank_red_before_yellow_then_by_weight() {
        let stored = serde_json::to_value(vec![
            pin(PinKind::ZeroChangeStretch, PinSeverity::Yellow, 90, 0),
            pin(PinKind::SyntheticHid, PinSeverity::Info, 999, 0),
            pin(PinKind::ChainFailure, PinSeverity::Red, 1, 5),
            pin(PinKind::ZeroChangeStretch, PinSeverity::Yellow, 30, 0),
        ])
        .unwrap();
        let ranked = ranked_pins(&stored);
        let order: Vec<_> = ranked.iter().map(|p| (p.severity, p.magnitude)).collect();
        assert_eq!(
            order,
            vec![
                (PinSeverity::Red, Some(1)),
                (PinSeverity::Yellow, Some(90)),
                (PinSeverity::Yellow, Some(30)),
                (PinSeverity::Info, Some(999)),
            ]
        );
        assert!(ranked_pins(&json!("garbage")).is_empty());
    }

    #[test]
    fn the_three_clocks_merge_under_the_sixty_second_cap() {
        assert_eq!(merge_under_cap(30, 20, 0), (30, 20, 0));
        // Human first, then Unverified Autonomous, then verified Agent.
        assert_eq!(merge_under_cap(40, 50, 30), (40, 0, 20));
        assert_eq!(merge_under_cap(10, 100, 20), (10, 30, 20));
        assert_eq!(merge_under_cap(90, 0, 0), (60, 0, 0));
        // Unverified is a subset of Agent Compute Time.
        assert_eq!(merge_under_cap(0, 10, 50), (0, 0, 10));
        for h in [0, 10, 59, 60, 200] {
            for a in [0, 15, 60, 300] {
                for u in [0, 20, 400] {
                    let (x, y, z) = merge_under_cap(h, a, u);
                    assert!(x + y + z <= 60 && x >= 0 && y >= 0 && z >= 0);
                }
            }
        }
    }

    fn timeline() -> Value {
        json!({
            "from_ms": 0, "to_ms": 120_000,
            "minutes": [
                {
                    "minute_start_ms": 0, "flags": ["offline_buffered"],
                    "work_buckets": [
                        {"device_id": "d", "human_active_sec": 30, "agent_compute_sec": 20,
                         "idle_autonomous_sec": 0, "commits_human": 1, "commits_agent": 0,
                         "injected_hid_detected": false, "telemetry_tier": "full",
                         "axis_friction": 400, "file_mutations": 3},
                        {"device_id": "e", "human_active_sec": 0, "agent_compute_sec": 10,
                         "idle_autonomous_sec": 10, "commits_human": 0, "commits_agent": 2,
                         "injected_hid_detected": true, "telemetry_tier": "reduced",
                         "axis_friction": 700, "file_mutations": null}
                    ],
                    "commits": [{"oid": "abc"}],
                    "timeline_marks": [
                        {"mutations_manual": 2, "mutations_harness": 1, "tool_failures": 4,
                         "turns_started": 1, "harnesses": ["claude_code"]},
                        {"mutations_manual": 0, "mutations_harness": 0, "tool_failures": 1,
                         "turns_started": 0, "harnesses": ["codex"]}
                    ],
                    "activity_rollups": [
                        {"device_id": "d", "window_start_ms": 0, "minutes_observed": 2,
                         "category_share_milli": {"ide": 800, "terminal": 200, "browser": 0,
                                                  "ai_desktop": 0, "other": 0},
                         "switch_rate_milli": 1000, "mean_cadence_entropy_milli": 900,
                         "injected_ratio_milli": 0, "telemetry_tier": "full"}
                    ]
                },
                {
                    "minute_start_ms": 60_000, "flags": [],
                    "work_buckets": [],
                    "commits": [], "timeline_marks": [],
                    "activity_rollups": [
                        {"device_id": "d", "window_start_ms": 0, "minutes_observed": 2,
                         "category_share_milli": {"ide": 800, "terminal": 200, "browser": 0,
                                                  "ai_desktop": 0, "other": 0},
                         "switch_rate_milli": 1000, "mean_cadence_entropy_milli": 900,
                         "injected_ratio_milli": 0, "telemetry_tier": "full"},
                        {"device_id": "d", "window_start_ms": 60_000, "minutes_observed": 1,
                         "category_share_milli": {"ide": 0, "terminal": 1000, "browser": 0,
                                                  "ai_desktop": 0, "other": 0},
                         "switch_rate_milli": 4000, "mean_cadence_entropy_milli": null,
                         "injected_ratio_milli": 500, "telemetry_tier": "idle_only"}
                    ]
                }
            ]
        })
    }

    #[test]
    fn series_rows_keep_signed_and_unsigned_figures_apart() {
        let series = build_series(&timeline());
        assert_eq!(series["unsigned_label"], "unsigned");
        let rows = series["minutes"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let m = &rows[0];
        assert_eq!(m["human_sec"], 30);
        // 30 s human leaves 30 s: 10 s unverified, then verified agent 20 s.
        assert_eq!(m["unverified_sec"], 10);
        assert_eq!(m["agent_sec"], 20);
        assert_eq!(m["agent_compute_sec"], 30);
        assert_eq!(m["file_mutations"], 3);
        assert_eq!(m["commits_human"], 1);
        assert_eq!(m["commits_agent"], 2);
        assert_eq!(m["github_commits"], 1);
        assert_eq!(m["friction"], 700);
        assert_eq!(m["injected_hid"], true);
        assert_eq!(m["flags"], json!(["offline_buffered"]));
        assert_eq!(m["unsigned"]["label"], "unsigned");
        assert_eq!(m["unsigned"]["tool_failures"], 5);
        assert_eq!(m["unsigned"]["mutations_manual"], 2);
        assert_eq!(m["unsigned"]["harnesses"], json!(["claude_code", "codex"]));
        // A minute with no bucket reads as no signed time, never as an error.
        let empty = &rows[1];
        assert_eq!(empty["human_sec"], 0);
        assert!(empty["file_mutations"].is_null());
        assert_eq!(empty["unsigned"]["tool_failures"], 0);
    }

    #[test]
    fn the_strip_weights_distinct_device_windows_once() {
        let strip = &build_series(&timeline())["strip"];
        // Two distinct windows (the first appears in both minutes): weights 2 and 1.
        assert_eq!(strip["minutes_observed"], 3);
        assert_eq!(strip["window_switch_rate_milli"], 2000); // (1000*2 + 4000*1) / 3
        assert_eq!(strip["category_share_milli"]["ide"], 533); // 1600 / 3
        assert_eq!(strip["category_share_milli"]["terminal"], 467); // 1400 / 3
        assert_eq!(strip["cadence_entropy_milli"], 900); // only one window has a value
        assert_eq!(strip["hid_injection_ratio_milli"], 167); // 500 / 3
        assert_eq!(strip["injected_hid_minutes"], 1);
        assert_eq!(strip["telemetry_tier"], "idle_only"); // weakest seen
    }

    #[test]
    fn an_empty_timeline_has_an_empty_strip() {
        let series = build_series(&json!({"minutes": []}));
        assert!(series["minutes"].as_array().unwrap().is_empty());
        assert!(series["strip"]["window_switch_rate_milli"].is_null());
        assert!(series["strip"]["telemetry_tier"].is_null());
    }

    #[test]
    fn the_first_paint_page_lists_the_top_pin_first_and_escapes_everything() {
        let pins = vec![
            pin(PinKind::ChainFailure, PinSeverity::Red, 1, 0),
            pin(PinKind::ZeroChangeStretch, PinSeverity::Yellow, 90, 60_000),
        ];
        let html = review_page("b\"<x>", "red", &["anchor_missing".into()], &pins, 2000);
        let first = html.find("pin-red").expect("red pin");
        let second = html.find("pin-yellow").expect("yellow pin");
        assert!(first < second);
        assert!(html.contains("data-start-ms=\"0\""));
        assert!(html.contains("data-end-ms=\"60000\""));
        assert!(html.contains("chain_failure"));
        assert!(html.contains("data-bundle=\"b&quot;&lt;x&gt;\""));
        assert!(!html.contains("<x>"));
        assert!(html.contains("tabindex=\"0\""));
        // The note cap the form enforces is the server's, not a constant.
        assert!(html.contains("data-note-max=\"2000\""));
        assert!(review_page("b", "green", &[], &[], 10).contains("data-note-max=\"10\""));
        assert!(!review_page("b", "green", &[], &[], 2000).contains("pin-list"));
        assert!(
            review_page("b", "green", &[], &[], 2000)
                .contains("0 findings. Traction found nothing to flag.")
        );
    }

    #[test]
    fn unknown_engine_reason_is_readable_and_the_exact_code_is_escaped() {
        let mut p = pin(PinKind::EngineReason, PinSeverity::Info, 0, 0);
        p.reason_code = "future_<review>&check".into();
        let html = render_pins(std::slice::from_ref(&p));
        let (visible, details) = html.split_once("<details ").unwrap();
        assert!(visible.contains("Finding needs a closer look"));
        assert!(visible.contains("A review check flagged this submission."));
        assert!(visible.contains("Severity Informational · Duration 1 min"));
        assert!(!visible.contains("future_"));
        assert!(!html.contains(&p.reason_code));
        assert!(details.contains("<code class=\"reason\">future_&lt;review&gt;&amp;check</code>"));

        p.reason_code = reasons::OFFLINE_BUFFERED.into();
        let html = render_pins(&[p]);
        assert!(html.contains("Activity synced later"));
        assert!(html.contains("Manual work and local AI can legitimately happen offline."));
    }
}
