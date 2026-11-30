//! The Capture Nonce schedule check at submission (Step 3c S3, spec Q9a,
//! ADR 0007). For each verified Frame Record with `trigger: scheduled`:
//!
//! - `nonce_id: null` is **local jitter**: counted and shown, never flagged;
//! - otherwise the server looks up the nonce it issued to this device under
//!   that id and recomputes the schedule with the shared
//!   `traction_core::slots_between`. The Frame is a `frame_timing_mismatch`
//!   when the id was never issued to the device, when `scheduled_at_ms` is
//!   missing or not a slot of that schedule, or when `captured_at_ms` is
//!   more than `capture_timing_tolerance_ms` after the slot (or before it).
//!
//! The schedule starts at `t₀`, the first 120 s boundary after the daemon
//! *received* the nonce, which the server does not observe: it accepts any
//! `t₀` from the boundary after `issued_at_ms - max_clock_skew_ms` to the one
//! after `issued_at_ms + max_clock_skew_ms` (the heartbeat reply carries the
//! nonce, so receipt is issuance plus latency and the daemon's clock skew; a
//! larger skew is already `clock_skew`). A slot later than the daemon's
//! `CAPTURE_NONCE_MAX_AGE` (7 days after issuance) plus that skew is off the
//! schedule.
//!
//! The result is a share; `HeuristicEngine` makes it Yellow at or above
//! `[heuristic] frame_timing_mismatch_share` and never Red on its own.

use std::collections::{BTreeMap, HashMap, HashSet};

use sqlx::PgPool;
use traction_core::{
    CAPTURE_NONCE_LEN, FrameRecord, FrameTrigger, first_slot_after, slots_between,
};

use crate::decision::FrameTiming;

use traction_core::CAPTURE_NONCE_MAX_AGE_MS;

/// A nonce the server issued: its key and when.
#[derive(Clone)]
pub struct IssuedNonce {
    pub key: [u8; CAPTURE_NONCE_LEN],
    pub issued_at_ms: u64,
}

/// The pure check over `records` against the nonces issued to the device
/// (keyed by id).
pub fn check(
    records: &[&FrameRecord],
    issued: &HashMap<String, IssuedNonce>,
    tolerance_ms: u64,
    skew_ms: u64,
) -> FrameTiming {
    let mut timing = FrameTiming::default();
    // nonce id -> the scheduled Frames claiming it.
    let mut by_nonce: BTreeMap<&str, Vec<&FrameRecord>> = BTreeMap::new();
    for record in records
        .iter()
        .copied()
        .filter(|r| r.trigger == FrameTrigger::Scheduled)
    {
        match &record.nonce_id {
            None => timing.local_jitter_frames += 1,
            Some(id) => {
                timing.scheduled_frames += 1;
                by_nonce.entry(id).or_default().push(record);
            }
        }
    }
    for (id, frames) in by_nonce {
        let Some(nonce) = issued.get(id) else {
            timing.timing_mismatches += frames.len() as u32;
            continue;
        };
        let last_slot = nonce
            .issued_at_ms
            .saturating_add(CAPTURE_NONCE_MAX_AGE_MS)
            .saturating_add(skew_ms);
        let wanted_to = frames
            .iter()
            .filter_map(|f| f.scheduled_at_ms)
            .max()
            .unwrap_or(0)
            .min(last_slot);
        let mut slots: HashSet<u64> = HashSet::new();
        let mut t0 = first_slot_after(nonce.issued_at_ms.saturating_sub(skew_ms));
        let t0_max = first_slot_after(nonce.issued_at_ms.saturating_add(skew_ms));
        while t0 <= t0_max {
            slots.extend(slots_between(&nonce.key, t0, t0, wanted_to));
            t0 += traction_core::SCHEDULE_WINDOW_MS;
        }
        for frame in frames {
            let on_time = frame.scheduled_at_ms.is_some_and(|slot| {
                slots.contains(&slot)
                    && frame.captured_at_ms >= slot
                    && frame.captured_at_ms - slot <= tolerance_ms
            });
            if !on_time {
                timing.timing_mismatches += 1;
            }
        }
    }
    timing
}

