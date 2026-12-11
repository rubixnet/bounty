//! Seam: Visual Proof Mode S2, capture policy (spec "Testing seams" row S2,
//! Gate 3).
//!
//! - **Linux (Xvfb) and Windows, real windows**: a real daemon, with a real
//!   focused window of each denied kind, takes zero Frames over a scheduled
//!   run (and event triggers), then takes one when an allowed window
//!   takes the focus (so the zeros are the policy, not a broken pipeline).
//! - **Every OS (the macOS CI path, deviation 3)**: the same policy against
//!   recorded focus snapshots (the real identity strings of each OS), plus
//!   the `Engine` rules: `other` never, no activity no Frames, the 20 s floor.
//! - `#[ignore] macos_real_focus_denylist` is for the human on macOS.

mod common;

use std::time::Duration;

use traction_core::{AppCategory, FrameTrigger};
use traction_daemon::{
    Activity, Decision, DenyReason, FocusSnapshot, PRIVATE_WINDOW_PATTERNS, TitleRead, decide,
};

const GO: Activity = Activity {
    project_active: true,
    paused: false,
};

fn focus() -> traction_daemon::Focus {
    traction_daemon::Focus {
        token: "recorded:1".into(),
        display: "0".into(),
    }
}

fn text(t: &str) -> TitleRead {
    TitleRead::Text(t.to_owned())
}

fn denied(snapshot: FocusSnapshot) -> DenyReason {
    match decide(GO, Some(snapshot)) {
        Decision::Deny(reason) => reason,
        Decision::Allow(_) => panic!("a Frame was allowed"),
    }
}

fn allowed(snapshot: FocusSnapshot) -> bool {
    matches!(decide(GO, Some(snapshot)), Decision::Allow(_))
}

