//! The opt-in permission flow (spec S2, Q6).
//!
//! **`visual-proof enable` is the only path that ever asks the OS for screen
//! capture access.** [`request_access`] is called from exactly one place,
//! the `enable` command in [`super::settings`]; install, startup, the
//! scheduler, the `capture-frame` child and every other command only
//! *check* (`grab::permission_granted`, which never prompts). A source scan
//! in `tests/presence_sources.rs` pins this.
//!
//! `status` reports `on | off | permission_missing | unsupported(wayland |
//! macos_version)`. Wayland never tries the portal.

use std::ffi::OsStr;
use std::fmt;
use std::path::Path;

use super::grab;
use super::settings::VisualProof;

/// Why Visual Proof Mode cannot work on this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsupported {
    /// A Wayland session (and no X11 display): the portal is never tried.
    Wayland,
    /// macOS older than 14 (no `SCScreenshotManager`).
    MacosVersion,
}

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Unsupported::Wayland => "wayland",
            Unsupported::MacosVersion => "macos_version",
        })
    }
}

/// What `visual-proof status` reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    On,
    Off,
    /// Enabled, but the OS has not granted screen capture (macOS).
    PermissionMissing,
    Unsupported(Unsupported),
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Status::On => f.write_str("on"),
            Status::Off => f.write_str("off"),
            Status::PermissionMissing => f.write_str("permission_missing"),
            Status::Unsupported(why) => write!(f, "unsupported({why})"),
        }
    }
}

/// The Linux session check, from the environment's two display variables.
/// An X11 display wins (XWayland included: `GetImage` works there for the
/// X clients only, and the child fails cleanly for the rest).
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "only Linux calls it; unit-tested everywhere")
)]
pub fn linux_support(
    display: Option<&OsStr>,
    wayland_display: Option<&OsStr>,
) -> Result<(), Unsupported> {
    let set = |v: Option<&OsStr>| v.is_some_and(|v| !v.is_empty());
    if set(display) {
        Ok(())
    } else if set(wayland_display) {
        Err(Unsupported::Wayland)
    } else {
        // No display at all: nothing to capture, and nothing to blame.
        Ok(())
    }
}

/// The status given the flag and the host's support and permission.
pub fn compose(enabled: bool, support: Result<(), Unsupported>, granted: bool) -> Status {
    match (support, enabled) {
        (Err(why), _) => Status::Unsupported(why),
        (Ok(()), false) => Status::Off,
        (Ok(()), true) if !granted => Status::PermissionMissing,
        (Ok(()), true) => Status::On,
    }
}

/// The current status. Never prompts.
pub fn status(data_dir: &Path) -> Status {
    compose(
        VisualProof::load(data_dir).enabled,
        grab::support(),
        grab::permission_granted(),
    )
}

/// Asks macOS for Screen Recording access (shows the system prompt the
/// first time). `true` when access is already granted. **Only
/// `visual-proof enable` calls this**; on other OSes it is a no-op that
/// reports `true`.
pub fn request_access() -> bool {
    #[cfg(target_os = "macos")]
    {
        objc2_core_graphics::CGRequestScreenCaptureAccess()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_is_one_of_the_five_documented_words() {
        let ok = Ok(());
        assert_eq!(compose(false, ok, true).to_string(), "off");
        assert_eq!(compose(false, ok, false).to_string(), "off");
        assert_eq!(compose(true, ok, true).to_string(), "on");
        assert_eq!(compose(true, ok, false).to_string(), "permission_missing");
        assert_eq!(
            compose(true, Err(Unsupported::Wayland), true).to_string(),
            "unsupported(wayland)"
        );
        assert_eq!(
            compose(false, Err(Unsupported::MacosVersion), true).to_string(),
            "unsupported(macos_version)"
        );
    }

    #[test]
    fn wayland_is_unsupported_and_an_x11_display_wins() {
        let (x, w) = (Some(OsStr::new(":0")), Some(OsStr::new("wayland-0")));
        assert_eq!(linux_support(None, w), Err(Unsupported::Wayland));
        assert_eq!(linux_support(x, w), Ok(()), "XWayland has an X display");
        assert_eq!(linux_support(x, None), Ok(()));
        assert_eq!(linux_support(None, None), Ok(()));
        assert_eq!(
            linux_support(Some(OsStr::new("")), w),
            Err(Unsupported::Wayland)
        );
    }
}
