//! One scheduler tick as a pure step: which capture attempt, if any, the
//! policy allows right now. The capture thread feeds it real readings (the
//! clock, the stored nonce, the event table, the focused window); tests feed
//! it recorded ones, so every rule is checked on every OS.
//!
//! Order within a step:
//! 1. The schedule is polled first and always: a due slot is spent whether
//!    or not anything is captured for it (inactive, denylisted, under the
//!    rate floor, duplicate, failed child).
//! 2. The trigger is chosen: a scheduled slot, else `TURN_START` /
//!    `TOOL_FAIL`, else a focus shift that changed the app category.
//! 3. The policy decides ([`policy::decide`]); only then does the one shared
//!    [`RateFloor`] admit the attempt.

use traction_core::{AppCategory, FrameTrigger};

use super::grab::Focus;
use super::nonce::StoredNonce;
use super::policy::{self, Activity, Decision, FocusSnapshot};
use super::schedule::{Schedule, Slot};
use super::triggers::RateFloor;

/// A capture attempt the policy allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    pub trigger: FrameTrigger,
    /// The schedule slot (scheduled Frames only).
    pub slot: Option<Slot>,
    /// The checked window, for the child's `--display` and `--expect-focus`.
    pub focus: Focus,
}

/// Everything one step reads.
pub struct Readings<'a> {
    pub now_ms: u64,
    /// The stored nonce if it may seed the schedule now.
    pub nonce: Option<&'a StoredNonce>,
    /// A fresh `TURN_START` / `TOOL_FAIL` since the last step.
    pub event: Option<FrameTrigger>,
    pub activity: Activity,
    pub snapshot: Option<FocusSnapshot>,
}

pub struct Engine {
    schedule: Schedule,
    floor: RateFloor,
    last_category: Option<AppCategory>,
}

impl Engine {
    pub fn new(schedule: Schedule, floor: RateFloor) -> Self {
        Self {
            schedule,
            floor,
            last_category: None,
        }
    }

    /// Visual Proof Mode turned off (or unusable): forget the schedule and
    /// the last category.
    pub fn reset(&mut self) {
        self.schedule.reset();
        self.last_category = None;
    }

    pub fn next_due_ms(&self) -> Option<u64> {
        self.schedule.next_due()
    }

    pub fn step(
        &mut self,
        readings: Readings<'_>,
        rand: &mut impl FnMut() -> [u8; 32],
    ) -> Option<Attempt> {
        self.step_with_slot(readings, rand, |_| true)
    }

