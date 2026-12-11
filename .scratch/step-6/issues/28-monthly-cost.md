# 28 — Verify both monthly cost ceilings

**What to build:** Turn the mixed-load measurements into a reproducible all-in monthly cost verdict for both scenarios.

**Blocked by:** 27 — [Measure ingest, web and SSE together](27-mixed-load.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#hosting-evidence). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Start at $167.95/month for 15,488 MAU and 109,759 hours ($132.05 headroom) and $450.28/month at peak ($49.72 headroom). Reconcile each line to the new run. Show old value, replacement measured quantity or explicit assumption, dated provider unit price, new value, net delta and remaining headroom.
- [ ] Price baseline 10% and peak 30% submission participation over the modeled retention horizon, with representative submitted hours, Frames per bundle, redacted/expired share, compressed bytes, object count and reads/writes. Replace the old 5 MB estimate with measured stored archive sizes. Include Frame index and backup growth in Postgres. Charge account-wide free allowances once.
- [ ] Show numeric base and peak assumptions for web page mix/visits, payload bytes, SSE concurrency and duration, event rate/bytes and reconnects. Convert each to monthly requests and traffic. Use ticket 27’s synchronized combined Axum + standalone Next.js RSS and CPU for each scenario. Reconcile those measurements with whole-host demand including database, proxy and OS overhead. Demonstrate CPU, memory, disk and network fit on the single priced host for each scenario or remeasure on a suitable single-host tier. Include proxy costs and any non-included operations/egress.
- [ ] Include amortized setup, backups (twice baseline volume at peak), domain, email, Jev at $40/$100 and dated pricing/currency/tax assumptions. Show sensitivity and the break-even combinations of Frame storage and web/SSE usage under the $49.72 peak headroom, accounting for repricing and other net changes.
- [ ] Have a reproducible calculation check both unrounded totals. Accept equality to $300.00 and $500.00, reject one cent over either cap, missing usage inputs or unsupported capacity. If a ceiling is exceeded, document and measure the correction before sign-off. Attach the run and calculation without waiting for invoices.
