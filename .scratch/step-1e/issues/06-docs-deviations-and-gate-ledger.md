# 06: Docs, deviations and the gate ledger

**What to build:** the written record of 1e and a ledger mapping every still-unticked Step 1, 2 and 4 Exit Gate box to its proving tests and a green CI run, for the human to tick at sign-off.

**Blocked by:** 05

**Status:** ready-for-agent

**Spec:** `.scratch/step-1e/spec.md`, "Scope deviations", "Terminology"; notes decisions 8, 10, 13, 16.

Acceptance criteria:
- [ ] `GLOSSARY.md`: **Device Pause**, **Tray Helper**, **Idle Budget**; Session Pause's "Avoid" line points at Device Pause.
- [ ] `docs/protocol.md` section 1: the three pause routes, bodies, replies and refusals; the `device_pause` table listed with the local tables.
- [ ] `docs/steps.md` Step 1: the three 1e scope deviations (helper crate outside the workspace, helper RSS reported not gated, CLI name), the macOS metric deviation (macOS gates `phys_footprint`, `resident_size` recorded; notes decision 16 amendment, human decision after ticket 01), and evidence lines under Exit Gate 5 (tray Pause half) and 6 (the budget job, metric names per OS, local macOS numbers from tickets 01 and 04). No box ticked.
- [ ] Document the Device Pause entry behaviour in `docs/protocol.md` (section 2c / Agent Compute, and the Device Pause part of section 1): the daemon writes one synthetic `STOP_FAILURE` per open turn at Device Pause entry, stamped at the pause start with the session's own `attribution_source`/`network_class`, indistinguishable from a Harness `STOP_FAILURE`; and the restart caveat (a turn open only in a previous daemon run gets none and falls back to `STALE_TURN_TIMEOUT`, which can over-count agent time across a short pause spanning a restart). List it among the 1e deviations in `docs/steps.md` (notes decision 11).
- [ ] `docs/roadmap.md` 1e row updated to what was built; AGENTS.md "Target Workspace Layout" and "Commands & Verification" gain `crates/traction-tray` and its commands (check with the `writing-for-agents` conventions).
- [ ] Gate ledger (new section in `docs/steps.md` or `docs/gate-ledger.md`, linked from steps.md): for each unticked box in Steps 1, 2 and 4 (Step 1: routing across 3 repos/worktree/2 non-Git folders, hand-edit `FILE_MUTATION`, `/stop-track`+tray Pause, idle RSS/CPU, bus refusals; Step 2: 3-OS CI; Step 4: gates 1–4), name the test files/functions and the latest green CI run id if one is known, or "awaiting CI run after push". Verify every named test exists (`grep`), never invent a run id. Step 5 boxes and Step 5 open decisions untouched.
- [ ] List the Linux menu-open refresh deviation among the 1e deviations in `docs/steps.md`: the appindicator backend emits no open event, so on Linux status refreshes every 30 s and from each Pause/Resume reply only (notes decision 15 deviation).
- [ ] Document the Tray Helper's operational notes: on Windows (GUI subsystem) its log lines are not visible; on XWayland the X11 hotkey grab may register but never fire, with no `hotkey_unavailable` line; the `[tray] hotkey` key lives in `<data dir>/config.toml` (supported syntax: a `[tray]` table with `hotkey = "..."`; no dotted keys, inline tables or escapes).
- [ ] Docs only plus a full verification run.

**Files likely touched:** `GLOSSARY.md`, `docs/protocol.md`, `docs/steps.md`, `docs/roadmap.md`, `AGENTS.md`, optionally `docs/gate-ledger.md`.

**Verification:** every cargo call with `CARGO_TARGET_DIR=~/.cache/traction-cargo-target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. TDD, red first. No mocks of core mechanics. No raw content in any table or payload. Commit on `step-1e-controls`; never stage `.env`; never `git push`. Tray crate too: `cargo fmt --manifest-path crates/traction-tray/Cargo.toml -- --check && cargo clippy --manifest-path crates/traction-tray/Cargo.toml --all-targets -- -D warnings && cargo test --manifest-path crates/traction-tray/Cargo.toml` (same env vars).

## Comments