/// One recorded window per OS: `(label, snapshot builder)`. The identity
/// strings are what each OS really reports (bundle id, executable path,
/// `WM_CLASS`).
type Recorded = (&'static str, fn(TitleRead) -> FocusSnapshot);

fn browsers() -> Vec<Recorded> {
    vec![
        ("macOS Chrome", |t| {
            FocusSnapshot::macos("com.google.Chrome", focus(), t)
        }),
        ("macOS Safari", |t| {
            FocusSnapshot::macos("com.apple.Safari", focus(), t)
        }),
        ("macOS Firefox", |t| {
            FocusSnapshot::macos("org.mozilla.firefox", focus(), t)
        }),
        ("Windows Edge", |t| {
            FocusSnapshot::windows(
                r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
                focus(),
                t,
            )
        }),
        ("Windows Firefox", |t| {
            FocusSnapshot::windows(r"C:\Program Files\Mozilla Firefox\firefox.exe", focus(), t)
        }),
        ("X11 Chromium", |t| {
            FocusSnapshot::x11("chromium", "Chromium", focus(), t)
        }),
        ("X11 Firefox", |t| {
            FocusSnapshot::x11("Navigator", "firefox", focus(), t)
        }),
    ]
}

fn editors() -> Vec<Recorded> {
    vec![
        ("macOS VS Code", |t| {
            FocusSnapshot::macos("com.microsoft.VSCode", focus(), t)
        }),
        ("macOS RustRover", |t| {
            FocusSnapshot::macos("com.jetbrains.rustrover", focus(), t)
        }),
        ("macOS Zed", |t| {
            FocusSnapshot::macos("dev.zed.Zed", focus(), t)
        }),
        ("Windows VS Code", |t| {
            FocusSnapshot::windows(
                r"C:\Users\u\AppData\Local\Programs\Microsoft VS Code\Code.exe",
                focus(),
                t,
            )
        }),
        ("X11 Sublime", |t| {
            FocusSnapshot::x11("sublime_text", "Sublime_text", focus(), t)
        }),
        ("macOS iTerm", |t| {
            FocusSnapshot::macos("com.googlecode.iterm2", focus(), t)
        }),
        ("Windows Terminal", |t| {
            FocusSnapshot::windows(r"C:\Program Files\WindowsApps\wt.exe", focus(), t)
        }),
        ("X11 gnome-terminal", |t| {
            FocusSnapshot::x11("gnome-terminal-server", "Gnome-terminal", focus(), t)
        }),
    ]
}

#[test]
fn a_password_manager_is_refused_on_every_os_by_identity_alone() {
    let titles = [text("Vault"), text("main.rs"), TitleRead::Unreadable];
    for t in titles {
        for snapshot in [
            FocusSnapshot::macos("com.1password.1password", focus(), t.clone()),
            FocusSnapshot::macos("com.agilebits.onepassword7", focus(), t.clone()),
            FocusSnapshot::macos("com.bitwarden.desktop", focus(), t.clone()),
            FocusSnapshot::macos("org.keepassxc.keepassxc", focus(), t.clone()),
            FocusSnapshot::windows(
                r"C:\Program Files\1Password\app\8\1Password.exe",
                focus(),
                t.clone(),
            ),
            FocusSnapshot::windows(
                r"C:\Program Files\Bitwarden\Bitwarden.exe",
                focus(),
                t.clone(),
            ),
            FocusSnapshot::windows(
                r"C:\Program Files\KeePassXC\KeePassXC.exe",
                focus(),
                t.clone(),
            ),
            FocusSnapshot::x11("1password", "1Password", focus(), t.clone()),
            FocusSnapshot::x11("bitwarden", "Bitwarden", focus(), t.clone()),
            FocusSnapshot::x11("keepassxc", "KeePassXC", focus(), t.clone()),
        ] {
            assert_eq!(denied(snapshot), DenyReason::PasswordManager);
        }
    }
}

#[test]
fn every_private_mode_pattern_in_every_recorded_browser_takes_no_frame() {
    for (label, browser) in browsers() {
        for pattern in PRIVATE_WINDOW_PATTERNS {
            let title = format!("Rust docs{pattern} - Browser");
            assert_eq!(
                denied(browser(text(&title))),
                DenyReason::PrivateWindow,
                "{label}: {title}"
            );
        }
        // The same windows in normal mode are captured, except on macOS,
        // where a normal window cannot be told from a private one.
        if label.starts_with("macOS") {
            assert_eq!(
                denied(browser(text("Rust docs - Browser"))),
                DenyReason::PrivateStateUnknown,
                "{label}"
            );
        } else {
            assert!(allowed(browser(text("Rust docs - Browser"))), "{label}");
        }
    }
}

/// macOS window titles carry no private-mode marker: these are the titles
/// the real window list reported for private windows (Safari 26 private
/// window: `Start Page`; Comet incognito after navigating: the page title),
/// identical to normal windows. Every macOS browser window fails closed.
#[test]
fn a_macos_browser_window_is_never_captured_since_private_mode_is_unreadable() {
    for bundle_id in [
        "com.apple.Safari",
        "com.google.Chrome",
        "ai.perplexity.comet",
        "org.chromium.Chromium",
        "org.mozilla.firefox",
        "company.thebrowser.Browser",
    ] {
        for title in ["Start Page", "Dashboard | Hackatime", "Rust docs"] {
            let snapshot = FocusSnapshot::macos(bundle_id, focus(), text(title));
            assert_eq!(snapshot.category(), AppCategory::Browser, "{bundle_id}");
            assert_eq!(
                denied(snapshot),
                DenyReason::PrivateStateUnknown,
                "{bundle_id}: {title}"
            );
        }
    }
    // The same titles in a macOS editor or terminal are still captured.
    assert!(allowed(FocusSnapshot::macos(
        "com.microsoft.VSCode",
        focus(),
        text("Start Page")
    )));
}

#[test]
fn a_focused_env_file_in_any_recorded_editor_or_terminal_takes_no_frame() {
    for (label, app) in editors() {
        for title in [
            ".env - project - Visual Studio Code",
            "\u{25cf} .env.local \u{2014} project",
            "project \u{2013} .env",
            "prod.env - project",
            "nvim .env.production",
        ] {
            assert_eq!(
                denied(app(text(title))),
                DenyReason::EnvFile,
                "{label}: {title}"
            );
        }
        assert!(allowed(app(text("main.rs - project"))), "{label}");
    }
}

#[test]
fn an_unreadable_title_fails_closed_for_every_browser_editor_and_terminal() {
    for (label, app) in browsers().into_iter().chain(editors()) {
        assert_eq!(
            denied(app(TitleRead::Unreadable)),
            DenyReason::TitleUnreadable,
            "{label}"
        );
        assert_eq!(
            denied(app(text(""))),
            DenyReason::TitleUnreadable,
            "{label}"
        );
    }
}

#[test]
fn other_apps_are_never_captured_and_an_ai_desktop_app_is() {
    for snapshot in [
        FocusSnapshot::macos("com.spotify.client", focus(), text("Song")),
        FocusSnapshot::windows(r"C:\Windows\notepad.exe", focus(), text("Untitled")),
        FocusSnapshot::x11("mystery", "Mystery", focus(), text("main.rs")),
        FocusSnapshot::x11("mystery", "Mystery", focus(), TitleRead::Unreadable),
    ] {
        assert_eq!(denied(snapshot), DenyReason::CategoryNotCaptured);
    }
    let chat = FocusSnapshot::macos("com.anthropic.claudefordesktop", focus(), text("Claude"));
    assert_eq!(chat.category(), AppCategory::AiDesktop);
    assert!(allowed(chat));
}

#[test]
fn no_title_pattern_match_or_app_name_survives_the_decision() {
    // The decision is a closed enum or an opaque token: nothing the user was
    // looking at can be read back from it.
    let canary = "CANARY-secret-incognito-project";
    let snapshot = FocusSnapshot::macos(
        "com.google.Chrome",
        focus(),
        text(&format!("{canary} (Incognito)")),
    );
    let decision = decide(GO, Some(snapshot));
    let printed = format!("{decision:?}");
    assert_eq!(printed, "Deny(PrivateWindow)");
    assert!(!printed.contains(canary) && !printed.contains("Chrome"));
    // An allowed window (its canary must not itself match a private marker).
    let canary = "CANARY-secret-project";
    let allowed = decide(
        GO,
        Some(FocusSnapshot::windows(
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            focus(),
            text(&format!("{canary} - docs")),
        )),
    );
    assert!(matches!(allowed, Decision::Allow(_)));
    let printed = format!("{allowed:?}");
    assert!(
        !printed.contains(canary) && !printed.contains("Chrome") && !printed.contains("chrome"),
        "{printed}"
    );
}

#[test]
fn the_mixed_trigger_floor_holds_end_to_end() {
    use traction_daemon::{Engine, RateFloor, Readings, Schedule};
    let mut engine = Engine::new(
        Schedule::fixed(60_000),
        RateFloor::new(Duration::from_secs(20)),
    );
    let ide = || {
        Some(FocusSnapshot::macos(
            "com.microsoft.VSCode",
            focus(),
            text("main.rs"),
        ))
    };
    let mut attempts = Vec::new();
    // Every 2 s for 2 minutes, with a TURN_START and a TOOL_FAIL in each
    // 10 s: attempts must stay at least 20 s apart.
    for step in 0..60u64 {
        let now = 1_000 + step * 2_000;
        let event = match step % 5 {
            1 => Some(FrameTrigger::TurnStart),
            3 => Some(FrameTrigger::ToolFail),
            _ => None,
        };
        let attempt = engine.step(
            Readings {
                now_ms: now,
                nonce: None,
                event,
                activity: GO,
                snapshot: ide(),
            },
            &mut || [0; 32],
        );
        if attempt.is_some() {
            attempts.push(now);
        }
    }
    assert!(attempts.len() >= 5, "{attempts:?}");
    assert!(
        attempts.windows(2).all(|w| w[1] - w[0] >= 20_000),
        "{attempts:?}"
    );
}

/// For the human on macOS (deviation 3): focus a window of the kind named by
/// `TRACTION_EXPECT_DENY` (`password_manager`, `private`, `env`,
/// `unreadable`) within 10 s of starting, with Screen Recording granted to the
/// test runner, and the real macOS reading must refuse it.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs a human to focus a real window and Screen Recording"]
fn macos_real_focus_denylist() {
    let expect = std::env::var("TRACTION_EXPECT_DENY").expect("TRACTION_EXPECT_DENY");
    eprintln!("focus the {expect} window now...");
    std::thread::sleep(Duration::from_secs(10));
    let snapshot = traction_daemon::current_focus_snapshot();
    let reason = match decide(GO, snapshot) {
        Decision::Deny(reason) => reason,
        Decision::Allow(_) => panic!("the real {expect} window was allowed"),
    };
    // A macOS private window usually carries no title marker (Safari: `Start
    // Page`), so it is refused as a browser whose private state is unknown.
    let want: &[DenyReason] = match expect.as_str() {
        "password_manager" => &[DenyReason::PasswordManager],
        "private" => &[DenyReason::PrivateWindow, DenyReason::PrivateStateUnknown],
        "env" => &[DenyReason::EnvFile],
        "unreadable" => &[DenyReason::TitleUnreadable],
        other => panic!("unknown expectation {other}"),
    };
    assert!(want.contains(&reason), "{reason:?} is not one of {want:?}");
}

#[cfg(any(target_os = "linux", windows))]
mod gate3 {
    use std::path::Path;
    use std::time::Instant;

    use rusqlite::Connection;
    use traction_daemon::{DB_FILE, enable_visual_proof};

    use super::common::focus_window::{
        App, BROWSER, EDITOR, FocusedWindow, OTHER, PASSWORD_MANAGER, TERMINAL,
    };
    use super::common::{self, TestDaemon};
    use super::*;

    const BIN: &str = env!("CARGO_BIN_EXE_traction-daemon");

    fn now_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    }

    /// Frames captured in `[from_ms, to_ms]`. The child re-checks focus
    /// right after its grab and stamps `captured_at_ms` before that check,
    /// so a Frame stamped inside a case's interval passed its re-check while
    /// that case's denied window had focus: a real escape. A Frame of the
    /// unrelated window that briefly holds focus between two cases is
    /// stamped before the next case's interval starts and does not count.
    fn frames_between(dir: &Path, from_ms: u64, to_ms: u64) -> i64 {
        Connection::open(dir.join(DB_FILE))
            .and_then(|db| {
                db.query_row(
                    "SELECT count(*) FROM frame WHERE captured_at_ms BETWEEN ?1 AND ?2",
                    rusqlite::params![
                        i64::try_from(from_ms).unwrap(),
                        i64::try_from(to_ms).unwrap()
                    ],
                    |r| r.get(0),
                )
            })
            .unwrap_or(0)
    }

    /// When the run's latest Frame was stamped, relative to `from_ms`, for
    /// the control's failure message (a Frame stamped just before the
    /// control took focus tells a stuck `duplicate` from a capture that
    /// never ran).
    fn last_frame(dir: &Path, from_ms: u64) -> String {
        let latest: Option<i64> = Connection::open(dir.join(DB_FILE))
            .and_then(|db| db.query_row("SELECT max(captured_at_ms) FROM frame", [], |r| r.get(0)))
            .unwrap_or(None);
        match latest {
            None => "no Frame in the run".to_owned(),
            Some(at) => format!(
                "the latest Frame was stamped {} ms before the control took focus",
                i64::try_from(from_ms).unwrap() - at
            ),
        }
    }

    /// One real capture child on the current focus, chained like the
    /// daemon's own children: its status line and its dHash, if it reported
    /// one.
    fn direct_capture(dir: &Path, prev_dhash: Option<&str>) -> (String, Option<String>) {
        let Some(focus) = traction_daemon::current_focus() else {
            return ("no focus".to_owned(), None);
        };
        let out = std::process::Command::new(BIN)
            .args(["capture-frame", "--data-dir"])
            .arg(dir)
            .args(["--display", &focus.display])
            .args(["--prev-dhash", prev_dhash.unwrap_or("none")])
            .args(["--trigger", "scheduled", "--scheduled-at-ms", "none"])
            .args(["--nonce-id", "none", "--expect-focus", &focus.token])
            .output();
        match out {
            Ok(out) => {
                let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                let dhash = serde_json::from_str::<serde_json::Value>(&line)
                    .ok()
                    .and_then(|v| v.get("dhash")?.as_str().map(str::to_owned));
                (line, dhash)
            }
            Err(e) => (format!("not run: {e}"), None),
        }
    }

    /// Why the running daemon took no Frame of the control window, for its
    /// failure message: what the daemon itself reads (activity and pause from
    /// SQLite, failing closed when unreadable), what the policy decides on
    /// that, and two real children one capture interval apart, the second
    /// chained on the first's dHash as the daemon chains them (a static
    /// screen reports `duplicate`).
    fn control_diagnosis(dir: &Path, active_window: Duration) -> String {
        let activity = traction_daemon::read_activity(dir, now_ms(), active_window);
        let decision = decide(activity, traction_daemon::current_focus_snapshot());
        let (first, dhash) = direct_capture(dir, None);
        std::thread::sleep(Duration::from_millis(350));
        let (second, _) = direct_capture(dir, dhash.as_deref());
        format!(
            "the daemon reads {activity:?} and the policy decides {decision:?}; \
             a direct capture child now reports {first}, \
             and one 350 ms later chained on its dHash reports {second}"
        )
    }

    /// A turn start (`PROMPT_SUBMIT`) Harness event, as if a turn had just begun.
    fn turn_start(dir: &Path, n: u64) {
        let db = Connection::open(dir.join(DB_FILE)).unwrap();
        db.execute(
            "INSERT INTO traction_event
                 (event_id, schema_version, timestamp_ms, harness_id, session_id,
                  parent_orchestrator_id, event_type, end_reason, cwd, project_id, model_id,
                  network_class, attribution_source, prompt_char_len, repo_symbol_hits,
                  has_stacktrace, tool_name, exit_code, diff_lines_delta, mutation_kind)
             VALUES (?1, 1, ?2, 'claude-code', 's1', NULL, 'PROMPT_SUBMIT', NULL, '/code/alpha',
                     'dir:alpha', NULL, 'cloud_api', 'harness_hook', 10, 0, NULL, NULL, NULL, NULL, NULL)",
            rusqlite::params![
                format!("019a7c2e-8b4d-7000-9000-{n:012x}"),
                i64::try_from(now_ms()).unwrap()
            ],
        )
        .unwrap();
    }

    /// Focuses a real window of `app` titled `title`, checks that the policy
    /// refuses it for exactly `reason` (read from the real focused window),
    /// and that the running daemon takes no Frame while it has focus.
    /// Returns the case's focus interval, rechecked once the run settles.
    fn denied_case(
        dir: &Path,
        app: &App,
        title: Option<&str>,
        reason: DenyReason,
        n: u64,
    ) -> (u64, u64, String) {
        let _window = FocusedWindow::open(app, title);
        // From here the helper's own window holds focus (`open` waits for it).
        let from = now_ms();
        match decide(GO, traction_daemon::current_focus_snapshot()) {
            Decision::Deny(got) => assert_eq!(
                got, reason,
                "wrong refusal while {} had focus (title {title:?})",
                app.class
            ),
            Decision::Allow(_) => panic!(
                "the policy allowed {} (title {title:?}), expected {reason:?}",
                app.class
            ),
        }
        if reason == DenyReason::EnvFile {
            // The child must apply the same policy even when the caller
            // supplies the actual HWND or X11 window id of the denied tab.
            let (report, _) = direct_capture(dir, None);
            assert_eq!(report, r#"{"status":"focus_changed"}"#);
        }
        // Both the scheduled slots (every 300 ms) and a turn trigger fire.
        turn_start(dir, n);
        std::thread::sleep(Duration::from_millis(1_800));
        let to = now_ms();
        let what = format!("{} (title {title:?})", app.class);
        assert_eq!(
            frames_between(dir, from, to),
            0,
            "a Frame was taken while {what} had focus"
        );
        (from, to, what)
    }

    #[test]
    fn gate_3_real_denied_windows_take_zero_frames_and_an_allowed_one_takes_some() {
        if cfg!(target_os = "linux") && std::env::var_os("DISPLAY").is_none() {
            assert!(std::env::var_os("CI").is_none(), "CI runs under Xvfb");
            eprintln!("SKIPPED (no X display)");
            return;
        }
        let active_window = Duration::from_secs(100 * 365 * 86_400);
        let mut daemon = TestDaemon::start_with(|c| {
            common::live_frames(c);
            c.capture.program = Some(BIN.into());
            c.capture.interval_override = Some(Duration::from_millis(300));
            c.capture.min_gap = Duration::from_millis(1);
            c.capture.active_window = active_window;
        });
        let dir = daemon.data_dir().to_path_buf();
        enable_visual_proof(&dir).unwrap();
        {
            let db = Connection::open(dir.join(DB_FILE)).unwrap();
            common::chain::event(&db, 1, common::chain::ALPHA, now_ms());
        }
        let mut n = 100;
        let mut next = || {
            n += 1;
            n
        };

        let mut cases = Vec::new();
        // A password manager's identity, whatever its title.
        let pm = DenyReason::PasswordManager;
        cases.push(denied_case(
            &dir,
            &PASSWORD_MANAGER,
            Some("Vault"),
            pm,
            next(),
        ));
        cases.push(denied_case(
            &dir,
            &PASSWORD_MANAGER,
            Some("main.rs - project"),
            pm,
            next(),
        ));
        // A browser window titled with each private-mode pattern, and an
        // editor window too.
        for pattern in PRIVATE_WINDOW_PATTERNS {
            let title = format!("Rust docs{pattern} - Browser");
            let private = DenyReason::PrivateWindow;
            cases.push(denied_case(&dir, &BROWSER, Some(&title), private, next()));
            let title = format!("main.rs{pattern} - Editor");
            cases.push(denied_case(&dir, &EDITOR, Some(&title), private, next()));
        }
        // An editor (and a terminal) whose title holds `.env`.
        let env = DenyReason::EnvFile;
        let editor_env = ".env - project - Visual Studio Code";
        cases.push(denied_case(&dir, &EDITOR, Some(editor_env), env, next()));
        cases.push(denied_case(
            &dir,
            &EDITOR,
            Some("config.env.production - project"),
            env,
            next(),
        ));
        cases.push(denied_case(
            &dir,
            &TERMINAL,
            Some("nvim .env.local"),
            env,
            next(),
        ));
        // A title longer than the X11 read, with `.env` past the cut: X11
        // cannot see the end, so it refuses the title as unreadable; Windows
        // reads the whole title and finds the `.env`.
        let long = format!("{} .env", "a".repeat(1_100));
        let long_reason = if cfg!(target_os = "linux") {
            DenyReason::TitleUnreadable
        } else {
            DenyReason::EnvFile
        };
        cases.push(denied_case(&dir, &EDITOR, Some(&long), long_reason, next()));
        // A browser, editor and terminal window whose title cannot be read.
        let unreadable = DenyReason::TitleUnreadable;
        cases.push(denied_case(&dir, &BROWSER, None, unreadable, next()));
        cases.push(denied_case(&dir, &EDITOR, None, unreadable, next()));
        cases.push(denied_case(&dir, &TERMINAL, None, unreadable, next()));
        // An app that is not a dev tool.
        let other = DenyReason::CategoryNotCaptured;
        cases.push(denied_case(
            &dir,
            &OTHER,
            Some("main.rs - project"),
            other,
            next(),
        ));
        // Once every capture child has settled, recheck each interval: a
        // Frame recorded after its case returned is still caught.
        std::thread::sleep(Duration::from_secs(2));
        for (from, to, what) in &cases {
            assert_eq!(
                frames_between(&dir, *from, *to),
                0,
                "a Frame was taken while {what} had focus"
            );
        }

        // The control: an ordinary editor window is captured in this very run.
        let _editor = FocusedWindow::open(&EDITOR, Some("main.rs - project - Visual Studio Code"));
        let control_from = now_ms();
        // The policy itself allows it (read from the real focused window).
        assert!(
            matches!(
                decide(GO, traction_daemon::current_focus_snapshot()),
                Decision::Allow(_)
            ),
            "the policy refused the control editor window"
        );
        let deadline = Instant::now() + Duration::from_secs(60);
        while frames_between(&dir, control_from, u64::MAX >> 1) == 0 {
            assert!(
                Instant::now() < deadline,
                "the allowed window took no Frame; {}; {}",
                last_frame(&dir, control_from),
                control_diagnosis(&dir, active_window)
            );
            std::thread::sleep(Duration::from_millis(200));
        }
        // Revoke permission while a real capture child holds a staged file.
        // Cleanup must happen before the child's ten-second timeout.
        let vault = dir.join("vault");
        let stages = || {
            std::fs::read_dir(&vault)
                .unwrap()
                .map(Result::unwrap)
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".capture-stage-")
                })
                .map(|entry| entry.path())
                .collect::<Vec<_>>()
        };
        if cfg!(debug_assertions) {
            std::fs::write(dir.join("capture-hang.test"), b"").unwrap();
            common::poll_until(
                Duration::from_secs(10),
                "the child wrote its staged file",
                || {
                    stages()
                        .iter()
                        .any(|stage| {
                            std::fs::read_dir(stage.join("vault"))
                                .ok()
                                .is_some_and(|mut entries| entries.next().is_some())
                        })
                        .then_some(())
                },
            );
            traction_daemon::disable_visual_proof(&dir).unwrap();
            common::poll_until(
                Duration::from_secs(5),
                "revocation removed the staging directory",
                || stages().is_empty().then_some(()),
            );
        }
        daemon.shutdown();
        // No title, pattern or app name reached SQLite.
        let db = Connection::open(dir.join(DB_FILE)).unwrap();
        let mut stmt = db.prepare("SELECT * FROM frame").unwrap();
        let columns = stmt.column_count();
        let mut rows = stmt.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for i in 0..columns {
                let value: rusqlite::types::Value = row.get(i).unwrap();
                let text = format!("{value:?}").to_lowercase();
                for banned in [
                    "incognito",
                    "private",
                    "env",
                    "keepass",
                    "vault",
                    "visual studio",
                ] {
                    assert!(!text.contains(banned), "{banned} in a frame row: {text}");
                }
            }
        }
    }
}

