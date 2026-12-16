# Step 6 monthly hosting cost

The Step 4 model started at **$167.95/month** for **15,488 MAU and 109,759 logged hours/month**, leaving **$132.05** below $300. Its modeled peak started at **$450.28/month**, leaving **$49.72** below $500. The [Step 4 model](cost-model.md) preserves those historical figures.

The CI reports project **$168.518/month normal** and **$450.4908333/month peak** with amortized setup. Peak is a price projection from a failed ingest stage. Both priced-host capacity checks remain open.

## Measured GitHub Actions run

The first run stopped at S3 readiness. The 16-connection run at `b36683a1ff16b1276c83c5e80430bde6e89b3212` published four raw reports in `mixed-load-evidence-b36683a1ff16b1276c83c5e80430bde6e89b3212`. Each stage completed 15,940 paced requests and 3,060 burst requests with zero ingest errors. All four passed the mixed sub-checks for web, SSE, verified storage and resource collection. The 765 req/s stage exceeded the strict 50 ms ingest p95 limit. The 32-connection rerun was in progress at this update and its reports were unavailable. [First run](https://github.com/rubixnet/bounty/actions/runs/49779082820) · [16-connection run and raw artifact](https://github.com/rubixnet/bounty/actions/runs/49800423406) · [32-connection rerun](https://github.com/rubixnet/bounty/actions/runs/49804176530)

| Offered req/s | Paced req/s over full load interval | Ingest p95 (ms) | Pool acquire p95 (ms) | Axum peak RSS (MiB) | Stage | Raw report and SHA-256 |
|---:|---:|---:|---:|---:|---|---|
| 100 | 92.659 | 7.624 | 0.215 | 132.207 | Pass | `mixed-load-15300ms.json` `abd00f3e74581615b3617863ccef50d4c0795f4ab69f1c5399502a82ee39f5d7` |
| 200 | 181.436 | 8.506 | 0.262 | 137.500 | Pass | `mixed-load-7650ms.json` `41a1b9a7c0c3d8f87c5363dcaa16c2281f16f6f6afd34c477a5aba99ee2db738` |
| 400 | 343.057 | 19.392 | 1.154 | 145.207 | Pass | `mixed-load-3825ms.json` `f8ce4a570a89b7893cb132e24e7163b2f5d5be85c11e6b9a6c9b98da1a076807` |
| 765 | 524.258 | 866.717 | 325.416 | 161.449 | Fail | `mixed-load-2000ms.json` `be420795deadd707fae2cd2656f013585dde7a26f26e6d8961dc92e4f9ed755a` |

The Linux runner exposed four logical CPUs on an AMD EPYC 7763 and 16.76 GB RAM. Axum proxied to standalone Next.js and loopback S3. Whole-host figures exclude the tracked generator and include Postgres and loopback S3. The per-process RSS sums can double-count shared pages. Combined mean RSS is the arithmetic mean of the synchronized samples.

| Observed input | Normal, 200 req/s | Peak, 765 req/s (ingest failed) |
|---|---:|---:|
| Axum / Next.js peak RSS (MiB) | 137.50 / 148.11 | 161.45 / 163.42 |
| Axum / Next.js average CPU (cores) | 0.30319 / 0.04972 | 0.82903 / 0.20303 |
| Synchronized Axum + Next.js mean / peak RSS (MiB) | 187.38 / 284.47 | 260.87 / 318.61 |
| Synchronized Axum + Next.js CPU seconds, mean / peak cores | 31.09, 0.3529058 / 1.6030 | 31.72, 1.0320561 / 2.0564 |
| Whole-host mean / peak cores, peak used memory (GB) | 1.2283 / 3.8449, 1.522 | 3.6369 / 3.9605, 1.581 |
| Peak disk (MB/s), NIC / loopback (Mbit/s per direction) | 135.36, 66.52 / 367.78 | 156.52, 80.36 / 679.92 |
| SSR visits, asset requests / body bytes | 176, 1,409 / 105,395,738 | 244, 1,952 / 146,108,934 |
| Landing / dashboard / public profile p95 (ms) | 57.802 / 206.517 / 105.429 | 79.548 / 858.941 / 576.018 |
| SSE connected seconds, reconnects | 2,099.032, 24 | 2,823.827, 96 |
| SSE refreshes / keepalives, stream / snapshot body bytes | 72 / 120, 2,160 / 45,432 | 288 / 96, 7,488 / 181,728 |
| SSE update-to-refresh / reconnect-to-totals p95 (ms) | 39.179 / 23.286 | 926.142 / 936.845 |
| Stored Archive bytes, total / mean | 7,649,973 / 1,274,995.5 | 7,649,905 / 1,274,984.17 |
| Postgres database bytes, `submission_frames` table / index bytes | 10,047,862,451, 81,920 / 114,688 | 10,048,304,819, 81,920 / 98,304 |

Each stage verified six objects, six PUTs and six GETs. Across both pricing stages, the two samples per Frame mix occupied 1,639,229–1,639,343 bytes with all 45 Frames available, 1,196,165–1,196,226 bytes with 12 redacted, and 989,406–989,602 bytes with nine redacted and nine expired. Those mixes contained 1,638,786, 1,188,566 and 981,132 WebP bytes per Archive, respectively.

## Reproduce the projection

Set `ARTIFACT_DIR` to the extracted raw artifact directory. Use the original JSON bytes and the measured revision.

```sh
python3 scripts/monthly_cost.py --projection-only \
  --revision b36683a1ff16b1276c83c5e80430bde6e89b3212 \
  --run-url https://github.com/rubixnet/bounty/actions/runs/49800423406 \
  --base "$ARTIFACT_DIR/mixed-load-7650ms.json" \
  --peak "$ARTIFACT_DIR/mixed-load-2000ms.json" > monthly-cost-projection.json
```

This command writes the calculation and exits **1**. The JSON records `projection_only`, each `stage.pass` and ingest p95, the raw file digests, and the separate price and capacity checks. Projection mode accepts a reported stage failure only when ingest p95 violates its limit and all other evidence checks pass. It rejects priced-host and deployment inputs. The same reports in the default gate mode return **2** because peak failed. In either mode, invalid or incomplete evidence returns **2**.

## Reproduce the gate

Use Python 3 with the two passed, unmodified Ticket 27 JSON reports. The 200 req/s stage represents the normal scenario and the 765 req/s stage represents peak. Both price the same MAU and logged hours. The ingest ladder stresses simultaneous capacity. Its offered rates are separate from the monthly heartbeat counts. [Mixed workload and deployed fixture instructions](mixed-load.md)

```sh
python3 scripts/monthly_cost.py \
  --revision "$BUILD_REVISION" --run-url "$MIXED_LOAD_RUN_URL" \
  --base "$ARTIFACT_DIR/mixed-load-7650ms.json" \
  --peak "$ARTIFACT_DIR/mixed-load-2000ms.json" \
  --base-host-report "$BASE_HOST_REPORT" --peak-host-report "$PEAK_HOST_REPORT" \
  --base-deployment "$BASE_DEPLOYMENT_JSON" --peak-deployment "$PEAK_DEPLOYMENT_JSON" \
  > monthly-cost.json
python3 -m unittest discover -s scripts -p test_monthly_cost.py
```

Use the same revision on the priced tiers. Include the reverse proxy via `--proxy-pid`. The GitHub fixture measures the Axum-to-Next proxy and uses loopback S3. The target-host runs also need the public edge and the named hardware to demonstrate that Postgres, disk I/O, Axum, Next.js and the edge serve the workload together. The calculator checks the target CPU model and the measured proxy process. It uses the available CPU count and RAM from the target samples to bound capacity and checks Postgres connections against each run's settings. The on-tier measurements demonstrate mixed I/O at the seeded dataset size. Month-12 disk space is projected separately.

Each deployment JSON supplies the provider and storage fields outside the load report schema. Record `sku` (`AX42-1` or `AX102-1`), `region` (`FSN1`), `raid_1_usable_bytes` (integer usable capacity on the filesystem shared by Postgres and dump staging), `uplink_bits_per_second` (integer speed of the included uplink), and `report_sha256` (SHA-256 of the corresponding priced-host JSON). Attach the provider SKU and region confirmation, RAID and filesystem measurements, included uplink and deployment settings so reviewers can verify the values. The calculator caps usable disk and uplink at the lesser of the recorded and priced capacities.

In gate mode, exit **0** requires both exact totals at or under their ceilings and passing stage, deployment and priced-host capacity evidence for both tiers. Exit **1** emits the calculation with a failed price or capacity check, including when priced-host evidence is absent. Exit **2** rejects missing or invalid required inputs, including failing stages or invalid deployment details. Computation uses exact rational arithmetic on decimal inputs, including the setup and domain divisions by 12. The result includes an exact rational for each monthly total and decimal strings for display. Cloudflare usage rounding is applied before comparing the exact totals.

## Scenario assumptions

| Input | Normal | Peak |
|---|---:|---:|
| Monthly active users and logged hours | 15,488 / 109,759 | 15,488 / 109,759 |
| Submitting share per month, one Audit Bundle per submitter | 10% / 1,548.8 bundles | 30% / 4,646.4 bundles |
| Audit Bundle cohort | 30 Sealed Windows (one submitted hour), 45 Frame Records, equal weight for the three measured redaction/expiry variants | Same |
| Audit Bundle and database horizon | 12 months | 12 months |
| Backups at modeled high water | 7 daily, 4 weekly and 3 monthly copies, each compressed to 25% of normal month-12 Postgres | Same rotation, twice the normal dump size |
| Page rates during two active hours/day, 30 days | 2 visits/s, 432,000/month | 8 visits/s, 1,728,000/month |
| Page mix and cache | ⅓ landing, ⅓ public profile, ⅓ owner dashboard, cold assets each visit | Same |
| Concurrent owner SSE connections during the active hours | 24 | 96 |
| Monthly stream time and sessions | 5,184,000 stream-seconds / 2,880 sessions | 20,736,000 stream-seconds / 11,520 sessions |
| SSE opens and reconnects per 30-minute session | One initial open and one reconnect | Same |
| Transactional email | One notice per submitter, 1,549/month, spread across 30 days, at most 52/day in this model | One notice per submitter, 4,647/month, Pro tier |
| Jev | $40/month hard limit | $100/month hard limit |

Fractional submissions express monthly participation at population scale. The calculator rounds units according to the provider's billing policy and rounds up the modeled number of notices. It uses each stage's measured mean HTML body bytes per page kind, mean asset requests and bytes per visit, live refresh rate per connected second after subtracting initial refreshes, and SSE bytes per observed event. It applies the higher of the measured keepalive rate and one keepalive per 15 seconds. Each open, reconnect and live refresh triggers a priced owner snapshot with measured bytes per snapshot. The report gives visits, requests, stream-message counts and monthly body bytes separately. It estimates total wire bytes by adding 1 KiB per HTTP request/response pair and 5% transport overhead. The capacity check uses measured per-direction NIC and loopback peaks plus a one-hour backup upload allowance.

The heartbeat count is 3,292,770/month, using one heartbeat per two logged minutes and the measured mean request plus response bytes across paced and burst requests. Per-submission API traffic covers the Anchor heartbeat, start and completion. R2 receives the Archive PUT and serves the verification GET and one budgeted reviewer GET per submission. The model sends browser/daemon archive uploads and reviewer downloads directly to R2 and charges the verification download to the host. It counts only the stored, verified object bytes. Frame WebPs live inside the Archive.

The Postgres calculation divides measured Work Bucket, Timeline Mark, Anchor and Activity Rollup table and index bytes by measured Work Buckets. At 60 Work Buckets per logged hour it applies that rate to 12 months at the named workload. It adds the measured per-Archive allocated bytes for `bundles`, `submission_audits`, `submission_frames` and `triage_decisions`, including the Frame index, and keeps the rest of the measured database footprint as fixed overhead. Disk sizing reserves 50 decimal GB for OS, WAL and temporary work plus one compressed dump. When both CI and priced-host data exist, disk sizing uses the larger projected database for that scenario, and backup sizing starts from the larger baseline projection. The backup ratio and rotation are Step 4 assumptions. Monthly operations include one multipart backup per day over 100 MB parts with create and complete requests. The model budgets two sets of ranged GET operations for a restore check and a restore, with one full dump download allowance. The peak dump is twice the normal modeled dump and must cover at least 25% of the peak database.

Synchronized CPU and RSS totals come directly from the Axum + Next.js measurements. For capacity, the calculation takes the greater of those combined peaks and whole-host demand, then checks physical cores and RAM. Whole-host demand removes generator samples and includes Postgres, fixture S3, proxy and OS/cache use. Disk throughput is recorded as the largest per-device sample rate alongside latency and gate checks on the priced host. The calculator keeps the process-tree figures, operating limits, observed uplink and loopback peaks and Postgres connection limits in the JSON. The provider includes RAID 1 capacity of one drive and the 1 Gbit/s uplink in the server price.

| Projection from the 16-connection reports | Normal | Peak |
|---|---:|---:|
| Page and asset requests/month, body GB | 3.890M, 271.310 | 15.552M, 1,085.184 |
| SSE opens and reconnects/month, refreshes/connected second after initial refreshes | 5,760, 0.01143 | 23,040, 0.03400 |
| SSE bytes/event, bytes/snapshot | 11.25, 631 | 19.50, 631 |
| SSE and snapshot requests/month, body GB | 70,793, 0.046 | 751,030, 0.501 |
| Estimated host requests/month, wire TB with backups | 7.270M, 1.288 | 19.634M, 3.135 |
| Month-12 Archive objects and GB | 18,585.6, 23.697 | 55,756.8, 71.089 |
| Month-12 Postgres GB, including Frame indexes (GB) | 119.740, 0.355 | 122.301, 0.914 |
| Retained backup GB, billed R2 GB-month after allowance | 419.091, 433 | 838.183, 900 |
| Monthly R2 Class A / Class B operations including backups | 10,608.8 / 3,697.6 | 22,676.4 / 10,490.8 |

## Dated prices and reconciliation

Checked **2026-12-16**. All figures are USD per month unless stated otherwise. The chosen deployment is Falkenstein (`FSN1`) with one primary IPv4 address. Use the Step 4 exchange-rate assumption of **$1.16/EUR** and an assumed tax rate of **0%**. The output also prices Hetzner's published USD rates and a 19% Hetzner VAT sensitivity. The billed currency and actual taxes depend on the payer. The setup charge occurs once at order time, is amortized over the first 12 months in the ceiling check, and drops out in steady state. At peak, the host, setup, Jev, domain and email alone cost $571.01 in the purchase month before storage and operations. The calculator also reports the month-12 modeled bill with the setup charge paid in full for comparison.

| Line | Step 4 normal / peak | Step 6 projection normal / peak | Delta normal / peak | Replacement quantity and price |
|---|---:|---:|---:|---|
| Dedicated host, IPv4 included | $114.84 / $300.44 | $114.84 / $300.44 | $0 / $0 | AX42-1 at €97.30/mo and AX102-1 at €257.30/mo, each plus €1.70/mo IPv4. Published USD rates are $117.10 or $302.10 plus $1.90 IPv4. |
| Setup | $4.74 / $12.47 | $4.736667 / $12.47 | −$0.003333 / $0 | €49 / €129 once, divided by 12. Published USD setup is $59 / $149. |
| Local Postgres | $0 / $0 | $0 / $0 | $0 / $0 | Included RAID 1, sized from projected Work Bucket and submission relations. |
| R2 Standard, Audit Bundles | $1.24 / $4.03 | $0.259 / $1.147 | −$0.981 / −$2.883 | About 1.275 MB per Archive, weighted by measured Frame variant, across 12 cohorts. $0.0185 per billed GB-month. |
| R2 Standard, backups | $6.20 / $12.41 | $7.7515 / $15.503 | +$1.5515 / +$3.093 | About 419.091 / 838.183 GB retained at $0.0185 per billed GB-month. |
| R2 operations | $0 / $0 | $0 / $0 | $0 / $0 | GET and PUT per Archive plus reviewer reads and backup operations fit the shared allowance. $4.50 per billed million Class A and $0.36 per billed million Class B. |
| Jev | $40 / $100 | $40 / $100 | $0 / $0 | Spending ceilings. TypeSafe prices `jev-1.14.0` at $0.042 per million input tokens with free output. |
| Network | $0 / $0 | $0 / $0 | $0 / $0 | Included 1 Gbit/s unlimited uplink. R2 internet egress is free. |
| Proxy and TLS | $0 / $0 | $0 / $0 | $0 / $0 | Caddy on the same host and free Let's Encrypt certificates. Proxy CPU, RSS and traffic count in capacity. |
| Domain | $0.93 / $0.93 | $0.930833 / $0.930833 | +$0.000833 / +$0.000833 | $11.17/year for one `.com`, an explicit assumption dated 2026-12-16, divided by 12. |
| Email | $0 / $20 | $0 / $20 | $0 / $0 | Resend Free includes 3,000/month and 100/day. Pro is $20/month for 50,000. |
| **Amortized total** | **$167.95 / $450.28** | **$168.518 / $450.4908333** | **+$0.568 / +$0.2108333** | Exact totals are 84259/500 and 540589/1200 USD. |
| **Headroom at $300 / $500** | **$132.05 / $49.72** | **$131.482 / $49.5091667** | **−$0.568 / −$0.2108333** | Priced-host capacity remains open for both tiers. |

With the full setup charge in one cash month at modeled month-12 usage, normal totals **$220.6213333** with **$79.3786667** headroom. Peak totals **$587.6608333**, **$87.6608333 over** its ceiling. These are cash sensitivities at the same storage high water as the amortized totals.

Hetzner's current configurators identify the standard SKUs as `ROBOT_1719` and `ROBOT_1721`, with default IPv4 as `ROBOT_1266`. The prices above agree across the live configurator data and the June adjustment table. The priced SKUs have 8 and 16 physical cores, 64 and 128 GB DDR5, and 2 × 512 GB and 2 × 1.92 TB NVMe, respectively. Step 4 described the machines as ECC. The current `-1` SKUs have standard DDR5. The ECC AX102-3 configurator data lists €452.30/month before IPv4, which alone would exceed $500 at $1.16/EUR. The calculation uses the standard AX102-1 and keeps the specified larger peak host. [AX42 configurator](https://www.hetzner.com/dedicated-rootserver/ax42/configurator/) · [AX102 configurator](https://www.hetzner.com/dedicated-rootserver/ax102/configurator/) · [Live price data](https://www.hetzner.com/_resources/app/data/app/live_data_prices.json) · [Hetzner price adjustment, 2026-06-15](https://docs.hetzner.com/general/infrastructure-and-availability/price-adjustment/) · [AX SKU hardware, updated 2026-12-01](https://docs.hetzner.com/robot/dedicated-server/server-lines/ax-server/) · [IPv4 price, updated 2026-11-27](https://docs.hetzner.com/general/infrastructure-and-availability/ipv4-pricing/)

Cloudflare announced the Standard rate change on the pricing page updated **2026-12-15**. The forward model uses **$0.0185/GB-month** throughout the horizon. New or re-subscribed pay-as-you-go accounts switch on **2027-01-01** and existing pay-as-you-go accounts switch on **2027-03-15**. The former **$0.015/GB-month** appears as a short-term sensitivity. Storage and operations round up to whole GB-months and millions per account. The two buckets share the account's 10 GB-month, 1M Class A and 10M Class B monthly allowances. The model assumes a dedicated Standard account. It prices the combined storage once and allocates the resulting charge across the two ledger lines. R2 internet egress remains free. [Cloudflare R2 pricing](https://developers.cloudflare.com/r2/pricing/)

The registrar confirms at-cost billing and supplies no public exact `.com` price. The domain amount above is the carried-forward assumption. Jev is priced at configured limits. [Cloudflare Registrar .com pricing policy](https://www.cloudflare.com/application-services/products/registrar/buy-com-domains/) · [Resend pricing](https://resend.com/pricing) · [TypeSafe models](https://docs.typesafe.ai/models) · [Caddy](https://caddyserver.com/) · [Let's Encrypt](https://letsencrypt.org/about/)

## Break-even and sensitivity

The calculation starts with the Step 4 headroom and subtracts the sum of all repriced line deltas. For a break-even point, take the ceiling less all new non-storage charges and any extra charge for web or SSE. The maximum retained Archive GB is:

```text
10 + floor(remaining USD / 0.0185) − retained backup GB
```

The 10 GB term restores the one account allowance. The calculator reports the maximum average stored Archive bytes at the fixed 12-month volume and the remaining Archive GB over the measured scenario. The combinations show half, full and double the modeled page and SSE load with unchanged storage operations, plus explicit $10, $25 and $50 cost sensitivities at double load. Those amounts are hypothetical costs, and double load needs a capacity measurement. On the included uplink, traffic within demonstrated capacity has zero marginal transfer cost. More web or SSE traffic can exhaust host resources before reaching a bandwidth charge. A larger host or third-party proxy would consume headroom at its dated price upon remeasurement. The separate archive-size/retention sensitivity doubles retained Archive bytes with the same monthly submissions and backup policy. Longer database retention or a different backup policy also changes disk and backup demand and requires recalculating those lines.

In the peak projection, the storage break-even is 2,747.82 retained Archive GB at zero extra web/SSE cost. At double the modeled page and SSE workload, hypothetical extra costs of $10, $25 and $50/month reduce it to 2,206.82, 1,395.82 and 44.82 GB respectively. The modeled peak retains 71.09 Archive GB. The 19% Hetzner VAT sensitivity also exceeds $500, reaching $509.9437333/month at peak.
