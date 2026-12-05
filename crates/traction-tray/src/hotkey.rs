//! The global hotkey (`global-hotkey`: Carbon `RegisterEventHotKey` on macOS,
//! `RegisterHotKey` on Windows, an X11 grab on Linux).
//!
//! Registration can fail for reasons outside the helper's control (Wayland,
//! another app owns the shortcut, an unparsable `[tray] hotkey`). Every such
//! failure becomes [`Outcome::Unavailable`]: logged once as
//! `hotkey_unavailable`, after which the helper carries on and the menu still
//! works. Nothing here panics.

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyManager, HotKeyState};

/// The reason code logged when the hotkey cannot be had.
pub const UNAVAILABLE: &str = "hotkey_unavailable";

/// How a registration attempt ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Registered,
    /// Why, for the one log line.
    Unavailable(String),
}

/// The default: `Ctrl+Alt+Shift+P` (`Cmd+Opt+Shift+P` on macOS).
pub fn default_hotkey() -> HotKey {
    let primary = if cfg!(target_os = "macos") {
        Modifiers::META
    } else {
        Modifiers::CONTROL
    };
    HotKey::new(
        Some(primary | Modifiers::ALT | Modifiers::SHIFT),
        Code::KeyP,
    )
}

/// `spec` (a `[tray] hotkey` string such as `ctrl+alt+shift+KeyP`) or the
/// default when `None`.
pub fn parse(spec: Option<&str>) -> Result<HotKey, String> {
    match spec {
        None => Ok(default_hotkey()),
        Some(text) => text
            .parse::<HotKey>()
            .map_err(|error| format!("cannot parse hotkey {text:?}: {error}")),
    }
}

/// Registers `hotkey` on `manager`; any error is [`Outcome::Unavailable`].
pub fn register(manager: &GlobalHotKeyManager, hotkey: HotKey) -> Outcome {
    match manager.register(hotkey) {
        Ok(()) => Outcome::Registered,
        Err(error) => Outcome::Unavailable(error.to_string()),
    }
}

/// A live registration: keep it alive for as long as the hotkey should work.
pub struct Installed {
    /// Held so the OS keeps the registration; `None` when there is none.
    pub manager: Option<GlobalHotKeyManager>,
    /// The id of the hotkey whose events mean "toggle" (`None` when
    /// unavailable).
    pub id: Option<u32>,
    pub outcome: Outcome,
}

/// Creates the manager and registers the configured hotkey. Never fails: an
/// unavailable hotkey is reported in [`Installed::outcome`].
pub fn install(spec: Option<&str>) -> Installed {
    let unavailable = |why: String| Installed {
        manager: None,
        id: None,
        outcome: Outcome::Unavailable(why),
    };
    let hotkey = match parse(spec) {
        Ok(hotkey) => hotkey,
        Err(why) => return unavailable(why),
    };
    let manager = match GlobalHotKeyManager::new() {
        Ok(manager) => manager,
        Err(error) => return unavailable(error.to_string()),
    };
    match register(&manager, hotkey) {
        Outcome::Registered => Installed {
            id: Some(hotkey.id()),
            manager: Some(manager),
            outcome: Outcome::Registered,
        },
        outcome @ Outcome::Unavailable(_) => Installed {
            manager: None,
            id: None,
            outcome,
        },
    }
}

/// The one log line for an outcome, or `None` when all is well.
pub fn log_line(outcome: &Outcome) -> Option<String> {
    match outcome {
        Outcome::Registered => None,
        Outcome::Unavailable(why) => Some(format!("traction-tray: {UNAVAILABLE}: {why}")),
    }
}

/// A press (not the release) of the hotkey `id`.
pub fn is_press(event_id: u32, state: HotKeyState, id: Option<u32>) -> bool {
    state == HotKeyState::Pressed && id == Some(event_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_uses_the_platform_primary_modifier() {
        let hotkey = default_hotkey();
        let expected = if cfg!(target_os = "macos") {
            "super+alt+shift+KeyP"
        } else {
            "control+alt+shift+KeyP"
        };
        assert_eq!(hotkey, expected.parse::<HotKey>().unwrap());
        assert_eq!(parse(None).unwrap(), hotkey);
    }

    #[test]
    fn a_configured_hotkey_overrides_the_default() {
        assert_eq!(
            parse(Some("ctrl+shift+KeyK")).unwrap(),
            "ctrl+shift+KeyK".parse::<HotKey>().unwrap()
        );
    }

    #[test]
    fn an_unparsable_hotkey_is_unavailable_and_creates_nothing() {
        let installed = install(Some("ctrl+shift+NotAKey"));
        assert!(installed.manager.is_none() && installed.id.is_none());
        let Outcome::Unavailable(why) = &installed.outcome else {
            panic!("expected unavailable");
        };
        assert!(why.contains("NotAKey"), "{why}");
        let line = log_line(&installed.outcome).unwrap();
        assert!(
            line.starts_with("traction-tray: hotkey_unavailable: "),
            "{line}"
        );
        assert_eq!(log_line(&Outcome::Registered), None);
    }

    #[test]
    fn registering_the_same_hotkey_twice_is_unavailable() {
        let manager = match GlobalHotKeyManager::new() {
            Ok(manager) => manager,
            Err(error) => {
                // No display (headless Linux): creation itself is the
                // unavailable path, covered by `install`.
                println!("SKIPPED (hotkey double registration): reason=no_manager: {error}");
                return;
            }
        };
        // X11 (Xvfb in CI) has no keycode for F19; F12 is in every keymap.
        let key = if cfg!(target_os = "linux") {
            "ctrl+alt+shift+F12"
        } else {
            "ctrl+alt+shift+F19"
        };
        let hotkey = key.parse::<HotKey>().unwrap();
        assert_eq!(register(&manager, hotkey), Outcome::Registered);
        let second = register(&manager, hotkey);
        assert!(matches!(second, Outcome::Unavailable(_)), "{second:?}");
        let _ = manager.unregister(hotkey);
    }

    #[test]
    fn only_a_press_of_our_hotkey_counts() {
        assert!(is_press(7, HotKeyState::Pressed, Some(7)));
        assert!(!is_press(7, HotKeyState::Released, Some(7)));
        assert!(!is_press(8, HotKeyState::Pressed, Some(7)));
        assert!(!is_press(7, HotKeyState::Pressed, None));
    }
}
