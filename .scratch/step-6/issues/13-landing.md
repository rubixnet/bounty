# 13 — Serve the install landing page through the design seam

**What to build:** Serve an OS-aware install page from the Next.js 16+ / React 19 App Router in `apps/web/` with TypeScript, Tailwind CSS and the swappable Hack Club design seam.

**Blocked by:** 12 — [Purge verified local data by consent](12-purge.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#web-privacy-and-expansion). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Render useful HTML on first response with the detected shell, PowerShell or Homebrew instruction and a way to choose another OS. All commands remain accessible when JavaScript or OS detection is unavailable.
- [ ] Consume Hack Club tokens, theme/native components (including the arrow button) and icons only through the declared seam. Verify the advertised installer URLs resolve to the corresponding versioned distribution.
- [ ] Build with `output: "standalone"` and package the generated server with static and public assets. Axum owns the public origin and handles `/auth/*`, `/v1/*`, `/api/*` and `/review/*` directly, including the existing Step 5 Reviewer UI. Its same-origin proxy forwards web pages and their assets (including `/_next/*`) to the standalone Next.js process on loopback on the same host. Test landing HTML, CSS and client assets through that origin, and check the existing reviewer route with its current authorization. Leave Step 5 Reviewer UI code untouched.
