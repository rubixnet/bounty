//! Who may be captured, and when (spec S2, Q4 and Q5). A pure decision over
//! one [`FocusSnapshot`] read by the daemon right before it would spawn a
//! `capture-frame` child. The child's `--expect-focus` re-check closes the
//! race between this check and the grab.
//!
//! A Frame is allowed only if all hold: a Project is active, the session is
//! not paused, a window is focused, the denylist passes, and the focused
//! app's category is `ide`, `terminal`, `browser` or `ai_desktop`.
//!
//! **Denylist, fail closed.**
//! - Password managers are matched by app identity (the lists in
//!   `presence::category`).
//! - Private/incognito browser windows and focused `.env` files are matched
//!   on the window title, in memory, against the fixed pattern sets below.
//!   The title is dropped as soon as [`decide`] returns: [`Decision`] holds
//!   only the opaque focus identity or a closed reason, and nothing is
//!   logged or stored.
//! - If the title of a `browser`, `ide` or `terminal` window cannot be read
//!   (or reads empty), no Frame is taken.

use traction_core::AppCategory;

use super::grab::Focus;
use crate::presence::category;

/// Whether a window title could be read.
#[derive(Clone, PartialEq, Eq)]
pub enum TitleRead {
    Text(String),
    Unreadable,
}

/// The focused window as the daemon reads it: opaque focus identity, the
/// app's category and password-manager flag (both decided from the app
/// identity, which is not kept), and the title. Not `Debug` and never
/// stored: the title lives only until [`decide`] returns.
#[derive(Clone)]
pub struct FocusSnapshot {
    focus: Focus,
    category: AppCategory,
    password_manager: bool,
    title: TitleRead,
}

impl FocusSnapshot {
    pub fn new(
        focus: Focus,
        category: AppCategory,
        password_manager: bool,
        title: TitleRead,
    ) -> Self {
        Self {
            focus,
            category,
            password_manager,
            title,
        }
    }

    /// From a macOS bundle identifier.
    pub fn macos(bundle_id: &str, focus: Focus, title: TitleRead) -> Self {
        Self::new(
            focus,
            category::macos_bundle_id(bundle_id),
            category::macos_is_password_manager(bundle_id),
            title,
        )
    }

    /// From a Windows executable name or path.
    pub fn windows(path: &str, focus: Focus, title: TitleRead) -> Self {
        Self::new(
            focus,
            category::windows_executable(path),
            category::windows_is_password_manager(path),
            title,
        )
    }

    /// From an X11 `WM_CLASS` pair.
    pub fn x11(instance: &str, class: &str, focus: Focus, title: TitleRead) -> Self {
        Self::new(
            focus,
            category::x11_wm_class(instance, class),
            category::x11_is_password_manager(instance, class),
            title,
        )
    }

    /// The focused app's category.
    pub fn category(&self) -> AppCategory {
        self.category
    }
}

/// What the daemon knows about the work, from SQLite (not from the screen).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Activity {
    /// A `FILE_MUTATION` or Harness event for a tracked Project within
    /// `CAPTURE_ACTIVE_WINDOW`.
    pub project_active: bool,
    /// A session with recent activity is paused (`/stop-track`).
    pub paused: bool,
}

/// Why no Frame is taken. A closed set, never text, kept in memory only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DenyReason {
    ProjectInactive,
    Paused,
    NoFocus,
    PasswordManager,
    PrivateWindow,
    EnvFile,
    TitleUnreadable,
    CategoryNotCaptured,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Capture. Carries only the opaque focus identity for the child.
    Allow(Focus),
    Deny(DenyReason),
}

/// Titles that mark a private browsing window, lowercase, matched as
/// substrings of the lowercased title. Every browser's patterns apply to
/// every `browser` window (the union errs toward not capturing).
///
/// | Browser | Title marker |
/// |---|---|
/// | Chrome, Chromium, Arc, Opera | `incognito` |
/// | Edge | `inprivate` |
/// | Firefox, Safari | `private browsing` |
/// | Brave, Vivaldi, Opera, Safari | `(private)`, `private window`, ` - private`, ` — private` |
/// | Tor Browser | `tor browser` |
pub const PRIVATE_WINDOW_PATTERNS: &[&str] = &[
    "incognito",
    "inprivate",
    "private browsing",
    "private window",
    "(private)",
    "[private]",
    " - private",
    " \u{2014} private",
    "tor browser",
];

