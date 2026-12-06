---
description: Implement every ticket in a spec's issues dir serially, with per-ticket verify, commit, independent review and fixup.
argument-hint: <issues-dir> <spec.md>
---

Act as a thin orchestrator. Issues dir and spec: `$ARGUMENTS`. Follow the `implement-spec` skill, with the overrides below. They win over that skill wherever the two disagree.

## Disk and concurrency rules (non-negotiable)

This machine has a small disk. A parallel run once filled it and every build failed with ENOSPC.

1. **Serial only.** Run exactly ONE subagent at a time: an implementer, a reviewer, a fixup or a merger. Never run two builds, test runs or reviews at once, even when the ticket frontier has several unblocked tickets.
2. **One shared target dir.** Never set `CARGO_TARGET_DIR`, and never create per-worktree or `target-*` build directories. Every build uses the shared target from `~/.cargo/config.toml`.
3. **No incremental cache.** Prefix every `cargo build`, `cargo clippy` and `cargo test` with `CARGO_INCREMENTAL=0`.
4. **Clean up as you go.** Remove each worktree (`git worktree remove <path>` and delete its branch) right after it merges into the integration branch.
5. **Drop leftover test databases.** The Postgres test harness creates a `traction_t_*` database per test and never drops it, at about 10 MB each and hundreds per run. Between tickets, drop them all (`psql -Atc "select datname from pg_database where datname like 'traction_t_%'"`, then `dropdb` each).
6. **Check disk.** Before each subagent, run `df -h` on the repo's volume. Below ~8 GB free, stop and ask the human.

## Per-ticket loop

For each ticket in frontier order (unblocked, `ready-for-agent`, lowest number first):

1. **Implement.** Start a fresh Sonnet implementer in its own worktree, based on the integration branch tip. It builds the ticket test-first (`tdd` skill), then runs these until they pass:
   - `cargo fmt --all -- --check`
   - `CARGO_INCREMENTAL=0 cargo clippy --workspace --all-targets -- -D warnings`
   - `CARGO_INCREMENTAL=0 cargo test --workspace`

   Database tests run against a real Postgres via `TRACTION_TEST_DATABASE_URL` and `TRACTION_REQUIRE_DB=1`. The implementer commits small scoped conventional commits.
2. **Review.** Start a fresh Sonnet reviewer, never the implementer, with the `code-review` skill on that ticket's commit range. It reruns the verification and reports PASS or CHANGES_REQUIRED, with findings tagged blocking, spec, standards or nit.
3. **Fix.** For any blocking, spec or standards finding, start a fresh fixup subagent in the same worktree, then review again. A ticket that fails verification twice stops the run and goes to the human.
4. **Merge.** Merge into the integration branch and run the verification there. Then remove the worktree.
5. **Close.** Close the ticket the way `docs/agents/issue-tracker.md` describes.

## Guardrails

- NEVER `git push`.
- NEVER weaken assertions, mock away real behaviour, `#[ignore]` a test, or skip failing tests.
- Stop and ask the human only for an unresolved product ambiguity, a ticket failing verification twice, or a manual step.
- Finish with one table: ticket, commit SHA(s), review status, and the exact `git log`/`git diff` commands to inspect each one.
