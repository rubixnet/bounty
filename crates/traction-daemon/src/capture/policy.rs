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
//! - Private/incognito windows (browsers and editors/IDEs) and focused
//!   `.env` files are matched
//!   on the window title, in memory, against the fixed pattern sets below.
//!   The title is dropped as soon as [`decide`] returns: [`Decision`] holds
//!   only the opaque focus identity or a closed reason, and nothing is
//!   logged or stored.
//! - If the title of a `browser`, `ide` or `terminal` window cannot be read
//!   (or reads empty), no Frame is taken.
//! - On macOS no browser window is captured: its title carries no private-mode
//!   marker (a Safari private window reads `Start Page`; Chromium-family
//!   incognito windows read the page title), and nothing else the daemon may
//!   read without new permission prompts tells a private window from a
//!   normal one.

use traction_core::AppCategory;

use super::grab::Focus;
use crate::presence::category;

/// Whether a window title could be read.
#[derive(Clone, PartialEq, Eq)]
pub enum TitleRead {
    Text(String),
    Unreadable,
}

/// How an X11 title property is encoded: `_NET_WM_NAME` is `UTF8_STRING`,
/// the legacy `WM_NAME` asked for as `STRING` is Latin-1.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum X11TitleEncoding {
    Utf8,
    Latin1,
}

impl TitleRead {
    /// A title from an X11 `GetProperty` reply, failing closed: an empty
    /// value, a value the server cut short (`bytes_after > 0`, so the part
    /// that might hold `.env` or `(Incognito)` was never read) or bytes that
    /// are not valid UTF-8 are all [`TitleRead::Unreadable`].
    pub fn from_x11_property(value: &[u8], bytes_after: u32, encoding: X11TitleEncoding) -> Self {
        if value.is_empty() || bytes_after > 0 {
            return TitleRead::Unreadable;
        }
        match encoding {
            X11TitleEncoding::Utf8 => std::str::from_utf8(value)
                .map_or(TitleRead::Unreadable, |s| TitleRead::Text(s.to_owned())),
            X11TitleEncoding::Latin1 => {
                TitleRead::Text(value.iter().map(|b| char::from(*b)).collect())
            }
        }
    }
}

/// The focused window as the daemon reads it: opaque focus identity, the
/// app's category and password-manager flag (both decided from the app
/// identity, which is not kept), and the title. Not `Debug` and never
/// stored: the title lives only until [`decide`] returns.
#[derive(Clone, PartialEq, Eq)]
pub struct FocusSnapshot {
    focus: Focus,
    category: AppCategory,
    password_manager: bool,
    /// Whether a private window would show in the title. `false` for macOS
    /// browsers, which are then refused whatever the title says.
    private_mode_in_title: bool,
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
            private_mode_in_title: true,
            title,
        }
    }

    /// From a macOS bundle identifier. A macOS browser window's private mode
    /// cannot be read from its title, so it fails closed.
    pub fn macos(bundle_id: &str, focus: Focus, title: TitleRead) -> Self {
        let category = category::macos_bundle_id(bundle_id);
        Self {
            private_mode_in_title: category != AppCategory::Browser,
            ..Self::new(
                focus,
                category,
                category::macos_is_password_manager(bundle_id),
                title,
            )
        }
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
    /// A browser window whose private mode cannot be told from its title
    /// (every macOS browser window).
    PrivateStateUnknown,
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
/// every `browser` and `ide` window (the union errs toward not capturing).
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

/// Whether a title names a dotenv file. The title is split into tokens at
/// every character that cannot be part of a file name (anything but letters,
/// digits, `.`, `-` and `_`: spaces, `/`, `\`, quotes, brackets, bullets,
/// dashes), so paths and editor decorations fall away. A token matches when
/// it holds `.env` that is
/// - at its start (`.env`, `.env.local`, `.env.production`, `.env-sample`,
///   `.envrc`), or
/// - after at least one character (`config.env`, `prod.env`,
///   `config.env.local`),
///
/// and the `.env` is followed by the end, `.`, `-` or `_` (or is `.envrc`).
/// `.envelope`, `.environment.ts` and `envoy.yaml` do not match. Where it is
/// ambiguous this errs toward blocking: a missed `.env` is worse than a
/// refused Frame.
pub fn title_has_env_file(title: &str) -> bool {
    title
        .to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | '-' | '_')))
        .any(token_names_env_file)
}

