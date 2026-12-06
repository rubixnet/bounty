# 18: [5c] Attack 1 scripted opencode loop

**What to build:** Attack 1 (a real OpenCode prompt loop with no human input) is detected through Unverified Autonomous Time, no Credited Time, Zero-Change Stretches and pins.

**Slice:** 5c

**Blocked by:** 10, step-1d

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5c table row 1, 5c intro, 5b-5 (live variant Project B').

Acceptance criteria:
- [ ] **Do not start until Step 1d (OpenCode plugin) is on the branch;** flip Status to `ready-for-agent` then.
- [ ] A real OpenCode instance driven by a script feeding prompts in a loop, hours compressed through the daemon's injectable clock; no human input.
- [ ] Assert Unverified Autonomous Time, Human Active Time ~0 or no Credited Time, a Zero-Change Stretch Yellow, and the pins in the first-load list.
- [ ] Optionally repeat the walkthrough fixture with the live loop as Project B' (human confirmation).

**Files likely touched:** `crates/traction-server/tests/redteam_attack1.rs`, `crates/traction-daemon/tests/`; `packages/opencode-plugin` checks `pnpm test && pnpm typecheck`.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments

Implementer note (Step 5c, ticket 18). Built `crates/traction-daemon/tests/redteam_attack1.rs` (daemon half, any OS with `opencode`), `crates/traction-server/tests/redteam_attack1.rs` (live stack, Linux CI, Postgres) and the shared `crates/traction-daemon/tests/common/opencode_loop.rs` (included by the server test via `#[path]`). A REAL `opencode` 1.19.6 runs `opencode run` in a script loop in a temp sandbox (own HOME/XDG/`OPENCODE_DB`), with the plugin installed by `OpenCodeInstall::run` (the installer's own code) and a local OpenAI-compatible test LLM streaming a tool call (`bash ls` / `read`) then a closing text. No human input, HID, edits or commits. Asserted: Human Active Time 0, Credited Time 0, Agent Compute with Unverified Autonomous Time (`idle_autonomous_sec`, at least a third), reason `zero_change_stretch`, Yellow, the `zero_change_stretch` pin first on the first-paint list (then `self_built`), no Red pin, no `synthetic_hid`; the prompt canary is absent from the device folder (SQLite/WAL), every server table (as JSON), the review page and the view payload.

Deviations:
- **Time compression**: the daemon has no clock seam (events are stamped on receipt) and a real turn lasts seconds. The real loop's recorded events are the template and are copied at one turn per 3 minutes for 4 h (`compress_loop`), the finalizer's clock being an argument, as in the other attacks. `traction_event` is append-only, so the real rows stay at wall-clock "now", beyond the sealed range. The one invented quantity is turn duration, scaled to 150 s: a prompt keeps work verified for 90 s (`unverified_after_sec`), so Unverified Autonomous Time needs turns that outlive it.
- Presence Minutes are seeded idle (nobody there), as for Project B; the real sensor cannot be told to stay idle on a dev machine.
- OpenCode's first start with a plugin folder installs `@opencode-ai/plugin` from the npm registry into the config folder (10 to 60+ s depending on the network; an unreachable registry hangs it). The test is therefore not offline-hermetic: the cold start gets a 300 s limit, later runs 60 s, a hung run is killed and retried (3 attempts), and only complete turns are used as templates. Needs npm registry access in CI (it has it).
- The plugin runs with its test-only `TRACTION_HOOK_TIMEOUT_MS=2000` (production 15 ms is flaky on loaded runners).
- `review_fixtures::sync_project` was split to expose `seal_and_sync` (no behaviour change).
- No `opencode`: `SKIPPED (attack 1 scripted opencode loop): reason=<code>`; `TRACTION_REQUIRE_OPENCODE=1` makes that a failure. CI: the Linux Rust job and the Postgres job install `opencode-ai@1.19.6` via npm and set it; macOS/Windows report the skip in the job summary.
- Optional Project B' walkthrough repeat: skipped (not trivial; needs a timed human confirmation).
