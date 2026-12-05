//! The pure menu model: `(status) -> items, enabled flags, icon state`.
//!
//! Nothing here touches the OS, so every status is unit tested. The shell in
//! `main.rs` only applies a [`MenuModel`] to the real menu.

use crate::time;

/// What the daemon reports (or that it cannot be reached).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Tracking,
    /// `until_ms` is the planned end in Unix milliseconds; `None` is
    /// "until Resume".
    Paused {
        until_ms: Option<i64>,
    },
    Offline,
}

/// The three tray icon states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconState {
    Tracking,
    Paused,
    Offline,
}

/// What a menu item does when chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Pause for 30 minutes.
    Pause30m,
    /// Pause for 2 hours.
    Pause2h,
    /// Pause until Resume.
    PauseUntilResume,
    Resume,
    /// Quits the helper only; the daemon keeps running.
    Quit,
}

/// One menu row. `action` is `None` for the status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub action: Option<Action>,
    pub label: String,
    pub enabled: bool,
}

/// The whole menu for one status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuModel {
    pub icon: IconState,
    /// Status line first, then Pause 30m, Pause 2h, Pause until Resume,
    /// Resume, Quit Tray.
    pub items: Vec<Item>,
}

impl MenuModel {
    pub fn status_line(&self) -> &str {
        &self.items[0].label
    }

    pub fn item(&self, action: Action) -> &Item {
        self.items
            .iter()
            .find(|item| item.action == Some(action))
            .expect("every action has one item")
    }
}

/// The menu for `status`. `utc_offset_secs` is the local offset used to show
/// the end time (`None`: the OS offset is unavailable, so UTC is shown and
/// labelled).
pub fn model(status: Status, utc_offset_secs: Option<i32>) -> MenuModel {
    let (icon, line) = match status {
        Status::Tracking => (IconState::Tracking, "Tracking".to_owned()),
        Status::Paused { until_ms: Some(ms) } => (
            IconState::Paused,
            format!("Paused until {}", time::format_hhmm(ms, utc_offset_secs)),
        ),
        Status::Paused { until_ms: None } => (IconState::Paused, "Paused until Resume".to_owned()),
        Status::Offline => (IconState::Offline, "Daemon offline".to_owned()),
    };
    let online = status != Status::Offline;
    let paused = matches!(status, Status::Paused { .. });
    let row = |action, label: &str, enabled| Item {
        action: Some(action),
        label: label.to_owned(),
        enabled,
    };
    MenuModel {
        icon,
        items: vec![
            Item {
                action: None,
                label: line,
                enabled: false,
            },
            row(Action::Pause30m, "Pause 30m", online),
            row(Action::Pause2h, "Pause 2h", online),
            row(Action::PauseUntilResume, "Pause until Resume", online),
            row(Action::Resume, "Resume", paused),
            row(Action::Quit, "Quit Tray", true),
        ],
    }
}

/// What the global hotkey does in `status`: Tracking pauses for 30 minutes,
/// Paused resumes, Offline does nothing.
pub fn hotkey_action(status: Status) -> Option<Action> {
    match status {
        Status::Tracking => Some(Action::Pause30m),
        Status::Paused { .. } => Some(Action::Resume),
        Status::Offline => None,
    }
}

/// The one log line for a change of state, or `None` when the icon state is
/// unchanged (so a daemon that stays offline logs once, not every poll).
/// `reason` is the [`crate::client::Offline`] code, if any.
pub fn transition_line(
    previous: Option<IconState>,
    status: Status,
    reason: Option<&str>,
) -> Option<String> {
    let now = model(status, None).icon;
    if previous == Some(now) {
        return None;
    }
    Some(match status {
        Status::Offline => format!(
            "traction-tray: daemon offline ({})",
            reason.unwrap_or("unreachable")
        ),
        Status::Tracking => "traction-tray: tracking".to_owned(),
        Status::Paused { .. } => "traction-tray: paused".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enabled(model: &MenuModel, action: Action) -> bool {
        model.item(action).enabled
    }

    #[test]
    fn tracking_offers_every_pause_and_no_resume() {
        let m = model(Status::Tracking, Some(0));
        assert_eq!(m.icon, IconState::Tracking);
        assert_eq!(m.status_line(), "Tracking");
        assert!(!m.items[0].enabled && m.items[0].action.is_none());
        for a in [Action::Pause30m, Action::Pause2h, Action::PauseUntilResume] {
            assert!(enabled(&m, a), "{a:?}");
        }
        assert!(!enabled(&m, Action::Resume));
        assert!(enabled(&m, Action::Quit));
        assert_eq!(
            m.items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
            [
                "Tracking",
                "Pause 30m",
                "Pause 2h",
                "Pause until Resume",
                "Resume",
                "Quit Tray"
            ]
        );
    }

    #[test]
    fn paused_until_a_time_shows_local_hh_mm_and_enables_resume() {
        // 2026-12-05 12:34:56 UTC, shown at UTC+01:00.
        let m = model(
            Status::Paused {
                until_ms: Some(1_796_474_096_000),
            },
            Some(3600),
        );
        assert_eq!(m.icon, IconState::Paused);
        assert_eq!(m.status_line(), "Paused until 13:34");
        assert!(enabled(&m, Action::Resume));
        assert!(
            enabled(&m, Action::Pause30m),
            "repeat Pause replaces the end"
        );
        assert!(enabled(&m, Action::Quit));
    }

    #[test]
    fn paused_without_an_offset_labels_utc() {
        let m = model(
            Status::Paused {
                until_ms: Some(1_796_474_096_000),
            },
            None,
        );
        assert_eq!(m.status_line(), "Paused until 12:34 UTC");
    }

    #[test]
    fn paused_until_resume_says_so() {
        let m = model(Status::Paused { until_ms: None }, Some(0));
        assert_eq!(m.icon, IconState::Paused);
        assert_eq!(m.status_line(), "Paused until Resume");
        assert!(enabled(&m, Action::Resume));
    }

    #[test]
    fn offline_disables_every_pause_and_resume_item() {
        let m = model(Status::Offline, Some(0));
        assert_eq!(m.icon, IconState::Offline);
        assert_eq!(m.status_line(), "Daemon offline");
        for a in [
            Action::Pause30m,
            Action::Pause2h,
            Action::PauseUntilResume,
            Action::Resume,
        ] {
            assert!(!enabled(&m, a), "{a:?}");
        }
        assert!(enabled(&m, Action::Quit), "Quit Tray always works");
    }

    #[test]
    fn a_state_change_logs_once_and_a_repeat_logs_nothing() {
        let paused = Status::Paused { until_ms: None };
        let first = transition_line(None, Status::Offline, Some("unreachable")).unwrap();
        assert_eq!(first, "traction-tray: daemon offline (unreachable)");
        assert_eq!(
            transition_line(Some(IconState::Offline), Status::Offline, Some("x")),
            None
        );
        assert_eq!(
            transition_line(Some(IconState::Offline), Status::Tracking, None).as_deref(),
            Some("traction-tray: tracking")
        );
        // A new pause end is not a state change.
        assert_eq!(
            transition_line(
                Some(IconState::Paused),
                Status::Paused { until_ms: Some(5) },
                None
            ),
            None
        );
        assert!(transition_line(Some(IconState::Tracking), paused, None).is_some());
    }

    #[test]
    fn the_hotkey_toggles_pause_30m_and_resume_and_ignores_offline() {
        assert_eq!(hotkey_action(Status::Tracking), Some(Action::Pause30m));
        assert_eq!(
            hotkey_action(Status::Paused { until_ms: None }),
            Some(Action::Resume)
        );
        assert_eq!(hotkey_action(Status::Offline), None);
    }
}
