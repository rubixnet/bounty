# 11 — Preview and remove an installation

**What to build:** Remove tracking integrations and owned software without losing work or undoing later user edits.

**Blocked by:** 10 — [Diagnose a local installation](10-doctor.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#distribution-and-lifecycle). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Preview removal with `traction uninstall --dry-run` without stopping processes or changing state. Default execution stops and flushes the correct daemon, quiesces the Tray Helper, and disables the owned login items.
- [ ] Remove owned daemon/CLI/tray artifacts through the right package owner. Remove only provably owned hooks, commands, plugin entries and shell/registry fragments. Report ambiguous or modified legacy entries for the user.
- [ ] Exercise mixed user/Traction settings, edits after installation, package-managed files, custom locations, an incomplete previous uninstall and an idempotent repeat where the command is available.
- [ ] Verify SQLite/WAL, Vault, device identity, Pairing and exports survive. A reinstall resumes the original identity and history. The server account and device enrollment suffer no remote mutation.
