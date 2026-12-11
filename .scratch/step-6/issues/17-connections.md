# 17 — Link and merge Projects from the web

**What to build:** Let an authenticated owner link GitHub to an existing Project and merge duplicate Projects from the Next.js Project connections page in `apps/web/`.

**Blocked by:** 16 — [Run the browser login against a local test issuer](16-local-oidc.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#web-privacy-and-expansion). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Drive the existing linking and alias operations through same-origin forms backed by Axum owner APIs. Cover a folder first tracked without Git, a Linked Repo becoming private, and two devices contributing to a merged Project.
- [ ] Verify owner and CSRF checks, failed/cancelled linking, and a repeated merge. Preserve history and apply the existing multi-device overlap rules.
- [ ] Show that private and unlinked Projects still track and that submission still requires a public Linked Repo. Test with the real server and the existing external GitHub test boundary.
