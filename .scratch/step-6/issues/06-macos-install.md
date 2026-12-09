# 06 — Install and start on macOS

**What to build:** Install passive tracking through the macOS shell command on Apple Silicon and Intel.

**Blocked by:** 05 — [Install and start on Linux](05-linux-install.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#distribution-and-lifecycle). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Select and verify the matching archive. Reuse the per-user LaunchAgents and Harness setup, with immediate authenticated daemon health and the Tray Helper available on supported desktops.
- [ ] Verify install and rerun from an isolated home on each advertised architecture. Preserve existing shell/Harness entries, record Traction ownership, and avoid Screen Recording prompts on passive install.
- [ ] Capture cold-install timing to authenticated health against the 15-second target, architecture, signing state, cache and download conditions. Describe any platform prompts truthfully.