    pub(super) fn step_with_slot(
        &mut self,
        readings: Readings<'_>,
        rand: &mut impl FnMut() -> [u8; 32],
        claim: impl FnOnce(&Slot) -> bool,
    ) -> Option<Attempt> {
        let Readings {
            now_ms,
            nonce,
            event,
            activity,
            snapshot,
        } = readings;
        let slot = self.schedule.poll(now_ms, nonce, rand).filter(claim);

        let category = snapshot.as_ref().map(FocusSnapshot::category);
        let shifted = match (self.last_category, category) {
            (Some(before), Some(after)) => before != after,
            _ => false,
        };
        self.last_category = category;

        let (trigger, slot) = if slot.is_some() {
            (FrameTrigger::Scheduled, slot)
        } else if let Some(trigger) = event {
            (trigger, None)
        } else if shifted {
            (FrameTrigger::FocusShift, None)
        } else {
            return None;
        };
        match policy::decide(activity, snapshot) {
            Decision::Allow(focus) if self.floor.admit(now_ms) => Some(Attempt {
                trigger,
                slot,
                focus,
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::capture::policy::TitleRead;

    const ACTIVE: Activity = Activity {
        project_active: true,
        paused: false,
    };

    fn engine() -> Engine {
        Engine::new(
            Schedule::fixed(60_000),
            RateFloor::new(Duration::from_secs(20)),
        )
    }

    fn focus(n: u32) -> Focus {
        Focus {
            token: format!("x11:{n}"),
            display: "0".into(),
        }
    }

    fn snap(category: AppCategory, n: u32) -> Option<FocusSnapshot> {
        Some(FocusSnapshot::new(
            focus(n),
            category,
            false,
            TitleRead::Text("main.rs - project".into()),
        ))
    }

    fn step(
        e: &mut Engine,
        now_ms: u64,
        event: Option<FrameTrigger>,
        activity: Activity,
        snapshot: Option<FocusSnapshot>,
    ) -> Option<Attempt> {
        e.step(
            Readings {
                now_ms,
                nonce: None,
                event,
                activity,
                snapshot,
            },
            &mut || [0; 32],
        )
    }

    #[test]
    fn a_due_slot_in_an_active_dev_window_is_a_scheduled_attempt() {
        let mut e = engine();
        let a = step(&mut e, 1_000, None, ACTIVE, snap(AppCategory::Ide, 1)).unwrap();
        assert_eq!(a.trigger, FrameTrigger::Scheduled);
        assert_eq!(a.slot.unwrap().t_ms, 1_000);
        assert_eq!(a.focus, focus(1));
    }

    #[test]
    fn other_is_never_captured_for_any_trigger() {
        let mut e = engine();
        for (now, event) in [
            (1_000, None),
            (30_000, Some(FrameTrigger::TurnStart)),
            (60_000, Some(FrameTrigger::ToolFail)),
        ] {
            assert!(step(&mut e, now, event, ACTIVE, snap(AppCategory::Other, 1)).is_none());
        }
    }

    #[test]
    fn with_no_project_activity_there_are_no_attempts_and_slots_still_advance() {
        let mut e = engine();
        let idle = Activity {
            project_active: false,
            paused: false,
        };
        assert!(step(&mut e, 1_000, None, idle, snap(AppCategory::Ide, 1)).is_none());
        // The slot at 1_000 was spent: the same slot is not offered later,
        // so activity at 2_000 sees nothing due until 61_000.
        assert!(step(&mut e, 2_000, None, ACTIVE, snap(AppCategory::Ide, 1)).is_none());
        let a = step(&mut e, 61_000, None, ACTIVE, snap(AppCategory::Ide, 1)).unwrap();
        assert_eq!(a.slot.unwrap().t_ms, 61_000);
    }

    #[test]
    fn a_paused_session_takes_no_frames() {
        let mut e = engine();
        let paused = Activity {
            paused: true,
            ..ACTIVE
        };
        assert!(step(&mut e, 1_000, None, paused, snap(AppCategory::Ide, 1)).is_none());
    }

    #[test]
    fn the_floor_holds_across_mixed_triggers_and_a_floored_slot_is_still_spent() {
        let mut e = engine();
        // Scheduled at 1_000 takes the floor.
        assert!(step(&mut e, 1_000, None, ACTIVE, snap(AppCategory::Ide, 1)).is_some());
        // Event triggers inside 20 s are refused...
        for (now, trigger) in [
            (5_000, FrameTrigger::TurnStart),
            (10_000, FrameTrigger::ToolFail),
            (20_999, FrameTrigger::TurnStart),
        ] {
            assert!(
                step(
                    &mut e,
                    now,
                    Some(trigger),
                    ACTIVE,
                    snap(AppCategory::Ide, 1)
                )
                .is_none(),
                "{now}"
            );
        }
        // ...a focus shift too...
        assert!(step(&mut e, 15_000, None, ACTIVE, snap(AppCategory::Browser, 2)).is_none());
        // ...and one 20 s after the last admitted attempt goes through.
        let a = step(
            &mut e,
            21_000,
            Some(FrameTrigger::ToolFail),
            ACTIVE,
            snap(AppCategory::Browser, 2),
        )
        .unwrap();
        assert_eq!(a.trigger, FrameTrigger::ToolFail);
        assert_eq!(a.slot, None, "event Frames carry no schedule slot");
    }

    #[test]
    fn a_slot_that_falls_due_inside_the_floor_is_spent_without_a_frame() {
        let mut e = Engine::new(
            Schedule::fixed(10_000),
            RateFloor::new(Duration::from_secs(20)),
        );
        let ide = || snap(AppCategory::Ide, 1);
        assert!(step(&mut e, 1_000, None, ACTIVE, ide()).is_some());
        assert!(
            step(&mut e, 11_000, None, ACTIVE, ide()).is_none(),
            "floored"
        );
        assert!(
            step(&mut e, 11_500, None, ACTIVE, ide()).is_none(),
            "and spent"
        );
        let a = step(&mut e, 21_000, None, ACTIVE, ide()).unwrap();
        assert_eq!(a.slot.unwrap().t_ms, 21_000);
    }

    #[test]
    fn a_focus_shift_to_another_dev_category_triggers_but_back_to_other_does_not() {
        let mut e = engine();
        assert!(step(&mut e, 1_000, None, ACTIVE, snap(AppCategory::Ide, 1)).is_some());
        assert!(step(&mut e, 2_000, None, ACTIVE, snap(AppCategory::Ide, 1)).is_none());
        let a = step(&mut e, 30_000, None, ACTIVE, snap(AppCategory::Browser, 2)).unwrap();
        assert_eq!(a.trigger, FrameTrigger::FocusShift);
        // Same category, a different window: not a category change.
        assert!(step(&mut e, 55_000, None, ACTIVE, snap(AppCategory::Browser, 3)).is_none());
        // Leaving for an app that is never captured: nothing.
        assert!(step(&mut e, 56_000, None, ACTIVE, snap(AppCategory::Other, 4)).is_none());
        // Returning to a dev app from `other` is a shift.
        let a = step(&mut e, 59_000, None, ACTIVE, snap(AppCategory::Terminal, 5)).unwrap();
        assert_eq!(a.trigger, FrameTrigger::FocusShift);
    }

    #[test]
    fn a_denylisted_window_takes_no_frame_for_any_trigger() {
        let mut e = engine();
        let private = Some(FocusSnapshot::new(
            focus(9),
            AppCategory::Browser,
            false,
            TitleRead::Text("Docs - Google Chrome (Incognito)".into()),
        ));
        let manager = Some(FocusSnapshot::new(
            focus(9),
            AppCategory::Other,
            true,
            TitleRead::Unreadable,
        ));
        for (now, snapshot) in [
            (1_000, private.clone()),
            (50_000, manager.clone()),
            (99_000, private),
        ] {
            assert!(step(&mut e, now, Some(FrameTrigger::ToolFail), ACTIVE, snapshot).is_none());
        }
        assert!(step(&mut e, 120_000, None, ACTIVE, manager).is_none());
    }
}