/// A token of a window title that names a secrets file: `.env`, `.env.*`
/// (`.env.local`, `.env.production`), `.envrc`, `.env-*` or `*.env`
/// (`prod.env`). Matched per token, so `environment.ts` or `convention.md`
/// do not match.
pub fn title_has_env_file(title: &str) -> bool {
    title
        .to_lowercase()
        .split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\''
                        | '('
                        | ')'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '<'
                        | '>'
                        | ','
                        | ';'
                        | ':'
                        | '|'
                        | '*'
                        | '/'
                        | '\\'
                        | '\u{2014}'
                        | '\u{2013}'
                        | '\u{25cf}'
                        | '\u{2022}'
                        | '`'
                )
        })
        .any(|token| {
            let token = token.trim_matches(|c| c == '~' || c == '#');
            token.starts_with(".env") && !token.starts_with(".environment")
                || (token.ends_with(".env") && token.len() > ".env".len())
        })
}

/// Whether a title marks a private browsing window.
pub fn title_is_private_window(title: &str) -> bool {
    let lower = title.to_lowercase();
    PRIVATE_WINDOW_PATTERNS.iter().any(|p| lower.contains(p))
}

/// Whether the category must have a readable title (fail closed).
fn needs_title(category: AppCategory) -> bool {
    matches!(
        category,
        AppCategory::Browser | AppCategory::Ide | AppCategory::Terminal
    )
}