/// Loads the nonces `records` name that were issued to `device_id`, then
/// runs [`check`].
pub async fn check_device(
    pool: &PgPool,
    device_id: &str,
    records: &[&FrameRecord],
    tolerance_ms: u64,
    skew_ms: u64,
) -> Result<FrameTiming, sqlx::Error> {
    let ids: Vec<String> = records
        .iter()
        .filter_map(|r| r.nonce_id.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut issued = HashMap::new();
    if !ids.is_empty() {
        let rows: Vec<(String, Vec<u8>, i64)> = sqlx::query_as(
            "SELECT id, nonce, issued_at_ms FROM capture_nonces
             WHERE device_id = $1 AND id = ANY($2)",
        )
        .bind(device_id)
        .bind(&ids)
        .fetch_all(pool)
        .await?;
        for (id, nonce, issued_at_ms) in rows {
            if let Ok(key) = <[u8; CAPTURE_NONCE_LEN]>::try_from(nonce.as_slice()) {
                issued.insert(
                    id,
                    IssuedNonce {
                        key,
                        issued_at_ms: u64::try_from(issued_at_ms).unwrap_or(0),
                    },
                );
            }
        }
    }
    Ok(check(records, &issued, tolerance_ms, skew_ms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use traction_core::next_slot;

    const KEY: [u8; 32] = [7; 32];
    const ISSUED: u64 = 1_800_000_050_000;
    const SKEW: u64 = 120_000;
    const TOLERANCE: u64 = 100_000;

    fn issued() -> HashMap<String, IssuedNonce> {
        HashMap::from([(
            "cn-1".to_owned(),
            IssuedNonce {
                key: KEY,
                issued_at_ms: ISSUED,
            },
        )])
    }

    fn frame(slot: Option<u64>, captured: u64, nonce: Option<&str>) -> FrameRecord {
        FrameRecord {
            frame_id: format!("{captured}-00"),
            frame_hash: "ab".repeat(32),
            captured_at_ms: captured,
            trigger: FrameTrigger::Scheduled,
            scheduled_at_ms: slot,
            nonce_id: nonce.map(str::to_owned),
        }
    }

    /// The slots an honest daemon that received the nonce `received` ms
    /// after issuance walks.
    fn honest_slots(received: u64, count: usize) -> Vec<u64> {
        let mut t = first_slot_after(ISSUED + received);
        let mut out = vec![t];
        for _ in 1..count {
            t = next_slot(&KEY, t);
            out.push(t);
        }
        out
    }

    fn run(frames: &[FrameRecord]) -> FrameTiming {
        let refs: Vec<&FrameRecord> = frames.iter().collect();
        check(&refs, &issued(), TOLERANCE, SKEW)
    }

    #[test]
    fn an_honest_schedule_passes_and_local_jitter_is_only_counted() {
        for received in [0, 900, 100_000] {
            let frames: Vec<FrameRecord> = honest_slots(received, 40)
                .into_iter()
                .map(|s| frame(Some(s), s + 2_500, Some("cn-1")))
                .chain([frame(Some(5), 9, None)])
                .collect();
            let timing = run(&frames);
            assert_eq!(timing.scheduled_frames, 40);
            assert_eq!(timing.local_jitter_frames, 1);
            assert_eq!(timing.timing_mismatches, 0, "received +{received}");
        }
        // Event triggers are not on any schedule.
        let mut tool = frame(None, 77, Some("cn-9"));
        tool.trigger = FrameTrigger::ToolFail;
        assert_eq!(run(&[tool]), FrameTiming::default());
    }

    #[test]
    fn shifted_late_early_and_unknown_frames_are_mismatches() {
        let slots = honest_slots(0, 10);
        let frames = vec![
            frame(Some(slots[3] + 1_000), slots[3] + 2_000, Some("cn-1")),
            frame(Some(slots[4]), slots[4] + TOLERANCE + 1, Some("cn-1")),
            frame(Some(slots[5]), slots[5] - 1, Some("cn-1")),
            frame(Some(slots[6]), slots[6] + 10, Some("cn-unknown")),
            frame(None, slots[7], Some("cn-1")),
            frame(Some(slots[8]), slots[8] + TOLERANCE, Some("cn-1")),
        ];
        let timing = run(&frames);
        assert_eq!(timing.scheduled_frames, 6);
        assert_eq!(timing.timing_mismatches, 5);
    }

    #[test]
    fn a_slot_past_the_nonce_lifetime_is_off_schedule() {
        let mut t = first_slot_after(ISSUED);
        while t <= ISSUED + CAPTURE_NONCE_MAX_AGE_MS + SKEW {
            t = next_slot(&KEY, t);
        }
        assert_eq!(run(&[frame(Some(t), t, Some("cn-1"))]).timing_mismatches, 1);
    }
}
