# 14 — Enforce the design seam across shipped interfaces

**What to build:** Make a design-seam violation fail CI while keeping the shipped review interfaces usable.

**Blocked by:** 13 — [Serve the install landing page through the design seam](13-landing.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#web-privacy-and-expansion). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Check first-party shipped UI markup, styles, templates and scripts for out-of-seam Hack Club imports, raw hex colors, custom spacing scales and unauthorized icon libraries. Validate rules with passing and failing examples, including inline styles.
- [ ] Replace existing violations in the reviewer and daemon Review & Redact surfaces using seam-owned assets. Exercise both pages, their existing controls and first-paint pin list. Verify the local page still works offline.
- [ ] Keep the frontend toolchain lightweight. Run the lint as a required check and demonstrate a clean result against actual shipped sources.