/// Decides whether a Frame may be taken now. The snapshot, and with it the
/// title, is consumed.
pub fn decide(activity: Activity, snapshot: Option<FocusSnapshot>) -> Decision {
    if !activity.project_active {
        return Decision::Deny(DenyReason::ProjectInactive);
    }
    if activity.paused {
        return Decision::Deny(DenyReason::Paused);
    }
    let Some(snapshot) = snapshot else {
        return Decision::Deny(DenyReason::NoFocus);
    };
    // The denylist runs before the category rule, so a password manager is
    // refused for its identity even if a table ever calls it an ordinary app.
    if snapshot.password_manager {
        return Decision::Deny(DenyReason::PasswordManager);
    }
    match &snapshot.title {
        TitleRead::Text(title) if !title.trim().is_empty() => {
            if snapshot.category == AppCategory::Browser && title_is_private_window(title) {
                return Decision::Deny(DenyReason::PrivateWindow);
            }
            if title_has_env_file(title) {
                return Decision::Deny(DenyReason::EnvFile);
            }
        }
        _ if needs_title(snapshot.category) => {
            return Decision::Deny(DenyReason::TitleUnreadable);
        }
        _ => {}
    }
    if snapshot.category == AppCategory::Other {
        return Decision::Deny(DenyReason::CategoryNotCaptured);
    }
    Decision::Allow(snapshot.focus)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GO: Activity = Activity {
        project_active: true,
        paused: false,
    };

    fn focus() -> Focus {
        Focus {
            token: "x11:1".into(),
            display: "0".into(),
        }
    }

    fn text(t: &str) -> TitleRead {
        TitleRead::Text(t.to_owned())
    }

    fn snap(category: AppCategory, title: TitleRead) -> Option<FocusSnapshot> {
        Some(FocusSnapshot::new(focus(), category, false, title))
    }

    fn deny(d: Decision) -> DenyReason {
        match d {
            Decision::Deny(r) => r,
            Decision::Allow(_) => panic!("expected a denial"),
        }
    }

    #[test]
    fn an_ordinary_dev_window_in_an_active_project_is_captured() {
        for category in [
            AppCategory::Ide,
            AppCategory::Terminal,
            AppCategory::Browser,
            AppCategory::AiDesktop,
        ] {
            assert_eq!(
                decide(GO, snap(category, text("main.rs - project"))),
                Decision::Allow(focus()),
                "{category:?}"
            );
        }
        // An AI desktop app needs no readable title.
        assert_eq!(
            decide(GO, snap(AppCategory::AiDesktop, TitleRead::Unreadable)),
            Decision::Allow(focus())
        );
    }

    #[test]
    fn other_is_never_captured_and_no_activity_means_no_frame() {
        assert_eq!(
            deny(decide(GO, snap(AppCategory::Other, text("Spotify")))),
            DenyReason::CategoryNotCaptured
        );
        assert_eq!(
            deny(decide(GO, snap(AppCategory::Other, TitleRead::Unreadable))),
            DenyReason::CategoryNotCaptured
        );
        let idle = Activity {
            project_active: false,
            paused: false,
        };
        assert_eq!(
            deny(decide(idle, snap(AppCategory::Ide, text("main.rs")))),
            DenyReason::ProjectInactive
        );
        let paused = Activity { paused: true, ..GO };
        assert_eq!(
            deny(decide(paused, snap(AppCategory::Ide, text("main.rs")))),
            DenyReason::Paused
        );
        assert_eq!(deny(decide(GO, None)), DenyReason::NoFocus);
    }

    #[test]
    fn a_password_manager_is_refused_by_identity_whatever_its_category_or_title() {
        for category in [AppCategory::Other, AppCategory::Browser, AppCategory::Ide] {
            let s = FocusSnapshot::new(focus(), category, true, text("main.rs"));
            assert_eq!(deny(decide(GO, Some(s))), DenyReason::PasswordManager);
        }
        let s = FocusSnapshot::macos("com.1password.1password", focus(), text("Vault"));
        assert_eq!(deny(decide(GO, Some(s))), DenyReason::PasswordManager);
        let s = FocusSnapshot::windows(r"C:\x\Bitwarden.exe", focus(), TitleRead::Unreadable);
        assert_eq!(deny(decide(GO, Some(s))), DenyReason::PasswordManager);
        let s = FocusSnapshot::x11("keepassxc", "KeePassXC", focus(), text("db"));
        assert_eq!(deny(decide(GO, Some(s))), DenyReason::PasswordManager);
    }

    #[test]
    fn every_private_mode_pattern_denies_a_browser_window() {
        for pattern in PRIVATE_WINDOW_PATTERNS {
            let title = format!("Docs{pattern} Mozilla");
            assert_eq!(
                deny(decide(GO, snap(AppCategory::Browser, text(&title)))),
                DenyReason::PrivateWindow,
                "{title}"
            );
        }
        for title in [
            "New Tab - Google Chrome (Incognito)",
            "Example \u{2014} Mozilla Firefox (Private Browsing)",
            "Example - [InPrivate] - Microsoft Edge",
            "Example - Brave (Private)",
            "Example - Brave Private Window with Tor",
        ] {
            assert_eq!(
                deny(decide(GO, snap(AppCategory::Browser, text(title)))),
                DenyReason::PrivateWindow,
                "{title}"
            );
        }
        assert!(matches!(
            decide(
                GO,
                snap(AppCategory::Browser, text("Rust docs - Mozilla Firefox"))
            ),
            Decision::Allow(_)
        ));
    }

    #[test]
    fn a_focused_env_file_is_refused_in_any_app() {
        for title in [
            ".env - project - Visual Studio Code",
            "\u{25cf} .env.local \u{2014} project",
            "project \u{2013} .env.production",
            "nvim ~/work/app/.env",
            "prod.env - Zed",
            ".envrc (project) - IDE",
            "cat .env",
        ] {
            for category in [
                AppCategory::Ide,
                AppCategory::Terminal,
                AppCategory::Browser,
            ] {
                assert_eq!(
                    deny(decide(GO, snap(category, text(title)))),
                    DenyReason::EnvFile,
                    "{title}"
                );
            }
        }
        for title in [
            "environment.ts - project",
            "convention.md",
            "env.rs - project",
            "main.rs - dev environment",
        ] {
            assert!(
                matches!(
                    decide(GO, snap(AppCategory::Ide, text(title))),
                    Decision::Allow(_)
                ),
                "{title}"
            );
        }
    }

    #[test]
    fn an_unreadable_or_empty_title_fails_closed_for_browser_ide_and_terminal() {
        for category in [
            AppCategory::Browser,
            AppCategory::Ide,
            AppCategory::Terminal,
        ] {
            for title in [TitleRead::Unreadable, text(""), text("   ")] {
                assert_eq!(
                    deny(decide(GO, snap(category, title))),
                    DenyReason::TitleUnreadable,
                    "{category:?}"
                );
            }
        }
    }
}
