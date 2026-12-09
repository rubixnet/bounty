# 04 — Sign releases when credentials are configured

**What to build:** Let a maintainer enable native release signing independently on macOS and Windows.

**Blocked by:** 03 — [Package the CLI and Tray Helper](03-release-archives.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#distribution-and-lifecycle). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] With no credentials for a platform, produce its checksum-verified archive and label the actual signing state. Checksums cover the final distributed bytes in every branch.
- [ ] With configured credentials, use Developer ID signing and notarization on macOS and Authenticode signing on Windows. Verify the shipped executables/package using platform verification and check the macOS notarization result.
- [ ] Partially configured credentials, failed signing, failed notarization or failed verification stop the affected release. Exercise absent, partial and failure paths without production credentials. Record a native verification result when real signing is enabled.
- [ ] Publish an operator checklist with the exact workflow secret names, formats, where to obtain/configure them, permissions, activation and verification steps. Keep private values out of logs and distinguish the existing device build statement from native signatures.
