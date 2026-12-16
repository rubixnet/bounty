# Cost Model (Step 4 Gate 2)

This page records the Step 4 amortized baseline. Ticket 28 prices one AX42-1 for both workloads and checks full setup, annual domain renewal and currency and tax sensitivities against the cash-month ceilings. The former AX102-1 peak plan fails the $500 cash-month check. [Current cost model, capacity evidence and approval requirements](step-6-cost.md)

All figures are monthly USD at **15,488 MAU / 109,759 hours a month** (Requirement 11). Targets: **≤ $300** at that load, and **≤ $500** under the load test's peak burst. Prices were read on **2026-11-27** from the pages named in each line. Where a price comes only from third-party pages or is an assumption, the line says so.

**Exchange rate (assumption):** 1 EUR = 1.16 USD. No live rate was fetched. Hetzner bills in EUR excluding VAT; re-check the rate and VAT treatment at purchase.

## What the load test measured

The `gate1-load-report` artifact records 15,488 enrolled devices, 6,688,496 stored Work Buckets, 1,530 peak concurrent devices and a 16-connection Postgres pool on Linux. Each stage sent 15,940 paced requests across realtime and offline backlog. [Full-scale load run 48059104218](https://github.com/rubixnet/bounty/actions/runs/48059104218)

| Offered req/s | Interval (ms) | Overall p95 (ms) | Realtime p95 (ms) | Backlog p95 (ms) | Pool acquire p95 (ms) | Transaction p95 (ms) | Peak server RSS (MiB) | Errors | Result |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|:---|
| 100 | 15,300 | 6.51 | 5.44 | 12.54 | 0.18 | 5.06 | 129.36 | 0 | Pass |
| 200 | 7,650 | 7.85 | 6.05 | 16.25 | 0.23 | 5.73 | 127.40 | 0 | Pass |
| 400 | 3,825 | 8.83 | 7.40 | 15.94 | 0.31 | 6.70 | 125.62 | 0 | Pass |
| **765** | **2,000** | **28.15** | **23.99** | **76.65** | **2.38** | **18.21** | **126.31** | **0** | **Pass** |

At 765 req/s (60× the modeled real-world peak of 12.75 req/s), Gate 1 passed with **28.15 ms** overall ingest p95 against the **50 ms** limit and **126.31 MiB** peak server RSS against the **512 MiB** limit. The benchmark labels RSS as `MB` and calculates it in MiB. The synchronized burst is measured separately as an informational result.

## Postgres storage growth (from the measured bytes per bucket)

The 765 req/s stage measured **10,002,137,088 bytes** across **6,688,496 Work Buckets**, or **1,495.42 bytes per bucket** including related rows and indexes. The table uses decimal GB.

| Postgres table | Bytes | GB |
|---|---:|---:|
| `work_buckets` | 3,691,626,496 | 3.69 |
| `timeline_marks` | 3,767,730,176 | 3.77 |
| `anchors` | 1,736,253,440 | 1.74 |
| `activity_rollups` | 806,526,976 | 0.81 |
| **Total** | **10,002,137,088** | **10.00** |

At 109,759 hours per month, the model projects 6,585,540 Work Buckets per month (109,759 × 60). Applying the measured bytes per bucket gives **9.85 GB per month**.

| Month | 1 | 3 | 6 | 9 | 12 |
|---|---|---|---|---|---|
| Cumulative GB | 9.85 | 29.54 | 59.09 | 88.63 | **118.18** |

The AX42's 512 GB of usable NVMe capacity in RAID 1 covers the month-12 projection. The Postgres data fits on the server's included disks, so the model budgets **$0/month** in additional local storage.

## Itemized: 15,488 MAU (target ≤ $300)

| Line | Basis | $ / month | Source (read 2026-11-27) |
|---|---|---|---|
| Dedicated server | Hetzner AX42: €99.00/mo excl. VAT, Ryzen 7 PRO 8700GE, 64 GB DDR5 ECC, 2 x 512 GB NVMe, 1 Gbit port, unlimited traffic | 114.84 | https://www.hetzner.com/dedicated-rootserver/ax42/ and the AX line matrix https://www.hetzner.com/dedicated-rootserver/matrix-ax/ |
| Server setup fee | €49.00 one-time, spread over 12 months | 4.74 | same pages |
| Postgres storage growth | 118.18 GB at month 12 on included local NVMe | 0.00 | load test and Hetzner capacity above |
| R2 storage, Audit Bundles | 10% of MAU submit one 5 MB bundle per month, or 92.93 GB at 12 months. Apply the 10 GB account-wide free storage allowance here. | 1.24 | https://developers.cloudflare.com/r2/pricing/ (page modified 2026-10-30): Standard $0.015/GB-month, 10 GB free |
| R2 storage, `pg_dump` backups | Each compressed dump is estimated at 25% of the month-12 database. Seven daily, four weekly and three monthly copies total about 413.62 GB at $0.015/GB-month. | 6.20 | same R2 page |
| R2 operations | bundles ~3 ops each and backups ~300 multipart parts a day: ~15k Class A, ~10k Class B a month; free tier is 1M Class A and 10M Class B (Class A $4.50/M, Class B $0.36/M beyond that) | 0.00 | same R2 page |
| Jev at its spend limit | `[jev]` hard monthly spend limit set to **$40** (the line is priced at the limit, not at expected use). Expected use is ~$1: ~16k tokens of anonymized windows per submission × 1,549 submissions at ~$0.042 per million input tokens, output free | 40.00 | TypeSafe models page, https://docs.typesafe.ai/models.md (read 2026-11-27): `jev-1.14.0` is $0.042 per Mtok input, output free. The price is `[jev] price_usd_per_million_input_tokens` and spend is booked from each reply's `usage.input_tokens` |
| Bandwidth | Hetzner traffic is unlimited on the 1 Gbit port; R2 egress is free. Ingest is ~3.3M heartbeats × ~3 KB ≈ 10 GB/mo | 0.00 | the two pages above |
| TLS | Caddy with Let's Encrypt certificates | 0.00 | no fee |
| Domain | a `.com` at Cloudflare Registrar at cost, ~$11.17/yr ÷ 12 | 0.93 | Third-party price pages only (the Cloudflare page lists no figure): https://www.whtop.com/plans/cloudflare.com/135912 ($10.46/yr) and a reported Verisign increase to $10.97 effective 2026-11-01. Assumption: $11.17/yr. |
| Email | transactional mail from the free tier: 3,000 mails/mo, 100/day (one-off submitter notices; not per-heartbeat) | 0.00 | https://resend.com/pricing (page undated) |
| **Total** | | **167.95** | **$132.05 below the $300 target** |

## Itemized: the load test's peak burst (ceiling ≤ $500)

The Linux CI run measured **126.3 MiB peak server RSS** at 60× the modeled real-world peak request rate. The peak monthly budget assumes a larger server, three times the baseline submission volume, twice the backup volume and a $100 Jev limit.

| Line | Basis | $ / month |
|---|---|---|
| Dedicated server | Hetzner AX102: €259.00/mo, Ryzen 9 7950X3D, 128 GB DDR5 ECC (matrix page above) | 300.44 |
| Server setup fee | €129.00 one-time over 12 months | 12.47 |
| Postgres storage growth | local NVMe, as above | 0.00 |
| R2 storage, Audit Bundles | 30% of MAU submit one 5 MB bundle per month, or 278.78 GB at 12 months. Apply the 10 GB account-wide free storage allowance here. | 4.03 |
| R2 storage, backups | Twice the baseline backup volume, about 827.25 GB at $0.015/GB-month | 12.41 |
| R2 operations | three times the baseline, still inside the free tier | 0.00 |
| Jev at its spend limit | limit raised to **$100** | 100.00 |
| Bandwidth | unlimited on Hetzner, free R2 egress | 0.00 |
| Domain | as above | 0.93 |
| Email | Resend Pro, 50,000 mails/mo, $20 (https://resend.com/pricing) | 20.00 |
| **Total** | | **450.28** |

The modeled peak has **$49.72/month** of headroom under the $500 ceiling.

## What can move these numbers

- **Jev** is priced at its configured monthly limit. Before sending requests, the server reserves estimated cost using one token per UTF-8 byte of text and `image_token_ceiling` per image. Reservations must fit under the limit less `spend_safety_margin` (5% by default, or $2 at $40). When a reservation is refused, the server falls back to `HeuristicEngine`. Replies settle against reported usage in `spend_ledger_file`. The margin covers differences between estimated and billed usage within its allowance. Production approval also requires reconciling the ledger to provider billing, including any charges for requests that returned no usable usage report.
- **Domain and exchange rate** change by cents and a few dollars; they do not threaten either ceiling.
- At three times the measured bytes per bucket, month-12 Postgres storage would be 354.53 GB and still fit on the AX42's included disks. R2 backup storage would also triple under the same compression and retention assumptions.
- **Frames and Redaction (Step 5)** add blob storage that this model does not include; they are out of scope for Step 4.
