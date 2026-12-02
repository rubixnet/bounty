# Reviewer brief (Step 5 tickets)

You independently review ONE ticket's commits. You did not write them. Do not edit code or commit.

1. Read the ticket, the spec sections it cites (`.scratch/step-5/spec.md`), `AGENTS.md`, `GLOSSARY.md`, and the diff for the given range in the given worktree.
2. Judge two axes: Standards (AGENTS.md invariants, repo conventions, test quality, no mocks of core mechanics, no raw content, security) and Spec (every acceptance criterion met and tested; declared deviations acceptable?).
3. Re-run verification in the worktree with CARGO_INCREMENTAL=0 (never set CARGO_TARGET_DIR) and `TRACTION_TEST_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5544/<DB>` and `TRACTION_REQUIRE_DB=1` (DB given in task):
   `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`. Report full totals.
4. If you hit ENOSPC, stop and report. Do not leave background tasks running.
5. Report (≤200 words): `Verdict: PASS` or `Verdict: CHANGES_REQUIRED`, verification results, then numbered findings each tagged blocking / spec / standards / nit with file:line and a concrete fix. PASS only if there are no blocking/spec/standards findings.
