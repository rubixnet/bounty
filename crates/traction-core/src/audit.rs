//! Anomaly Pins: the value-free, typed markers of an audit report (Step 5a).
//! A pin names a kind from a closed enum, a time range, a severity, a stable
//! reason code and counts. It has no free text, so it can never carry a
//! prompt, path, window title or commit message. Ranking is a pure function
//! shared by the server and anything that reads a stored report.

use serde::{Deserialize, Serialize};

/// What a pin is about. Closed: a new check adds a variant, not a string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinKind {
    /// A deterministic chain, manifest or Anchor failure (Red).
    ChainFailure,
    /// User-redacted Frames over the configured share.
    RedactedShare,
    /// A run of `offline_buffered` minutes holding cloud Agent Compute Time.
    ImpossibleOfflineCloudSession,
    /// A run of minutes flagged `injected_hid_detected`.
    SyntheticHid,
    /// A Zero-Change Stretch.
    ZeroChangeStretch,
    /// Near-uniform or duplicate Frames over the configured share (Yellow).
    StaticFrames,
    /// The static Frame check failed or met an undecodable Frame (Yellow).
    FrameCheckFailed,
    /// A colour-changing reason code of the engine with no stretch of its own
    /// (`clock_skew`, `key_discontinuity`, `late_anchor`, ...).
    EngineReason,
}

/// Pin severity, ordered `Info < Yellow < Red`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinSeverity {
    Info,
    Yellow,
    Red,
}

/// One Anomaly Pin. `end_ms` is exclusive. A pin with no time range of its
/// own spans the submission (`0..0` when the bundle had no minutes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnomalyPin {
    pub kind: PinKind,
    pub start_ms: u64,
    pub end_ms: u64,
    pub severity: PinSeverity,
    pub reason_code: String,
    pub minutes: u32,
    /// Ranking weight (seconds, minutes or percent, by kind); integer only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnitude: Option<u64>,
}

/// Ranks pins in place: severity (highest first), then magnitude (largest
/// first, absent counts as zero), then earliest start; kind and reason code
/// break the last ties so the order is total and stable.
pub fn rank_pins(pins: &mut [AnomalyPin]) {
    pins.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then(b.magnitude.unwrap_or(0).cmp(&a.magnitude.unwrap_or(0)))
            .then(a.start_ms.cmp(&b.start_ms))
            .then(a.kind.cmp(&b.kind))
            .then_with(|| a.reason_code.cmp(&b.reason_code))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(severity: PinSeverity, magnitude: Option<u64>, start_ms: u64) -> AnomalyPin {
        AnomalyPin {
            kind: PinKind::ZeroChangeStretch,
            start_ms,
            end_ms: start_ms + 60_000,
            severity,
            reason_code: "zero_change_stretch".into(),
            minutes: 1,
            magnitude,
        }
    }

    #[test]
    fn ranking_is_severity_then_magnitude_then_earliest_start() {
        let mut pins = vec![
            pin(PinSeverity::Yellow, Some(90), 5),
            pin(PinSeverity::Info, Some(999), 0),
            pin(PinSeverity::Yellow, Some(90), 1),
            pin(PinSeverity::Red, None, 50),
            pin(PinSeverity::Yellow, Some(200), 9),
            pin(PinSeverity::Yellow, None, 0),
        ];
        rank_pins(&mut pins);
        let order: Vec<(PinSeverity, Option<u64>, u64)> = pins
            .iter()
            .map(|p| (p.severity, p.magnitude, p.start_ms))
            .collect();
        assert_eq!(
            order,
            [
                (PinSeverity::Red, None, 50),
                (PinSeverity::Yellow, Some(200), 9),
                (PinSeverity::Yellow, Some(90), 1),
                (PinSeverity::Yellow, Some(90), 5),
                (PinSeverity::Yellow, None, 0),
                (PinSeverity::Info, Some(999), 0),
            ]
        );
    }

    #[test]
    fn ranking_an_empty_list_is_empty_and_ties_are_total() {
        let mut none: Vec<AnomalyPin> = vec![];
        rank_pins(&mut none);
        assert!(none.is_empty());
        let a = pin(PinSeverity::Yellow, Some(1), 0);
        let mut b = a.clone();
        b.kind = PinKind::ChainFailure;
        let mut x = vec![a.clone(), b.clone()];
        let mut y = vec![b, a];
        rank_pins(&mut x);
        rank_pins(&mut y);
        assert_eq!(x, y);
    }

    #[test]
    fn a_pin_serializes_with_snake_case_enums_and_no_absent_magnitude() {
        let json = serde_json::to_string(&pin(PinSeverity::Red, None, 0)).unwrap();
        assert!(json.contains("\"kind\":\"zero_change_stretch\""));
        assert!(json.contains("\"severity\":\"red\""));
        assert!(!json.contains("magnitude"));
    }
}
