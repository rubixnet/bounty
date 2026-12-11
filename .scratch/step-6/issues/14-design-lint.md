# 14 — Enforce the design seam across shipped interfaces

**What to build:** Make a design-seam violation fail CI while keeping the shipped review interfaces usable.

**Blocked by:** 13 — [Serve the install landing page through the design seam](13-landing.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#web-privacy-and-expansion). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Check all first-party Step 6 web and shared UI sources, including App Router TS/TSX, CSS, Tailwind configuration and utilities, SVG and scripts for out-of-seam Hack Club imports, raw hex colors, custom spacing scales and unauthorized icon libraries. Validate rules with passing and failing examples, including inline styles.
- [ ] Only `packages/ui/src/design-seam/` may import `@hackclub/*`. Exercise the check with a direct import in an App Router component, an arbitrary Tailwind hex color or spacing override, and a passing seam-backed component. Preserve the Step 5 Axum Reviewer UI and its existing regression coverage.
- [ ] Keep the frontend toolchain lightweight. Run the lint across `apps/web/` and `packages/ui/` as a required CI check and demonstrate a clean result against actual shipped sources.
