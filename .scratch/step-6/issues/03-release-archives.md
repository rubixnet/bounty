# 03 — Package the CLI and Tray Helper

**What to build:** Make a versioned end-user archive usable directly from an unpacked release on each advertised architecture.

**Blocked by:** 02 — [Bound the post-Anchor tail](02-unanchored-tail.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#distribution-and-lifecycle). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Build macOS arm64 and x86_64, Linux x86_64, and Windows x64 artifacts containing the public `traction` CLI, compatible daemon entry point and separate Tray Helper. Keep server distribution available separately.
- [ ] Generate a checksum manifest for the exact release bytes, bind it to the release identity and document verification. A changed archive fails verification before installation.
- [ ] With platform signing secrets absent, CI still builds and verifies artifacts. Report soft build provenance accurately when its separate CI seed is absent.
- [ ] On each release target demonstrate an unpacked CLI talking to its packaged daemon. Record OS, architecture, version and matching source revision. Schedule Cargo invocations serially.
