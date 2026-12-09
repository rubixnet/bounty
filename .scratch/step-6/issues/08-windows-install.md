# 08 — Install and start on Windows

**What to build:** Install from the Windows x64 PowerShell one-liner under a standard user.

**Blocked by:** 07 — [Install and remove through Homebrew](07-homebrew.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#distribution-and-lifecycle). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Verify the downloaded versioned package before running it. Register per-user HKCU login items, start the daemon, and use the existing Windows token environment setup and detected Harness integrations.
- [ ] Demonstrate an authenticated health response, functioning Tray Helper where supported, and Codex discovery through its rollout tailer. Preserve user registry values and shared configuration on rerun.
- [ ] Record precisely which binaries, registry values, profile fragments and config entries Traction installed. Test paths containing spaces on an ordinary user profile.
- [ ] Record cold-download conditions and time from PowerShell invocation to authenticated daemon health against 15 seconds.
