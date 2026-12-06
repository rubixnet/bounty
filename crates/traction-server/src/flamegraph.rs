//! The Struggle Flamegraph's data and first-paint markup (spec 5b-2), as pure
//! functions so they run on all 3 OSes without a database.
//!
//! - [`build_series`] turns a submission's timeline (the existing per-minute
//!   shape of `views::timeline_json`) into one row per minute for the four
//!   synchronized tracks, the Session Audit Strip rollups and the nearest
//!   Frame of each minute. Signed figures and `unsigned` Timeline Mark
//!   figures are kept in separate fields so the page can label them.
//! - [`ranked_pins`] orders stored Anomaly Pins with the shared ranking.
//! - [`render_pins`] and [`review_page`] render the first-paint markup, so the
//!   top Anomaly Pin is on screen with no script and no interaction.
//!
//! Nothing here sees a path, title, prompt or file name: it reads only signed
//! bucket fields, value-free pin fields and `unsigned` mark counts.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use traction_core::{AnomalyPin, rank_pins};

/// A Frame index entry reduced to what nearest-Frame selection needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameStamp {
    pub frame_id: String,
    pub captured_at_ms: u64,
}

/// The index of the Frame closest in time to `at_ms`; the earlier one wins a
/// tie, and the first index wins identical times (the index is ordered by
/// `captured_at_ms, frame_id`).
pub fn nearest_frame(frames: &[FrameStamp], at_ms: u64) -> Option<usize> {
    frames
        .iter()
        .enumerate()
        .min_by_key(|(_, f)| (f.captured_at_ms.abs_diff(at_ms), f.captured_at_ms))
        .map(|(i, _)| i)
}

