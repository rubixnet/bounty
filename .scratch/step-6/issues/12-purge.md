# 12 — Purge verified local data by consent

**What to build:** Let the owner explicitly erase verified local state and independently choose whether to erase exports.

**Blocked by:** 11 — [Preview and remove an installation](11-uninstall.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#distribution-and-lifecycle). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Preview `--purge-local` before binary removal, show the scope, and require explicit confirmation. Cancellation or absent confirmation preserves local data. Exports require a separate opt-in.
- [ ] After a clean shutdown and lock check, remove owned SQLite/WAL, Vault and key material, Pairing credentials and other proven state. Handle partial failure with a truthful result and a retryable path.
- [ ] Exercise custom data roots, unowned neighbors, changed files, symlinks and Windows junctions. Verify nothing outside proven owned targets or any Project folder is deleted.
- [ ] Use sentinel exports and a paired account to demonstrate default retention, explicit export removal and local-only effects.
