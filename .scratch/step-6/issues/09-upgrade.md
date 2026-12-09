# 09 — Upgrade and recover a working installation

**What to build:** Upgrade a working packaged installation and recover automatically if the new daemon fails its startup check.

**Blocked by:** 08 — [Install and start on Windows](08-windows-install.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#distribution-and-lifecycle). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Verify the incoming release before stopping the installed daemon. Coordinate with the daemon's lock and writer, flush accepted events and avoid concurrent daemon or tray instances.
- [ ] Upgrade a prior version with real local history. Confirm SQLite integrity, signing identity, Pairing, Vault readability, exports, tail offsets, pause state and user-edited configuration survive.
- [ ] Exercise an interrupted upgrade and a new process failing its authenticated health check. Restore the last working compatible version and data, and allow the upgrade to be retried.
- [ ] Run the upgrade through shell, PowerShell and Homebrew ownership paths, including Windows executable replacement and existing installs without a receipt.
