# 07 — Install and remove through Homebrew

**What to build:** Offer the same per-user setup to macOS users through Homebrew.

**Blocked by:** 06 — [Install and start on macOS](06-macos-install.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#distribution-and-lifecycle). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Install a version-pinned, checksum-verified package for both supported macOS architectures. Expose the same CLI entry points, detected Harness support, auto-start and authenticated health.
- [ ] Exercise the advertised Homebrew invocation with Homebrew already available, record cold package timing to health, and check the result against 15 seconds.
- [ ] Record ownership so Homebrew manages its own binaries and Traction manages its per-user additions. Demonstrate removal and reinstall on an isolated prefix with user data and unrelated Homebrew packages preserved.
