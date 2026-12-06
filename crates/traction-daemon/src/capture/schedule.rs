//! The scheduled-capture clock (spec S2, choice E). Pure: the caller passes
//! the time, the nonce that may seed the schedule now, and a source of CSPRNG
//! bytes, so every rule is testable without waiting.
//!
//! - With a usable Capture Nonce the slots are
//!   `traction_core::next_slot` from `t₀` = the first 120 000 ms boundary
//!   strictly after the daemon received it, recorded with its `nonce_id`.
//! - Before the first nonce (or once the last is older than
//!   `CAPTURE_NONCE_MAX_AGE`) the slots are local jitter: the same reduction
//!   over CSPRNG bytes, `t₀` = the first boundary after the schedule starts,
//!   `nonce_id: null`.
//! - A new nonce takes effect at its own `t₀`; the old schedule stops there.
//! - Every slot [`Schedule::poll`] hands out is spent: a skipped slot
//!   (inactive, denylisted, duplicate, failed child) still advances it.

use traction_core::{
    CAPTURE_NONCE_LEN, first_slot_after, jitter_interval_ms, schedule_interval_ms,
};

use super::nonce::StoredNonce;
use super::{SCHEDULE_BASE_MS, SCHEDULE_JITTER_MS};

/// One due scheduled slot `tₖ`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub t_ms: u64,
    /// The nonce the slot belongs to; `None` for local jitter.
    pub nonce_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    Local,
    Nonce {
        id: String,
        key: [u8; CAPTURE_NONCE_LEN],
    },
    /// Test only: a fixed interval, no alignment, no nonce.
    Fixed(u64),
}

