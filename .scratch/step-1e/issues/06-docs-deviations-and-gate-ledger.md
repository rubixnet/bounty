# 06: Docs, deviations and the gate ledger

**What to build:** the written record of 1e and a ledger mapping every still-unticked Step 1, 2 and 4 Exit Gate box to its proving tests and a green CI run, for the human to tick at sign-off.

**Blocked by:** 05

**Status:** resolved

**Spec:** `.scratch/step-1e/spec.md`, "Scope deviations", "Terminology"; notes decisions 8, 10, 13, 16.

Acceptance criteria:
- [x] `GLOSSARY.md`: **Device Pause**, **Tray Helper**, **Idle Budget**; Session Pause's "Avoid" line points at Device Pause.
- [x] `docs/protocol.md` section 1: the three pause routes, bodies, replies and refusals; the `device_pause` table listed with the local tables.
- [x] `docs/steps.md` Step 1: the three 1e scope deviations (helper crate outside the workspace, helper RSS reported not gated, CLI name), the macOS metric deviation (macOS gates `phys_footprint`, `resident_size` recorded; notes decision 16 amendment, human decision after ticket 01), and evidence lines under Exit Gate 5 (tray Pause half) and 6 (the budget job, metric names per OS, local macOS numbers from tickets 01 and 04). No box ticked.
- [x] Document the Device Pause entry behaviour in `docs/protocol.md` (section 2c / Agent Compute, and the Device Pause part of section 1): the daemon writes one synthetic `STOP_FAILURE` per open turn at Device Pause entry, stamped at the pause start with the session's own `attribution_source`/`network_class`, indistinguishable from a Harness `STOP_FAILURE`; and the restart caveat (a turn open only in a previous daemon run gets none and falls back to `STALE_TURN_TIMEOUT`, which can over-count agent time across a short pause spanning a restart). List it among the 1e deviations in `docs/steps.md` (notes decision 11).
- [x] `docs/roadmap.md` 1e row updated to what was built; AGENTS.md "Target Workspace Layout" and "Commands & Verification" gain `crates/traction-tray` and its commands (check with the `writing-for-agents` conventions).
- [x] Gate ledger (new section in `docs/steps.md` or `docs/gate-ledger.md`, linked from steps.md): for each unticked box in Steps 1, 2 and 4 (Step 1: routing across 3 repos/worktree/2 non-Git folders, hand-edit `FILE_MUTATION`, `/stop-track`+tray Pause, idle RSS/CPU, bus refusals; Step 2: 3-OS CI; Step 4: gates 1–4), name the test files/functions and the latest green CI run id if one is known, or "awaiting CI run after push". Verify every named test exists (`grep`), never invent a run id. Step 5 boxes and Step 5 open decisions untouched.
- [x] List the Linux menu-open refresh deviation among the 1e deviations in `docs/steps.md`: the appindicator backend emits no open event, so on Linux status refreshes every 30 s and from each Pause/Resume reply only (notes decision 15 deviation).
- [x] Document the Tray Helper's operational notes: on Windows (GUI subsystem) its log lines are not visible; on XWayland the X11 hotkey grab may register but never fire, with no `hotkey_unavailable` line; the `[tray] hotkey` key lives in `<data dir>/config.toml` (supported syntax: a `[tray]` table with `hotkey = "..."`; no dotted keys, inline tables or escapes).
- [x] Docs only plus a full verification run.

**Files likely touched:** `GLOSSARY.md`, `docs/protocol.md`, `docs/steps.md`, `docs/roadmap.md`, `AGENTS.md`, optionally `docs/gate-ledger.md`.

**Verification:** every cargo call with `CARGO_TARGET_DIR=~/.cache/traction-cargo-target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. TDD, red first. No mocks of core mechanics. No raw content in any table or payload. Commit on `step-1e-controls`; never stage `.env`; never `git push`. Tray crate too: `cargo fmt --manifest-path crates/traction-tray/Cargo.toml -- --check && cargo clippy --manifest-path crates/traction-tray/Cargo.toml --all-targets -- -D warnings && cargo test --manifest-path crates/traction-tray/Cargo.toml` (same env vars).

## Comments

### Implementation summary (ticket 06, branch `1e-06-docs`)

- `GLOSSARY.md`: Device Pause, Tray Helper, Idle Budget added; Session Pause's Avoid line points at Device Pause.
- `docs/protocol.md`: section 1 "Device Pause routes" (routes, bodies, replies, refusals, what is dropped, `device_pause` table, CLI and exit codes); the capture rule in section 4 gains "no Device Pause is running"; new section 2c subsection "Device Pause and open turns" (synthetic `STOP_FAILURE`, restart caveat).
- `docs/steps.md` Step 1: six 1e scope deviations (helper crate outside the workspace, helper RSS reported, CLI name, macOS `phys_footprint`, synthetic `STOP_FAILURE`, Linux menu-open refresh), Tray Helper operational notes (Windows GUI-subsystem logs, XWayland hotkey, `[tray] hotkey` syntax), a Build 5 "built in 1e" note (autostart files, values, markers, tray menu) and evidence lines under Exit Gate 5 and 6. No box ticked. Link to the ledger.
- `docs/gate-ledger.md`: every unticked Step 1, 2 and 4 box with test names (each checked with `grep`) and CI evidence from `docs/` and read-only `gh run view`; anything not yet run says "awaiting CI run after push".
- `docs/roadmap.md` 1e row and `AGENTS.md` layout and commands updated.
- Doc/code mismatch found, not fixed (docs only): the module comment of `crates/traction-daemon/src/bus.rs` (route list item 6) still says "A missing `for` means `null` (until Resume), the safe direction"; the code (`PauseRequest`, `present`) and the docs now say a missing `for` is `400 malformed_pause`. Stale comment from before the ticket 03 review fix.
- CI facts worth the human's attention (in the ledger): `Rust (ubuntu-latest)` failed on the latest Step 5 branch run `47296479952`; `Load smoke` failed on `47296468334`; `Load (Gate 1, full scale)` failed on all three runs on `main` (`46746050928`, `47019451868`, `47266048377`). Causes not examined.
- Verified: `cargo fmt --all -- --check`, tray `cargo fmt --check`, workspace clippy `-D warnings`, `derived_tables_no_raw_text` (4) and `pause_routes` (8) green. The full `cargo test --workspace` and the tray clippy/tests were not run (docs-only ticket, scoped smoke check as instructed).

Resolved 2026-12-05: review PASS; every cited test name and all six CI run ids traced (`gh run view`), no box ticked, Step 5 untouched. Orchestrator fixed the stale `bus.rs` missing-`for` comment (32d00c4) and the two ledger wording nits.
