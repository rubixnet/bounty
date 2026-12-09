# 10 — Diagnose a local installation

**What to build:** Explain a machine's local tracking health in shareable human and JSON reports.

**Blocked by:** 09 — [Upgrade and recover a working installation](09-upgrade.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#distribution-and-lifecycle). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Check authenticated daemon/bus, auto-start, configured Tray Helper, Claude hooks, OpenCode plugin, Codex and fallback tailers, capture capability, Pairing and local sync. Bound waits when components are stopped.
- [ ] Use the same stable reason codes, statuses and repair guidance in text and `--json`. Exit 0 for healthy/informational, 1 for actionable failure, 2 for bad invocation.
- [ ] Test a healthy unpaired Codex-only laptop with visual proof off, a supported reduced tier, and broken token, missing configured hook, stopped daemon and conflicting login entries.
- [ ] Exercise fresh and populated profiles offline. Assert no files/keys are created, fixes applied, prompts raised, or events recorded by diagnostics. Token, username, path and activity sentinels never reach either output.
