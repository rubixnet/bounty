# 16 — Run the browser login against a local test issuer

**What to build:** Allow CI and a local demo to complete the real browser OIDC flow without live Hack Club credentials.

**Blocked by:** 15 — [Sign in through Hack Club OIDC](15-oidc.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#web-privacy-and-expansion). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Provide an explicitly enabled loopback test/local issuer with authorization, code exchange and signing keys. Drive real redirect, callback, token verification and account/session creation with a browser starting on the Next.js sign-in page through the same-origin proxy. Axum owns the local issuer integration and callback.
- [ ] Exercise valid login, wrong issuer or signature, and logout. The only simulated participant is the external identity provider.
- [ ] Exclude mock auth capability from production artifacts. Verify production config refuses test/mock selection and local test issuer settings, even if supplied explicitly. Document separate local-demo and production startup.
