# 08: [5b] Triage colour rename and reviewer session

**What to build:** A reviewer signs in at `/review/` and gets a gated, cookie-scoped session; the engine colour enum is renamed so Verdict means only the human decision.

**Slice:** 5b

**Blocked by:** 07

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5b-1 (UI and gate bullets), 5b-3 naming bullet, Open question 5, user stories 21.

Acceptance criteria:
- [ ] Mechanical rename of `decision::Verdict` (Green/Yellow/Red) to `TriageColour` across code, tests and API; no behaviour change; GLOSSARY sharpens Triage ('Avoid: Verdict') and adds Verdict.
- [ ] Static assets (HTML/JS/CSS) are served by `traction-server` under `/review/` with no build step, no npm packages, no external URL or CDN/font loads and no `eval`-style loads (asset test on all OSes).
- [ ] Sign-in via the existing `AuthProvider` (dev provider; OIDC in prod) yields an `HttpOnly`, `SameSite=Strict` cookie scoped to `/review` and `/v1/review`, backed by a hashed server-side session with `[review]` lifetime (8 h default). `traction_session` (`Path=/auth`) is untouched.
- [ ] A session-based viewer extractor sits beside the device-token `viewer()`; only listed `reviewer`/`admin` `sub`s get a session. Non-reviewer -> `403`, anonymous -> `401`, device bearer token cannot use the UI (Postgres tests).
- [ ] State-changing review routes require the double-submit CSRF check and reject foreign `Origin` (test with a stub route or the verdict route stub).

**Files likely touched:** `crates/traction-server/src/` (decision rename, review module, auth, static assets under e.g. `crates/traction-server/assets/review/`, config `[review]`), tests, `GLOSSARY.md`.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments
