# 18: [5c] Attack 1 scripted opencode loop

**What to build:** Attack 1 (a real OpenCode prompt loop with no human input) is detected through Unverified Autonomous Time, no Credited Time, Zero-Change Stretches and pins.

**Slice:** 5c

**Blocked by:** 10, step-1d

**Status:** needs-info

**Spec:** `.scratch/step-5/spec.md`, 5c table row 1, 5c intro, 5b-5 (live variant Project B').

Acceptance criteria:
- [ ] **Do not start until Step 1d (OpenCode plugin) is on the branch;** flip Status to `ready-for-agent` then.
- [ ] A real OpenCode instance driven by a script feeding prompts in a loop, hours compressed through the daemon's injectable clock; no human input.
- [ ] Assert Unverified Autonomous Time, Human Active Time ~0 or no Credited Time, a Zero-Change Stretch Yellow, and the pins in the first-load list.
- [ ] Optionally repeat the walkthrough fixture with the live loop as Project B' (human confirmation).

**Files likely touched:** `crates/traction-server/tests/redteam_attack1.rs`, `crates/traction-daemon/tests/`; `packages/opencode-plugin` checks `pnpm test && pnpm typecheck`.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments
