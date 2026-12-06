# Implementer brief (Step 5 tickets)

You implement ONE ticket in your own git worktree. You are the only agent building right now.

1. Setup: if HEAD is not the integration branch tip `step-5-review-and-redteam`, run `git reset --hard step-5-review-and-redteam` before any change (unless told to keep existing work).
2. Read first: the ticket file, `.scratch/step-5/spec.md` (sections the ticket cites), `.scratch/step-5/notes.md` if present, `AGENTS.md`, `GLOSSARY.md`, relevant `docs/adr/`. Use glossary terms in code and tests.
3. Build test-first with the `tdd` skill: write a failing test, see it fail, then implement. Realistic fixtures; no mocks of core mechanics (only external services like GitHub/Jev/Airtable may be local test HTTP servers). Never record raw content. Never `#[ignore]`, weaken or skip tests.
4. Build dir: NEVER set CARGO_TARGET_DIR or create any target-* dir; use the shared target from ~/.cargo/config.toml. ALWAYS prefix every cargo clippy/test/build with CARGO_INCREMENTAL=0.
5. Verification (all must pass):
   - `cargo fmt --all -- --check`
   - `CARGO_INCREMENTAL=0 cargo clippy --workspace --all-targets -- -D warnings`
   - `TRACTION_TEST_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5544/<DB> TRACTION_REQUIRE_DB=1 CARGO_INCREMENTAL=0 cargo test --workspace` (DB name given in the task). Postgres tests must actually run, not skip. Report the FULL workspace totals.
6. Commit small scoped conventional commits (`feat(step-5b): ...`), ending with the trailer from your system reminder. Append a short `## Comments` note to the ticket (what was built, deviations). Do not change the `Status:` line. Never push.
7. If you hit ENOSPC, stop immediately and report. Do not leave background tasks running.
8. Report (≤150 words): branch, worktree, commit SHAs, verification result with test counts, what changed, deviations, open issues.
