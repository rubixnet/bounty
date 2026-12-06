# 02: S2 Capture policy: permission flow, active-Project rule, denylist, triggers, Capture Nonce schedule, retention

**What to build:** This ticket decides when a Frame may be taken, and makes sure none is ever taken during sensitive focus. It covers:
- the opt-in permission flow;
- the active-Project and category rules;
- the fail-closed denylist (app identity plus in-memory title patterns);
- event triggers under one rate floor;
- the server-issued Capture Nonce and the exact shared schedule;
- Vault retention with pins and a disk cap.

It owns Gate 3. See spec "S2: Capture policy", "Testing seams" (row S2), "Policy constants" and Resolved Decisions Q4–Q6, Q9–Q11, Q14 and choice E.

**Blocked by:** 01

**Status:** done on this host (macOS); Gate 3 on Linux Xvfb and Windows is written but not yet run in CI (needs the human's CI run and sign-off)

Acceptance:

**Permission and platforms (Q6)**
- [x] `visual-proof enable` is the **only** code path that calls `CGRequestScreenCaptureAccess`. Install, startup and every other command never prompt. A test asserts there's exactly one call site.
- [x] `visual-proof status` reports `on | off | permission_missing | unsupported(wayland | macos_version)`.
- [x] Wayland never tries the portal.

**When a Frame is allowed (Q4)** — all of these must hold:
- [x] Visual Proof Mode is on.
- [x] A Project is active: a `FILE_MUTATION` or Harness event for a tracked Project within `CAPTURE_ACTIVE_WINDOW` (5 min, one documented constant).
- [x] The focused app's category is `ide`, `terminal`, `browser` or `ai_desktop`. `other` is never captured.
- [x] The denylist passes.
- [x] The session isn't paused (`/stop-track`, CLI pause).

**Denylist (Q5)**
- [x] Password managers are matched by app identity in the category table (1Password, Bitwarden, KeePass/KeePassXC, plus a documented list per OS).
- [x] Private/incognito windows and focused `.env` files are matched by title, in memory only, against a fixed, documented pattern set per browser and editor. The title is dropped right after the check.
- [x] **Fail closed:** if the title of a `browser`, `ide` or `terminal` window can't be read, no Frame is taken.
- [x] The check runs in the daemon before spawning. The child's `--expect-focus` re-check (01) closes the race.
- [x] No title, pattern match or app name is stored anywhere. Frame metadata stays closed-enum.

**Triggers and rate (Q10)**
- [x] Triggers: scheduled slots, `TURN_START`, `TOOL_FAIL`, and focus shifts that change category.
- [x] One shared floor, `CAPTURE_MIN_GAP` (20 s), across all triggers. dHash dedup applies to every trigger.

**Capture Nonce and schedule (Q9a, choice E)**
- [ ] The heartbeat reply gains an optional `capture_nonce { id, nonce (32 bytes hex), issued_at_ms }` (a `traction-core` sync wire type). The server rotates it daily per device and keeps every issued nonce in a new owner-only table, which `DELETE /v1/me` removes.
- [ ] One `traction-core` function, used by both daemon and server:
  `interval = 60_000 + (u64::from_be_bytes(HMAC-SHA256(key = nonce, msg = tₖ as u64 BE)[..8]) % 30_000)`, `tₖ₊₁ = tₖ + interval`, and `t₀` = the first 120 000 ms-aligned boundary strictly after receipt. It ships with shared test vectors.
- [x] Each scheduled Frame records `scheduled_at_ms = tₖ` and `nonce_id`. Skipped slots (inactive, denylisted, duplicate, failed child) still advance the schedule. A new nonce starts at its own `t₀`, and the old schedule stops there.
- [x] **Before the first nonce:** local jitter with the same reduction over CSPRNG bytes, `t₀` = the first boundary after enable, `nonce_id: null`.
- [x] **Offline:** the last nonce is used for up to `CAPTURE_NONCE_MAX_AGE` (7 days after `issued_at_ms`), then local jitter until a fresh one arrives.
- [x] The nonce is kept only in memory and an owner-only data file, and never appears in a bundle or log.

**Retention (Q11)**
- [x] A daily job, run by the writer, deletes Vault files older than `VAULT_RETENTION` (45 days) and sets `pixels_state = expired`.
- [x] It skips pinned Projects (`traction-daemon vault pin|unpin <project_id>`) and any Project with a pending submission.
- [x] It enforces `vault_max_bytes` (default 2 GB, config) oldest-first.
- [x] Frame Records are never deleted.

**Tests (spec "Testing seams" S2)**
- [ ] **Gate 3, Linux Xvfb and Windows, real windows**, each focused through a scheduled run with zero Frames asserted:
  - a window with a password-manager identity;
  - a browser window titled with each private-mode pattern;
  - an editor window whose title holds `.env`;
  - a `browser`/`ide`/`terminal` window whose title can't be read.
- [x] **macOS CI:** the same policy runs against recorded focus snapshots. `#[ignore] macos_real_focus_denylist` is for the human (deviation 3).
- [x] `other` is never captured. With no Project activity, there are no Frames. The 20 s floor holds across mixed triggers.
- [ ] Schedule vectors match between daemon and server. Skipped slots advance the schedule. The fallback before the first nonce is used. A nonce older than 7 days drops to local jitter.
- [x] Retention expires, honours pins and pending submissions, and the cap removes oldest-first, all on a real Vault.
- [x] A heartbeat against the local test server receives and persists a nonce.

**Docs**
- [x] `docs/protocol.md` §3: `capture_nonce` in the heartbeat reply. §4: the schedule formula, the fallbacks and the capture constants.
- [x] Write `docs/adr/0007-server-seeded-capture-schedule.md`: why the seed is checkable, and what it proves. A forked daemon also gets the nonce, but Frames are sealed and anchored within ~2 minutes of their scheduled time, so staged screens have to exist in real time.
- [x] Record the denylist patterns and identity lists in a comment below.

## Comments

### Implementation notes (S2 agent session)

**Not ticked, and why.** (1) "**Gate 3, Linux Xvfb and Windows, real windows**". (2) "The heartbeat reply gains ...": written and compiled, but its server half needs Postgres (Linux CI). (3) "One `traction-core` function, used by both daemon and server" and (4) "Schedule vectors match between daemon and server": the function and its vectors are in core and the daemon uses them (tested here), but the server only starts calling it in S3's schedule check.

Detail on (1) and (2). The tests are written (`crates/traction-daemon/tests/capture_policy.rs`, module `gate3`, helper `tests/common/focus_window.rs`) but this host is macOS: they compile only under `cfg(linux)`/`cfg(windows)` and have not been run or even type-checked here (no cross toolchain for the native deps). They need the Linux and Windows CI runs. The server-side nonce test (`crates/traction-server/tests/postgres_anchors.rs`, `the_heartbeat_reply_carries_a_capture_nonce_that_rotates_and_goes_with_the_account`) needs Postgres and was only compiled here, so the server half of the nonce item (daily rotation, every nonce kept, `DELETE /v1/me`) is proven on Linux CI only; the daemon half (receive, persist owner-only, never in a bundle) ran here against the local test server. "Schedule vectors match between daemon and server": the daemon and the `traction-core` vectors are tested here; the server's own use of the function is S3's schedule check (spec S3), so no server code calls it yet.

**Decisions made in this ticket**
- Turn start is the stored `PROMPT_SUBMIT` event (`docs/goal.md`'s `TURN_START`; there is no `TURN_START` event type). Triggers are read by polling the event table (read-only), ignoring events stamped more than 10 s before they are seen (`TRIGGER_FRESHNESS`).
- Paused: any session with an open `session_pause` span, however old (review fix: the 5-minute activity limit let a paused session's capture resume once it went quiet). An unreadable database counts as inactive and paused. There is no separate "CLI pause" in the daemon today; `/stop-track` is the only pause state.
- A Frame belongs to a Project by a Work Bucket or stored event in its 2-minute window (the `frame` table has no project column). Pins and pending-submission markers are data files (`vault_pins.json`, `pending-submissions/`), because `vault pin` and `submit` are separate CLI processes that must not write SQLite beside the single writer. The cap never removes a pinned or pending Project's Frames.
- macOS window titles come from `CGWindowListCopyWindowInfo`, which hides other apps' names without Screen Recording, so a Mac without it takes no browser/IDE/terminal Frames (fail closed; it takes none at all without the permission anyway). Not exercised against a real window here (`macos_real_focus_denylist` is the human's run).
- Added `objc2-core-foundation` features `CFArray`, `CFDictionary`, `CFNumber`, `CFString` (no new crates).
- The capture thread now polls once a second while Visual Proof Mode is on (a read-only SQLite open plus one focus reading); it stays at 5 s and does nothing while off.

**Denylist, as implemented** (also in `docs/protocol.md` section 4)

Password-manager identities (case-insensitive):
- macOS bundle-ID prefixes: `com.1password.`, `com.agilebits.`, `com.bitwarden.`, `org.keepassxc.`, `org.keepassx.`, `com.keepassium.`, `com.hicknhacksoftware.macpass`, `com.dashlane.`, `com.lastpass.`, `me.proton.pass`, `com.apple.passwords`, `com.callpod.`, `com.enpass.`, `com.nordsec.nordpass`, `com.roboform.`
- Windows executables: `1password.exe`, `bitwarden.exe`, `keepass.exe`, `keepassxc.exe`, `dashlane.exe`, `lastpass.exe`, `protonpass.exe`, `proton pass.exe`, `keeper.exe`, `enpass.exe`, `nordpass.exe`, `roboform.exe`
- X11 `WM_CLASS` (either string): `1password`, `bitwarden`, `keepassxc`, `keepass2`, `keepassx`, `dashlane`, `enpass`, `proton-pass`, `protonpass`, `nordpass`, `keeper`, `seahorse`, `org.gnome.seahorse.application`, `kwalletmanager5`

Private-window title substrings (lowercase, applied to every `browser` and `ide` window): `incognito` (Chrome, Chromium, Arc, Opera), `inprivate` (Edge), `private browsing` (Firefox, Safari), `(private)`, `[private]`, `private window`, ` - private`, ` — private` (Brave, Vivaldi, Opera, Safari), `tor browser`. This is the union of what each browser is known to put in its window title; the exact titles of the newest browser versions were not re-verified against real browsers (the set is the constant `PRIVATE_WINDOW_PATTERNS`, and over-matching only means fewer Frames). On macOS titles never mark private mode (verified 2026-12-01 against a real Safari private window, `Start Page`, and a Comet incognito window, the page title), so every macOS browser window is refused as `PrivateStateUnknown`.

`.env` tokens in any title (split at every non-file-name character): `.env` at the start or after a character, followed by the end, `.`, `-` or `_`, or `.envrc`. `.envelope`, `.environment.ts`, `envoy.yaml` do not match.

X11 titles over 1024 bytes (`bytes_after > 0`), invalid UTF-8, or a `_NET_WM_NAME` of the wrong type are `TitleUnreadable` (fail closed). Gate 3 now asserts the exact `DenyReason` of each real window (through `current_focus_snapshot()` + `decide`), adds editor private-window, `config.env.production` and a 1 100-byte title case. `vault_pins.json` and `pending-submissions/` are written via `fsutil::write_atomically` (same-folder temp file, `sync_all`, rename).
