# 10: [5b] Flamegraph pins and frame scrubber ui

**What to build:** The reviewer page renders ranked Anomaly Pins on first load and four synchronized tracks with a Frame Scrubber, all in plain static assets.

**Slice:** 5b

**Blocked by:** 09

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5b-2, user stories 5-10, 21, 24.

Acceptance criteria:
- [ ] Pins are listed first, ranked and expanded by default, present in the first-paint payload/markup without interaction; clicking a pin moves the shared cursor and zooms all tracks to its stretch.
- [ ] Four tracks on one axis and one cursor: Human/Agent/Unverified Autonomous (merged under the 60 s cap), Change Velocity with `project_commits` alignment, Friction Arcs with `TOOL_FAIL` overlay, Anomaly Pins; anything from Timeline Marks is drawn distinctly and labelled `unsigned`. Session Audit Strip rollups (window-switch rate, category share, cadence entropy, HID-injection ratio, `telemetry_tier`) sit beside the tracks.
- [ ] Frame Scrubber: clicking a timestamp shows the nearest verified Frame, or `REDACTED_BY_USER` / `EXPIRED` badge, or `frame_unverified`, with Harness IDs, change counts, `TOOL_FAIL` count (unsigned, labelled) and signed bucket numbers. No titles or paths exist to show.
- [ ] Series building and pin ordering are pure functions with unit tests (all OSes); keyboard navigable; no external loads.
- [ ] Server-rendered/first-paint payload test asserts the top pin is present (Linux).

**Files likely touched:** `crates/traction-server/assets/review/*`, `crates/traction-server/src/review/`, tests.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments
