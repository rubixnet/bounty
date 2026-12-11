# 18 — Publish a profile with Project visibility controls

**What to build:** Build the public-by-default Next.js profile at `/u/[handle]` and an owner page for profile opt-out and per-Project visibility.

**Blocked by:** 17 — [Link and merge Projects from the web](17-connections.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#web-privacy-and-expansion). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Filter Projects in Axum before computing any public Project list or aggregate, including totals across overlapping devices and Projects. Newly created and existing private-repo and unlinked Projects start owner-only. Owners see their full history, and authorized reviewers retain their existing scoped access.
- [ ] Exercise hiding a Project, opting out a whole profile, merging Projects with differing visibility, and a repo visibility change. Apply a privacy-preserving default to ambiguous merge and legacy settings.
- [ ] Probe HTML, serialized Next.js page data and existing unauthenticated APIs with two owners and an anonymous reader. Public responses expose only allowed names and totals. Private Project names, paths, OS usernames, internal identifiers and review data stay out of the response.
- [ ] After a visibility change, verify subsequent requests through warm Next.js and proxy caches reflect withdrawal. Keep owner responses out of shared caches. Provide one shared public projection for later milestones and embeds.
