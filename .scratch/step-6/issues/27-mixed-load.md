# 27 — Measure ingest, web and SSE together

**What to build:** Measure the combined single-host workload that the hosting model will price.

**Blocked by:** 26 — [Verify the release lifecycle and corresponding source](26-release-evidence.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#hosting-evidence). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Extend the prior load driver so a single GitHub Actions run exercises real ingest, server-rendered pages, concurrent authenticated SSE delivery/reconnect, and persistence of real verified Audit Bundles with Frames. Build and run the `apps/web/` production standalone artifact beside Axum on the same host. Send all client traffic to Axum’s public origin, including Next.js HTML and assets and Axum ingest and SSE endpoints. Use a compatible object store and real Postgres.
- [ ] Keep repeatable seed, dataset, account and device counts, request mix, install/build revision, hardware, run duration and proxy/DB settings with results. Expose an explicit base URL and scoped test identities/dataset so the same driver can target a deployed stack.
- [ ] Reuse the 15,488-device fixture and Step 4 ladder (100/200/400/765 offered req/s). Exercise normal and peak page/SSE loads alongside it. Report throughput, errors, ingest p95 and peak server RSS against the existing <50 ms / <512 MiB gates, plus web latency, SSE update delay, reconnects, events and bytes. Assert pages render and authenticated subscribers see expected updated totals.
- [ ] Measure representative submitted archive bytes, Frame counts and bytes by redaction/expiry mix, actual object counts/operations, Postgres table and index bytes, resource use, connection limits and traffic at the proxy. For each load level, sample both process trees on a common clock. Report separate and summed Axum + Next.js RSS and CPU, the peak concurrent sum, and whole-host demand including Postgres and the proxy. Exclude the load generator from host sizing. Include enough raw units and measurements to price the workload again.
