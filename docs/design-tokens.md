# Design Tokens & UI Seam Contract

> **STATUS: LOCKED UNTIL STEP 6.**
> Do NOT install frontend packages, scaffold `apps/web/`, or build UI components while working on Steps 1–5.
> Full page layouts, UX flows, and component specs will be added to `docs/UI.md` once Steps 1–5 pass all Exit Gates.

## Non-Negotiable Step 6 Constraints (From `criteria.md`)
1. **Single Swappable Seam:** Every import of `@hackclub/tokens`, `@hackclub/theme` (`<hc-button arrow>` and web components), and `@hackclub/icons` MUST live exclusively inside `packages/ui/src/design-seam/`.
2. **Zero Hardcoded Styles:** No raw hex colors, custom spacing scales, or third-party icon libraries (Lucide, Heroicons, etc.) anywhere outside `packages/ui/src/design-seam/`.
3. **CI Enforcement:** Step 6 must add an automated lint rule that fails CI on any seam violation.
4. **Target Stack:** Next.js 16+ with React 19 (native custom-element support for `@hackclub/theme` web components).

## Checking the seam

From the repository root after `npm ci`, run `npm run test:design` for the fixtures and `npm run lint:design` for the source scan. CI runs both on every push and pull request. A lint-only checkout can install just the parsers with `npm ci --workspaces=false --ignore-scripts`.

The check covers first-party sources in `apps/web/` and `packages/ui/` outside the exact seam directory. Import components from `@traction/ui` and theme CSS from `@traction/ui/theme.css`. Use the shared Tailwind scale (`p-4`, `gap-2`) or token references (`padding: var(--spacing)`). Define spacing scales inside the seam. The lint checks literal values and package references statically. It does not execute scripts or resolve dynamically constructed values.

The Axum Reviewer UI and the daemon’s local Review & Redact page retain their separate asset and route tests.
