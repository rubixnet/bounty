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
- Done. Rename: `decision::Verdict` is now `TriageColour`; the `Triage.verdict` field is `colour` and migration `0010_triage_colour.sql` renames `triage_decisions.verdict` to `colour` (no behaviour change; the `"pins", "verdict"` canary word list keeps the old word on purpose). GLOSSARY: Triage points to `TriageColour`, new term **Verdict** (the human decision).
- Reviewer session (`crates/traction-server/src/review.rs`, `[review] session_lifetime_hours`, default 8): sign-in is `GET /auth/review` through the existing `AuthProvider` (dev provider logs in directly; OIDC redirects out and `pairing::callback` returns to `/auth/review` when the pending login's `pair` is the marker `review`). Listed `reviewer`/`admin` `sub`s get a session row in `review_sessions` (SHA-256 of the cookie value only, cascade on user delete); others get 403 and no session. Cookies `traction_review` (HttpOnly) and `traction_review_csrf` (readable, double-submit), both `SameSite=Strict`, each set once for `Path=/review` and once for `Path=/v1/review` (a cookie has one Path). `traction_session` (`Path=/auth`) is untouched. `session_viewer` (401 anon, 403 role removed, device bearer tokens ignored) and `write_viewer` (adds foreign-`Origin` refusal and the `X-CSRF-Token` header check) sit beside `views::viewer`; the stub state-changing route is `POST /v1/review/logout`, and `GET /v1/review/me` proves the gate.
- Open question 5 (decision recorded): the sign-in entry is `/auth/review`, not a page under `/review/`, because the provider's own cookie is `Path=/auth` and must reach the callback. `/review/` is a public static shell (no data) with a Sign in link; all data routes are gated.
- Static UI: `crates/traction-server/assets/review/` (`index.html`, `app.js`, `style.css`), embedded with `include_str!`, served with a strict CSP (`default-src 'none'`, self-only script/style/connect), `nosniff`, `no-referrer`, `no-store`. `tests/review_assets.rs` (no database, all OSes) serves them and scans for external URLs, CDN, `eval`-style loads, inline scripts and npm files. Postgres tests: `tests/postgres_review.rs`.
- Not covered by an automated test: the OIDC redirect hop back to `/auth/review` (the marker branch in `pairing::callback`); the dev-provider path and the callback code are each covered, the join is a two-line branch.
