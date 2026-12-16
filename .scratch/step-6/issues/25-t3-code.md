# 25 — Count a T3-orchestrated session once

**What to build:** Count T3 Code work through its causally related child Harness in the canonical Project.

**Blocked by:** 24 — [Ingest a community Adapter event](24-community-ingest.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#web-privacy-and-expansion). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

**Verification record:** [T3 Code ancestry attribution](../../../docs/t3-attribution.md#ticket-25-evidence).

## Acceptance criteria

- [ ] Demonstrate a real T3-orchestrated supported child working in a linked Git worktree. Resolve parent-process ancestry and the canonical repo with existing hardened read-only Git plumbing. Route observations to one Project.
- [ ] Show duplicate parent/child observations produce one session's work and one set of time buckets. Cover the supported Claude, Codex and OpenCode child observations with realistic fixtures.
- [ ] Test that an independent same-repo session remains distinct, missing ancestry degrades conservatively, and a short-lived/reused PID cannot merge unrelated work.
- [ ] Prove the Adapter leaves T3 `statev2.sqlite` and Codex SQLite databases unopened, avoids index locks and persists only allowed metrics. Record real-host evidence and the platform cases exercised.
