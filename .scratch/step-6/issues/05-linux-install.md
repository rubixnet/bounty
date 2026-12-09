# 05 — Install and start on Linux

**What to build:** Install passive tracking from the Linux x64 shell one-liner under an ordinary user account.

**Blocked by:** 04 — [Sign releases when credentials are configured](04-platform-signing.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#distribution-and-lifecycle). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Verify the versioned archive before installing. Reuse user service and desktop autostart registration, start the daemon immediately and start/configure the Tray Helper where supported.
- [ ] Reuse the Claude and OpenCode installers for detected installations and discover Codex rollouts. Leave Pairing user-initiated and Visual Proof Mode off. A headless or reduced-tier environment can track.
- [ ] Record ownership of installed binaries, login entries and configuration fragments for later upgrade/uninstall. A second install creates no duplicate hooks, plugin registration or login items.
- [ ] Run the advertised command on an isolated Linux user profile, reach authenticated daemon health, and record cold-install elapsed time and download conditions against 15 seconds.