/// The copied test binary runs this as the Windows helper window (see
/// `common::focus_window`); in a normal run it returns at once.
#[cfg(windows)]
#[test]
fn focus_window_helper() {
    common::focus_window::helper_main();
}

/// `visual-proof status|enable` on a host that cannot capture (a Wayland
/// session): `enable` reports `unsupported(wayland)`, stores nothing and
/// never tries the portal.
#[cfg(target_os = "linux")]
#[test]
fn on_wayland_enable_is_refused_without_trying_the_portal() {
    let dir = tempfile::tempdir().unwrap();
    let run = |action: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_traction-daemon"))
            .args(["visual-proof", action, "--data-dir"])
            .arg(dir.path())
            .env("DISPLAY", ":0")
            .env("WAYLAND_DISPLAY", "wayland-0")
            .output()
            .unwrap()
    };
    let enable = run("enable");
    assert_eq!(enable.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&enable.stdout).contains("unsupported(wayland)"));
    assert!(!dir.path().join("visual_proof.json").exists());
    assert!(!dir.path().join("vault").exists(), "no Vault key either");
    let status = run("status");
    assert_eq!(
        String::from_utf8_lossy(&status.stdout),
        "visual proof: unsupported(wayland)\n"
    );
}

/// `status` is `off` for a fresh data folder, and `on` once the flag is set
/// (through the library, which never prompts for any permission).
#[test]
fn status_reports_off_then_on() {
    let dir = tempfile::tempdir().unwrap();
    let status = || {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_traction-daemon"))
            .args(["visual-proof", "status", "--data-dir"])
            .arg(dir.path())
            .env("DISPLAY", ":0")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert_eq!(status(), "visual proof: off\n");
    traction_daemon::enable_visual_proof(dir.path()).unwrap();
    let after = status();
    // On macOS without Screen Recording granted the honest answer is
    // `permission_missing`; elsewhere (and on a granted Mac) it is `on`.
    assert!(
        after == "visual proof: on\n" || after == "visual proof: permission_missing\n",
        "{after}"
    );
}
