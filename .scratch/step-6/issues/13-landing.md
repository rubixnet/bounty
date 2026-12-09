# 13 — Serve the install landing page through the design seam

**What to build:** Serve an OS-aware install page from Axum using the swappable Hack Club design seam.

**Blocked by:** 12 — [Purge verified local data by consent](12-purge.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#web-privacy-and-expansion). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Render useful HTML on first response with the detected shell, PowerShell or Homebrew instruction and a way to choose another OS. All commands remain accessible when JavaScript or OS detection is unavailable.
- [ ] Consume Hack Club tokens, theme/native components (including the arrow button) and icons only through the declared seam. Verify the advertised installer URLs resolve to the corresponding versioned distribution.
- [ ] Use the Reviewer UI's lightweight delivery model and local static assets. Record the approved deviation from the Next.js/React roadmap and keep one same-origin server for web, auth, dashboard and embeds.
