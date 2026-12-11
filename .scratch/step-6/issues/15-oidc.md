# 15 — Sign in through Hack Club OIDC

**What to build:** Build the Next.js sign-in page in `apps/web/` and use Axum’s Login with Hack Club flow to create an account on first sign-in and return an existing user to the owner dashboard.

**Blocked by:** 14 — [Enforce the design seam across shipped interfaces](14-design-lint.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#web-privacy-and-expansion). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Reuse the OIDC provider and account identity. Exercise login, callback, sign-up on first use, returning login and logout through Axum’s same-origin `/auth/*` routes and an expiring HttpOnly session issued and validated by Axum.
- [ ] Keep device bearer tokens out of the browser. Verify owner identity, cookie scope, CSRF/Origin checks on writes and rejection of invalid state, identity token or expired session.
- [ ] Show device Pairing still needs explicit approval and a normal user session cannot acquire reviewer access. Use existing OIDC test fixtures to cover the callback before the local demo lands.
