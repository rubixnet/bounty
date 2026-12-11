# 26 — Verify the release lifecycle and corresponding source

**What to build:** Prove a release candidate can be installed, diagnosed, upgraded, removed and traced to its corresponding source.

**Blocked by:** 25 — [Count a T3-orchestrated session once](25-t3-code.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#testing-decisions). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Run advertised shell, Homebrew and PowerShell paths from published-equivalent archive bytes on all release targets. Use the prior release or an explicitly identified prior-version fixture for upgrade. Verify fresh install, idempotent reinstall, upgrade/rollback, doctor, uninstall and retained-data reinstall.
- [ ] Report cold-install timings against 15 seconds to authenticated health, signing/provenance state, verified archive hashes and revision. Run the workspace, Tray Helper with a built daemon, plugin and Idle Budget checks on the required platforms. Publish daemon and tray measurements separately.
- [ ] Make the AGPLv3 license, notices and exact corresponding source with build/install scripts available with distributed artifacts and through the running service. Check source/archive links and review the licensing of bundled dependencies and assets.
- [ ] Require CI to typecheck, lint the design seam and production-build `apps/web/` with `output: "standalone"`. Start that artifact beside Axum on one host. Through the public origin, verify Next.js pages and assets, Axum auth, API and reviewer routing, local-issuer sign-in in test mode, authenticated SSE and mixed-visibility profile/SVG responses. Verify production rejects the test issuer.
- [ ] Produce revision-addressable CI artifacts and fail for a missing target or required proof. Keep Cargo invocations serial. Make the checks rerunnable on the final release revision after the remaining evidence tools land.
