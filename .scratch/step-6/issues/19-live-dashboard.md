# 19 — Stream Logged Hours to the dashboard

**What to build:** Give a signed-in owner a server-rendered Next.js dashboard in `apps/web/` whose Logged Hours update over SSE.

**Blocked by:** 18 — [Publish a profile with Project visibility controls](18-visibility.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#web-privacy-and-expansion). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Render initial merged Human Active Time, Credited Time and Agent Compute Time, plus the owner's Project view. A new or offline account gets a meaningful empty state.
- [ ] Subscribe from the dashboard to an Axum SSE endpoint under `/api/*` with the HttpOnly same-origin owner session and retain existing device API behavior. Receive updated totals after real ingest, and resync from the server after a missed event or reconnect.
- [ ] Verify initial HTML works without JavaScript. A second account cannot subscribe to the owner's stream, and public views cannot infer hidden work from owner totals.
- [ ] Label live figures Logged Hours and apply current overlap rules. A multi-device fixture yields the same totals in the dashboard and the underlying merged view.
