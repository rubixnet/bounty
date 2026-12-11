# 22 — Share a profile card and README badge

**What to build:** Let an owner share an SVG profile card and embed an SVG GitHub README badge served by Next.js from the same Axum public projection as `/u/[handle]`.

**Blocked by:** 21 — [Show deep-flow streaks and comfort-zone growth](21-streaks-growth.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#web-privacy-and-expansion). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Provide a usable share URL and README embed, render public names and allowed Logged Hours through the shared visibility policy, and use seam-owned design assets.
- [ ] Assert that adding hours to a hidden Project leaves both public SVG totals unchanged. Test anonymous fetches, private profiles, mixed-visibility Projects, a hidden-only milestone and withdrawn publication. Revalidation or cache policy must honor changes on subsequent origin reads.
- [ ] Check response bodies, metadata and asset URLs for private identifiers, paths and audit information. Links from public embeds resolve to the intended public profile.
