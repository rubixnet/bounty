# 23 — Publish a reproducible tracker comparison

**What to build:** Publish a server-rendered App Router comparison page in `apps/web/` that readers can evaluate and reproduce.

**Blocked by:** 22 — [Share a profile card and README badge](22-embeds.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#web-privacy-and-expansion). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Cover Traction, Hackatime, Lapse and applicable other Hack Club trackers. Compare privacy, passive tracking, accuracy for AI-assisted struggle, low-spec RAM and reviewer audit time.
- [ ] Give source, version, date, hardware, workload and method for each empirical claim. Use the same hardware/workload when directly comparing measured results, including the older-laptop case. Distinguish the headless Idle Budget from total tray-plus-daemon use.
- [ ] Mark unavailable measurements explicitly. Cite the real unfamiliar-reviewer timing only for the task it measured. Verify the page renders without JavaScript and passes seam lint.