fn token_names_env_file(token: &str) -> bool {
    // A sentence's full stop after the name.
    let token = token.trim_end_matches('.');
    token.match_indices(".env").any(|(at, _)| {
        let after = &token[at + ".env".len()..];
        let boundary = after.is_empty() || after.starts_with(['.', '-', '_']);
        boundary || (at == 0 && after == "rc")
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
    decide_focus(snapshot)
}

/// Apply the window policy at admission and on both sides of the OS grab.
/// Only the opaque window and display identities survive the decision.
pub(super) fn decide_focus(snapshot: Option<FocusSnapshot>) -> Decision {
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
            if matches!(snapshot.category, AppCategory::Browser | AppCategory::Ide)
                && title_is_private_window(title)
            {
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
    if snapshot.category == AppCategory::Browser && !snapshot.private_mode_in_title {
        return Decision::Deny(DenyReason::PrivateStateUnknown);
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
    fn env_file_titles_are_caught_and_lookalikes_are_not() {
        let blocked = [
            ".env",
            ".env.local",
            ".env.production",
            ".env.development.local",
            "config.env",
            "config.env.local",
            "prod.env",
            ".envrc",
            ".env-sample",
            "\u{25cf} .env.local \u{2014} proj",
            "src/.env.production - VS Code",
            "C:\\work\\app\\config.env.local - Notepad",
            "vim ./deploy/prod.env",
            "[.env] - proj",
            "\"config.env\" (proj)",
            "Editing .ENV.Local",
            "open .env.",
        ];
        for title in blocked {
            assert!(title_has_env_file(title), "should block {title:?}");
            assert_eq!(
                deny(decide(GO, snap(AppCategory::Ide, text(title)))),
                DenyReason::EnvFile,
                "{title}"
            );
        }
        let allowed = [
            ".envelope",
            ".envelope.txt - proj",
            ".environment.ts",
            "src/.environment.ts - proj",
            "envoy.yaml",
            "envoy.yaml - proj",
            "environment.ts",
            "env.rs - project",
            "main.rs - dev environment",
            "convention.md",
            "myenv.rs",
            "dotenv.rs - proj",
        ];
        for title in allowed {
            assert!(!title_has_env_file(title), "should not block {title:?}");
        }
    }

    #[test]
    fn private_window_patterns_apply_to_editors_too_and_fail_closed() {
        for pattern in PRIVATE_WINDOW_PATTERNS {
            let title = format!("notes.md{pattern} - Editor");
            for category in [AppCategory::Browser, AppCategory::Ide] {
                assert_eq!(
                    deny(decide(GO, snap(category, text(&title)))),
                    DenyReason::PrivateWindow,
                    "{category:?}: {title}"
                );
            }
        }
        assert_eq!(
            deny(decide(
                GO,
                snap(AppCategory::Ide, text("main.rs - proj (Incognito)"))
            )),
            DenyReason::PrivateWindow
        );
        // An unreadable editor title is still refused, and an ordinary one
        // still captured.
        assert_eq!(
            deny(decide(GO, snap(AppCategory::Ide, TitleRead::Unreadable))),
            DenyReason::TitleUnreadable
        );
        assert!(matches!(
            decide(GO, snap(AppCategory::Ide, text("main.rs - proj"))),
            Decision::Allow(_)
        ));
    }

    #[test]
    fn an_x11_title_that_was_cut_short_or_is_not_valid_text_is_unreadable() {
        use super::X11TitleEncoding::{Latin1, Utf8};
        let full = TitleRead::from_x11_property(b"main.rs - proj", 0, Utf8);
        assert!(full == text("main.rs - proj"));
        // The server had more bytes than were asked for: whatever follows
        // (a `.env`, an `(Incognito)`) was never seen.
        let cut = TitleRead::from_x11_property(&[b'a'; 1024], 7, Utf8);
        assert!(cut == TitleRead::Unreadable);
        let cut_legacy = TitleRead::from_x11_property(&[b'a'; 1024], 1, Latin1);
        assert!(cut_legacy == TitleRead::Unreadable);
        // Not UTF-8 although typed UTF8_STRING.
        assert!(TitleRead::from_x11_property(b"a\xff.env", 0, Utf8) == TitleRead::Unreadable);
        // Absent.
        assert!(TitleRead::from_x11_property(b"", 0, Utf8) == TitleRead::Unreadable);
        // Latin-1 maps byte for byte.
        assert!(TitleRead::from_x11_property(b"caf\xe9 .env", 0, Latin1) == text("caf\u{e9} .env"));
        assert_eq!(
            deny(decide(
                GO,
                snap(
                    AppCategory::Ide,
                    TitleRead::from_x11_property(&[b'a'; 1024], 9, Utf8)
                )
            )),
            DenyReason::TitleUnreadable
        );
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
