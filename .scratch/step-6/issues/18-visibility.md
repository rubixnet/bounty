# 18 — Publish a profile with Project visibility controls

**What to build:** Render a public-by-default profile whose owner can opt out and choose which Projects to publish.

**Blocked by:** 17 — [Link and merge Projects from the web](17-connections.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#web-privacy-and-expansion). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Enforce visibility before computing any public Project list or total. Newly created and existing private-repo and unlinked Projects start owner-only. Owners see their full history, and authorized reviewers retain their existing scoped access.
- [ ] Exercise hiding a Project, opting out a whole profile, merging Projects with differing visibility, and a repo visibility change. Apply a privacy-preserving default to ambiguous merge and legacy settings.
- [ ] Probe HTML and existing unauthenticated APIs with two owners and an anonymous reader. Public responses expose only allowed names and totals. Private Project names, paths, OS usernames, internal identifiers and review data stay out of the response.
- [ ] After a visibility change, fresh public reads and caches under Traction's control respect it. Provide one shared public projection for later milestones and embeds.