impl Source {
    fn id(&self) -> Option<&str> {
        match self {
            Source::Nonce { id, .. } => Some(id),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
struct Track {
    source: Source,
    /// The next slot not yet handed out.
    next: u64,
}

impl Track {
    fn start(usable: Option<&StoredNonce>, now: u64) -> Self {
        match usable.and_then(|s| s.nonce.key().ok().map(|key| (s, key))) {
            Some((stored, key)) => Self {
                source: Source::Nonce {
                    id: stored.nonce.id.clone(),
                    key,
                },
                next: first_slot_after(stored.received_at_ms),
            },
            None => Self {
                source: Source::Local,
                next: first_slot_after(now),
            },
        }
    }

    /// The slot after `t`.
    fn advance(&self, t: u64, rand: &mut impl FnMut() -> [u8; 32]) -> u64 {
        match &self.source {
            Source::Nonce { key, .. } => t.saturating_add(schedule_interval_ms(key, t)),
            Source::Local => t.saturating_add(jitter_interval_ms(&rand())),
            Source::Fixed(interval) => t.saturating_add(*interval),
        }
    }
}

/// The schedule state.
#[derive(Debug, Clone, Default)]
pub struct Schedule {
    cur: Option<Track>,
    /// A newer nonce waiting for its own `t₀`.
    pending: Option<Track>,
    fixed: Option<u64>,
}

/// A slot older than this when polled was missed (a sleep, a stalled
/// machine) and is not captured late.
const STALE_MS: u64 = SCHEDULE_BASE_MS + SCHEDULE_JITTER_MS;

impl Schedule {
    pub fn new() -> Self {
        Self::default()
    }

    /// Test only: a fixed interval from the first poll, ignoring nonces.
    pub fn fixed(interval_ms: u64) -> Self {
        Self {
            fixed: Some(interval_ms.max(1)),
            ..Self::default()
        }
    }

    /// The next slot not yet spent, if a schedule is running.
    pub fn next_due(&self) -> Option<u64> {
        self.cur.as_ref().map(|t| t.next)
    }

    /// Forgets the schedule (Visual Proof Mode turned off): the next poll
    /// starts a new one.
    pub fn reset(&mut self) {
        self.cur = None;
        self.pending = None;
    }

    /// The newest slot due at `now_ms`, spending it and every earlier one.
    /// `usable` is the stored nonce if it may seed a schedule now.
    pub fn poll(
        &mut self,
        now_ms: u64,
        usable: Option<&StoredNonce>,
        rand: &mut impl FnMut() -> [u8; 32],
    ) -> Option<Slot> {
        if let Some(interval) = self.fixed {
            let cur = self.cur.get_or_insert(Track {
                source: Source::Fixed(interval),
                next: now_ms,
            });
            return Self::drain(cur, now_ms, rand);
        }
        let desired = usable.map(|s| s.nonce.id.as_str());
        let cur = self.cur.get_or_insert_with(|| Track::start(usable, now_ms));
        if cur.source.id() == desired {
            self.pending = None;
        } else if self.pending.as_ref().map(|p| p.source.id()) != Some(desired) {
            self.pending = Some(Track::start(usable, now_ms));
        }
        if let Some(pending) = &self.pending
            && (cur.next >= pending.next
                || now_ms >= pending.next
                // The old schedule is long dead (an expired nonce after a
                // sleep): never walk it just to hand out a stale slot.
                || now_ms.saturating_sub(cur.next) > STALE_MS)
        {
            self.cur = self.pending.take();
        }
        let cur = self.cur.as_mut().expect("set above");
        if cur.source == Source::Local && now_ms.saturating_sub(cur.next) > STALE_MS {
            // Missed by more than the longest interval: restart rather than
            // draw a random interval for every missed slot.
            cur.next = first_slot_after(now_ms);
        }
        Self::drain(cur, now_ms, rand)
    }

    fn drain(cur: &mut Track, now_ms: u64, rand: &mut impl FnMut() -> [u8; 32]) -> Option<Slot> {
        let mut due = None;
        while cur.next <= now_ms {
            let t = cur.next;
            cur.next = cur.advance(t, rand);
            if now_ms - t <= STALE_MS || matches!(cur.source, Source::Fixed(_)) {
                due = Some(Slot {
                    t_ms: t,
                    nonce_id: cur.source.id().map(str::to_owned),
                });
            }
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use traction_core::{CaptureNonce, next_slot, slots_between};

    use super::*;

    const KEY: [u8; 32] = [7; 32];

    fn stored(id: &str, key: [u8; 32], issued: u64, received: u64) -> StoredNonce {
        StoredNonce {
            nonce: CaptureNonce {
                id: id.into(),
                nonce: CaptureNonce::hex(&key),
                issued_at_ms: issued,
            },
            received_at_ms: received,
        }
    }

    fn zeros() -> impl FnMut() -> [u8; 32] {
        || [0u8; 32]
    }

    /// Polls every second from `from` to `to`, returning each slot as it
    /// falls due.
    fn run(s: &mut Schedule, nonce: Option<&StoredNonce>, from: u64, to: u64) -> Vec<Slot> {
        (from..=to)
            .step_by(1_000)
            .filter_map(|now| s.poll(now, nonce, &mut zeros()))
            .collect()
    }

    #[test]
    fn a_nonce_schedule_follows_the_core_vectors_from_the_boundary_after_receipt() {
        let n = stored("cn-1", KEY, 1_000, 1_800_000_050_000);
        let mut s = Schedule::new();
        let slots = run(&mut s, Some(&n), 1_800_000_050_000, 1_800_000_900_000);
        let t0 = first_slot_after(1_800_000_050_000);
        assert_eq!(t0, 1_800_000_120_000);
        let want = slots_between(&KEY, t0, t0, 1_800_000_900_000);
        assert_eq!(slots.iter().map(|s| s.t_ms).collect::<Vec<_>>(), want);
        assert!(slots.iter().all(|s| s.nonce_id.as_deref() == Some("cn-1")));
    }

    #[test]
    fn slots_nobody_captured_still_advance_the_schedule() {
        // The caller drops every slot (inactive, denylisted, ...): the next
        // poll still hands out the following slot, never the same one.
        let n = stored("cn-1", KEY, 1_000, 10_000);
        let mut s = Schedule::new();
        let first = s.poll(120_000, Some(&n), &mut zeros()).unwrap();
        assert_eq!(first.t_ms, 120_000);
        assert!(s.poll(120_001, Some(&n), &mut zeros()).is_none());
        let second_t = next_slot(&KEY, 120_000);
        let second = s.poll(second_t, Some(&n), &mut zeros()).unwrap();
        assert_eq!(second.t_ms, second_t);
    }

    #[test]
    fn before_the_first_nonce_it_is_local_jitter_with_no_nonce_id() {
        let mut s = Schedule::new();
        let mut r = || {
            let mut b = [0u8; 32];
            b[..8].copy_from_slice(&10_000u64.to_be_bytes());
            b
        };
        // Started at 130 000 ms: t0 is the next boundary, 240 000.
        assert!(s.poll(130_000, None, &mut r).is_none());
        let slot = s.poll(240_000, None, &mut r).unwrap();
        assert_eq!(slot.t_ms, 240_000);
        assert_eq!(slot.nonce_id, None);
        // The next slot is 70 000 ms later (60 000 + 10 000 % 30 000).
        assert!(s.poll(309_999, None, &mut r).is_none());
        assert_eq!(s.poll(310_000, None, &mut r).unwrap().t_ms, 310_000);
    }

    #[test]
    fn an_expired_nonce_falls_back_to_local_jitter_until_a_fresh_one_arrives() {
        let old = stored("cn-1", KEY, 0, 0);
        let mut s = Schedule::new();
        assert_eq!(
            s.poll(120_000, Some(&old), &mut zeros()).unwrap().nonce_id,
            Some("cn-1".to_owned())
        );
        // The caller's age check now reports no usable nonce.
        let later = 8 * 86_400_000;
        let local = run(&mut s, None, later, later + 400_000);
        assert!(!local.is_empty());
        assert!(local.iter().all(|slot| slot.nonce_id.is_none()));
        // A fresh nonce, received at `later + 500_000`, takes over.
        let fresh = stored("cn-2", [9; 32], later + 400_000, later + 500_000);
        let slots = run(&mut s, Some(&fresh), later + 500_000, later + 1_200_000);
        let t0 = first_slot_after(later + 500_000);
        let (before, after): (Vec<_>, Vec<_>) = slots.iter().partition(|s| s.t_ms < t0);
        assert!(
            before.iter().all(|s| s.nonce_id.is_none()),
            "local until t0"
        );
        assert!(after.iter().all(|s| s.nonce_id.as_deref() == Some("cn-2")));
        assert_eq!(after[0].t_ms, t0);
    }

    #[test]
    fn a_new_nonce_starts_at_its_own_t0_and_the_old_schedule_stops_there() {
        let old = stored("cn-1", KEY, 0, 10_000);
        let mut s = Schedule::new();
        let _ = run(&mut s, Some(&old), 10_000, 400_000);
        // cn-2 arrives at 500_000: t0 = 600_000.
        let new = stored("cn-2", [9; 32], 450_000, 500_000);
        let slots = run(&mut s, Some(&new), 400_001, 1_000_000);
        let t0 = 600_000;
        let (before, after): (Vec<_>, Vec<_>) = slots.iter().partition(|s| s.t_ms < t0);
        assert!(
            before.iter().all(|s| s.nonce_id.as_deref() == Some("cn-1")),
            "the old schedule runs until the new t0"
        );
        assert!(after.iter().all(|s| s.nonce_id.as_deref() == Some("cn-2")));
        assert_eq!(after[0].t_ms, t0, "the new schedule starts exactly at t0");
        let want = slots_between(&[9; 32], t0, t0, 1_000_000);
        assert_eq!(after.iter().map(|s| s.t_ms).collect::<Vec<_>>(), want);
        let old_want = slots_between(&KEY, 120_000, 400_001, t0 - 1);
        assert_eq!(
            before.iter().map(|s| s.t_ms).collect::<Vec<_>>(),
            old_want,
            "no old slot at or after t0"
        );
    }

    #[test]
    fn a_nonce_received_long_ago_resumes_on_its_original_schedule() {
        // A restart: t0 was days ago, but the slots are the same ones the
        // server will recompute.
        let n = stored("cn-1", KEY, 0, 1_000);
        let now = 3 * 86_400_000;
        let mut s = Schedule::new();
        let slots = run(&mut s, Some(&n), now, now + 600_000);
        let first = slots[0].t_ms;
        assert!(first <= now && now - first <= STALE_MS, "the slot just due");
        let want = slots_between(&KEY, 120_000, first, now + 600_000);
        assert_eq!(slots.iter().map(|x| x.t_ms).collect::<Vec<_>>(), want);
    }

    #[test]
    fn a_missed_local_slot_restarts_instead_of_firing_a_burst() {
        let mut s = Schedule::new();
        assert!(s.poll(1_000, None, &mut zeros()).is_none());
        // Ten minutes asleep: nothing stale is handed out, and the schedule
        // restarts at the first boundary after the wake-up.
        assert!(s.poll(700_000, None, &mut zeros()).is_none());
        assert!(s.poll(719_999, None, &mut zeros()).is_none());
        let slot = s.poll(720_000, None, &mut zeros()).unwrap();
        assert_eq!(slot.t_ms, 720_000);
    }

    #[test]
    fn a_reset_forgets_the_schedule() {
        let mut s = Schedule::new();
        let _ = s.poll(1_000, None, &mut zeros());
        s.reset();
        assert!(s.poll(500_000, None, &mut zeros()).is_none());
        assert_eq!(s.poll(600_000, None, &mut zeros()).unwrap().t_ms, 600_000);
    }
}