/// Stored pins in the shared ranking order (severity, magnitude, start).
/// A stored list that no longer parses yields no pins rather than an error.
pub fn ranked_pins(stored: &Value) -> Vec<AnomalyPin> {
    let mut pins: Vec<AnomalyPin> = serde_json::from_value(stored.clone()).unwrap_or_default();
    rank_pins(&mut pins);
    pins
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

/// The series for the four tracks, the strip and the scrubber, from a
/// timeline response and the submission's Frame index.
pub fn build_series(timeline: &Value, frames: &[FrameStamp]) -> Value {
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
        let middle = u64::try_from(start).unwrap_or(0) + 30_000;
        let (frame_id, frame_distance_ms) =
            nearest_frame(frames, middle).map_or((None, None), |i| {
                (
                    Some(frames[i].frame_id.clone()),
                    Some(frames[i].captured_at_ms.abs_diff(middle)),
                )
            });
        minutes.push(json!({
            "minute_start_ms": start,
            "human_sec": human,
            "agent_sec": agent,
            "unverified_sec": unverified,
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
            "frame_id": frame_id,
            "frame_distance_ms": frame_distance_ms,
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

/// The ranked pin list as markup: expanded, one button per pin carrying its
/// stretch in `data-start-ms` / `data-end-ms` for the page script.
pub fn render_pins(pins: &[AnomalyPin]) -> String {
    if pins.is_empty() {
        return "<p id=\"no-pins\">No Anomaly Pins: nothing anomalous was found.</p>".into();
    }
    let mut out = String::from("<ol id=\"pin-list\">");
    for (rank, p) in pins.iter().enumerate() {
        out.push_str(&format!(
            "<li class=\"pin pin-{sev}\"><button type=\"button\" data-start-ms=\"{start}\" \
             data-end-ms=\"{end}\"><span class=\"rank\">#{rank}</span> \
             <strong class=\"sev\">{sev}</strong> \
             <span class=\"kind\">{kind}</span> \
             <code class=\"reason\">{reason}</code> \
             <span class=\"mins\">{minutes} min</span>{magnitude}</button></li>",
            rank = rank + 1,
            sev = escape(&name_of(&p.severity)),
            start = p.start_ms,
            end = p.end_ms,
            kind = escape(&name_of(&p.kind)),
            reason = escape(&p.reason_code),
            minutes = p.minutes,
            magnitude = p.magnitude.map_or(String::new(), |m| format!(
                " <span class=\"mag\">weight {m}</span>"
            )),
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
    let reasons = reasons
        .iter()
        .map(|r| format!("<code>{}</code>", escape(r)))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<title>Traction review: submission</title>\n\
<link rel=\"stylesheet\" href=\"/review/style.css\">\n</head>\n\
<body data-bundle=\"{id}\" data-note-max=\"{note_max_chars}\">\n\
<header><h1>Traction review</h1><a href=\"/review/\">All submissions</a></header>\n\
<main>\n\
<section aria-labelledby=\"pins-h\"><h2 id=\"pins-h\">Anomaly Pins</h2>\n\
<p>Triage <strong class=\"colour colour-{colour}\">{colour}</strong> {reasons}</p>\n\
{pins}\n</section>\n\
<section aria-labelledby=\"tracks-h\"><h2 id=\"tracks-h\">Struggle Flamegraph</h2>\n\
<p id=\"status\">Loading the tracks.</p>\n\
<div id=\"strip\" aria-label=\"Session Audit Strip\"></div>\n\
<div id=\"tracks\" tabindex=\"0\" role=\"group\" \
aria-label=\"Tracks. Left and right arrows move the cursor, plus and minus zoom, Escape resets.\"></div>\n\
</section>\n\
<section aria-labelledby=\"frame-h\"><h2 id=\"frame-h\">Frame Scrubber</h2>\n\
<div id=\"scrubber\"></div>\n</section>\n\
<section aria-labelledby=\"verdict-h\"><h2 id=\"verdict-h\">Verdict</h2>\n\
<div id=\"verdict\"></div>\n</section>\n\
</main>\n<script src=\"/review/app.js\"></script>\n</body>\n</html>\n",
        id = escape(bundle_id),
        colour = escape(colour),
        reasons = reasons,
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

    fn frame(id: &str, at: u64) -> FrameStamp {
        FrameStamp {
            frame_id: id.into(),
            captured_at_ms: at,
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

    #[test]
    fn the_nearest_frame_is_by_time_and_ties_go_to_the_earlier() {
        assert_eq!(nearest_frame(&[], 5), None);
        let frames = [frame("a", 1_000), frame("b", 5_000), frame("c", 9_000)];
        assert_eq!(nearest_frame(&frames, 0), Some(0));
        assert_eq!(nearest_frame(&frames, 4_000), Some(1));
        assert_eq!(nearest_frame(&frames, 3_000), Some(0)); // tie 2000/2000
        assert_eq!(nearest_frame(&frames, 100_000), Some(2));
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
        let frames = [frame("f1", 20_000), frame("f2", 100_000)];
        let series = build_series(&timeline(), &frames);
        assert_eq!(series["unsigned_label"], "unsigned");
        let rows = series["minutes"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let m = &rows[0];
        assert_eq!(m["human_sec"], 30);
        // 30 s human leaves 30 s: 10 s unverified, then verified agent 20 s.
        assert_eq!(m["unverified_sec"], 10);
        assert_eq!(m["agent_sec"], 20);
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
        assert_eq!(m["frame_id"], "f1");
        // A minute with no bucket reads as no signed time, never as an error.
        let empty = &rows[1];
        assert_eq!(empty["human_sec"], 0);
        assert!(empty["file_mutations"].is_null());
        assert_eq!(empty["frame_id"], "f2");
        assert_eq!(empty["unsigned"]["tool_failures"], 0);
    }

    #[test]
    fn no_frames_means_no_frame_ids() {
        let series = build_series(&timeline(), &[]);
        assert!(series["minutes"][0]["frame_id"].is_null());
        assert!(series["minutes"][0]["frame_distance_ms"].is_null());
    }

    #[test]
    fn the_strip_weights_distinct_device_windows_once() {
        let strip = &build_series(&timeline(), &[])["strip"];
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
        let series = build_series(&json!({"minutes": []}), &[]);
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
        assert!(review_page("b", "green", &[], &[], 2000).contains("No Anomaly Pins"));
    }
}
