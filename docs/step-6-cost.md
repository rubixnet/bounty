# Step 6 monthly hosting cost

The Step 4 model started at **$167.95/month** for **15,488 MAU and 109,759 logged hours/month**, leaving **$132.05** below $300. Its modeled peak started at **$450.28/month**, leaving **$49.72** below $500. The [Step 4 model](cost-model.md) preserves those historical figures.

The strict Ticket 28 calculation from the passing CI reports gives **$168.518/month normal** and **$450.490833333…/month peak** with amortized setup. Both price checks pass. Both capacity checks and both combined price-and-capacity results are false pending direct deployment and measurement on the priced tiers.

## Measured GitHub Actions run

Run 49804176530 passed all four Ticket 27 stages on revision `b36683a1ff16b1276c83c5e80430bde6e89b3212`. The strict calculation uses the 200 and 765 offered req/s reports from its 32-connection pool on the AMD EPYC 9V45 runner. Ingest p95 was 6.369 and 21.647 ms with zero errors. The earlier 16-connection run on AMD EPYC 7763 passed the first three stages and failed peak at 866.717 ms p95. The hardware change prevents attributing the full improvement to the pool. [Passing CI run](https://github.com/rubixnet/bounty/actions/runs/49804176530) · [Run history, both sets of raw hashes and resource measurements](mixed-load.md#ticket-27-run-history)

The saved strict result is `cost-49804176530.json` with SHA-256 `cd0e4f8077d41e3b02e57a7fcb34de058ad167b4263100a9a2b781cfc77e6131`. Re-running the command below reproduced those bytes. The result records `projection_only: false`, `stage.pass: true` and `price_pass: true` for both stages. Both `capacity.pass` and scenario `pass` are false. The priced-host report and deployment digests are null for both scenarios.

```sh
python3 scripts/monthly_cost.py \
  --revision b36683a1ff16b1276c83c5e80430bde6e89b3212 \
  --run-url https://github.com/rubixnet/bounty/actions/runs/49804176530 \
  --base "$ARTIFACT_DIR/mixed-load-7650ms.json" \
  --peak "$ARTIFACT_DIR/mixed-load-2000ms.json" > cost-49804176530.json
```

Set `ARTIFACT_DIR` to the extracted 32-connection artifact. The command exits **1** and writes the receipt because priced-host evidence is absent. The input digests are `75e635d329c8ef4a11dd756a04377785f2820dd25ef75f1d4033d5d1fdd5312d` for normal and `01a12f60c6bc8aa5b87813573239c91e65fe1c4e477174d4be0b052de145868c` for peak. [Four original JSON digests](mixed-load.md#raw-report-digests)

## Reproduce the projection

The historical 16-connection run supports the earlier price projection. Set `ARTIFACT_DIR` to that run’s extracted artifact and use the original JSON bytes. [Historical run and digests](mixed-load.md#raw-report-digests)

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

| Measured input or monthly projection from the 32-connection reports | Normal | Peak |
|---|---:|---:|
| Measured HTML body bytes/visit, landing / public profile / dashboard | 55,427 / 14,507 / 17,646 | 55,427 / 14,507 / 17,644.55 |
| Measured asset requests / asset bytes per visit | 8.0058 / 598,839.80 | 8.0051 / 598,837.10 |
| Page and asset requests/month, body GB | 3.890M, 271.310 | 15.561M, 1,085.236 |
| SSE opens and reconnects/month, live refreshes/connected second after initial refreshes | 5,760, 0.011648 | 23,040, 0.041836 |
| SSE body bytes/event, body bytes/snapshot | 11.25, 631 | 19.50, 631 |
| SSE and snapshot requests/month, body GB | 71,904, 0.046 | 913,599, 0.606 |
| Measured ingest body bytes/heartbeat, measured submission API body bytes/Audit Bundle | 5,414.69, 67,395.67 | 5,414.69, 67,395.67 |
| Estimated host requests/month, wire TB with backups | 7.271M, 1.288 | 19.805M, 3.135 |
| Verified Audit Bundles / mean compressed bytes | 6 / 1,274,864.5 | 6 / 1,274,834.17 |
| Month-12 stored objects / Audit Bundle GB | 18,585.6 / 23.694 | 55,756.8 / 71.081 |
| Measured Work Buckets / table and index bytes per Work Bucket | 6,686,366 / 1,497.809 | 6,686,654 / 1,497.781 |
| Measured submission relation bytes / Frame index bytes per Audit Bundle | 70,997.33 / 19,114.67 | 68,266.67 / 16,384 |
| Month-12 Postgres GB, including Frame indexes (GB) | 119.717, 0.355 | 122.202, 0.914 |
| Compressed dump GB, retained backup GB | 29.929, 419.010 | 59.859, 838.020 |
| Combined R2 storage GB, billed GB-month after allowance | 442.704, 433 | 909.101, 900 |
| Monthly R2 Class A / Class B operations including backups | 10,608.8 / 3,697.6 | 22,676.4 / 10,490.8 |

## Capacity screening

The receipt compares CI demand and projected storage against the advertised single-host limits. The numeric CPU, RAM, disk space, uplink and connection checks pass for both scenarios. Peak whole-host memory is an estimate from host counters after subtracting the generator. The process-tree RSS sums can count shared pages more than once. [Separate and synchronized Axum and Next.js measurements](mixed-load.md#passing-run-resource-measurements)

| Screen | Normal, AX42-1 in FSN1 | Peak, AX102-1 in FSN1 |
|---|---:|---:|
| CI host mean / peak CPU cores vs. physical core limit | 0.7205 / 3.7534 vs. 8 | 2.6816 / 3.9017 vs. 16 |
| CI host peak used RAM vs. advertised RAM (GB) | 1.572 vs. 64 | 1.639 vs. 128 |
| Month-12 database, disk demand and advertised RAID 1 capacity (GB) | 119.717, 199.647 vs. 512 | 122.202, 232.060 vs. 1,920 |
| CI largest sampled disk I/O rate (MB/s) | 263.29 | 107.33 |
| CI peak NIC / loopback (Mbit/s per direction) | 70.60 / 399.84 | 116.23 / 654.03 |
| One-hour backup upload allowance (Mbit/s) | 66.51 | 133.02 |
| Network demand incl. backup vs. included uplink (Mbit/s) | 466.35 vs. 1,000 | 787.05 vs. 1,000 |
| Axum pool vs. Postgres max connections in CI | 32 vs. 100 | 32 vs. 100 |
| Direct priced-host and matching deployment evidence | Pending | Pending |

The disk space estimate includes the projected database, 50 GB for OS/WAL/temporary work and a staged compressed dump. The uplink screen takes the larger per-direction NIC or loopback peak and adds the one-hour dump allowance. CI sampled mixed I/O and Axum’s loopback upstreams. Capacity sign-off still requires passing normal and peak measurements on the named hosts with the public edge proxy measured, deployment receipts for the provider SKU and region, usable RAID 1 space and included uplink, and SHA-256 digests tying those receipts to their reports. [Gate command and deployment inputs](#reproduce-the-gate)

## Dated prices and reconciliation

Checked **2026-12-16**. All figures are USD per month unless stated otherwise. The chosen deployment is Falkenstein (`FSN1`) with one primary IPv4 address. Use the Step 4 exchange-rate assumption of **$1.16/EUR** and an assumed tax rate of **0%**. The output also prices Hetzner's published USD rates and a 19% Hetzner VAT sensitivity. The billed currency and actual taxes depend on the payer. The setup charge occurs once at order time, is amortized over the first 12 months in the ceiling check, and drops out in steady state. At peak, the host, setup, Jev, domain and email alone cost $571.01 in the purchase month before storage and operations. The calculator also reports the month-12 modeled bill with the setup charge paid in full for comparison.

| Line | Step 4 normal / peak | Step 6 projection normal / peak | Delta normal / peak | Replacement quantity and price |
|---|---:|---:|---:|---|
| Dedicated host, IPv4 included | $114.84 / $300.44 | $114.84 / $300.44 | $0 / $0 | AX42-1 at €97.30/mo and AX102-1 at €257.30/mo, each plus €1.70/mo IPv4. Published USD rates are $117.10 or $302.10 plus $1.90 IPv4. |
| Setup | $4.74 / $12.47 | $4.736667 / $12.47 | −$0.003333 / $0 | €49 / €129 once, divided by 12. Published USD setup is $59 / $149. |
| Local Postgres | $0 / $0 | $0 / $0 | $0 / $0 | Included RAID 1, sized from projected Work Bucket and submission relations. |
| R2 Standard, Audit Bundles | $1.24 / $4.03 | $0.259 / $1.147 | −$0.981 / −$2.883 | About 1.275 MB per Archive, weighted by measured Frame variant, across 12 cohorts. $0.0185 per billed GB-month. |
| R2 Standard, backups | $6.20 / $12.41 | $7.7515 / $15.503 | +$1.5515 / +$3.093 | About 419.010 / 838.020 GB retained at $0.0185 per billed GB-month. |
| R2 operations | $0 / $0 | $0 / $0 | $0 / $0 | GET and PUT per Archive plus reviewer reads and backup operations fit the shared allowance. $4.50 per billed million Class A and $0.36 per billed million Class B. |
| Jev | $40 / $100 | $40 / $100 | $0 / $0 | Spending ceilings. TypeSafe prices `jev-1.14.0` at $0.042 per million input tokens with free output. |
| Network | $0 / $0 | $0 / $0 | $0 / $0 | Included 1 Gbit/s unlimited uplink. R2 internet egress is free. |
| Proxy and TLS | $0 / $0 | $0 / $0 | $0 / $0 | Caddy on the same host and free Let's Encrypt certificates. Proxy CPU, RSS and traffic count in capacity. |
| Domain | $0.93 / $0.93 | $0.930833 / $0.930833 | +$0.000833 / +$0.000833 | $11.17/year for one `.com`, an explicit assumption dated 2026-12-16, divided by 12. |
| Email | $0 / $20 | $0 / $20 | $0 / $0 | Resend Free includes 3,000/month and 100/day. Pro is $20/month for 50,000. |
| **Amortized total** | **$167.95 / $450.28** | **$168.518 / $450.4908333** | **+$0.568 / +$0.2108333** | Exact totals are 84259/500 and 540589/1200 USD. |
| **Headroom at $300 / $500** | **$132.05 / $49.72** | **$131.482 / $49.5091667** | **−$0.568 / −$0.2108333** | Priced-host capacity remains open for both tiers. |

Charging the full setup fee in one cash month at modeled month-12 usage gives **$220.621333333…** normal with **$79.378666666…** headroom and **$587.660833333…** peak, **$87.660833333… over** the $500 ceiling. The exact cash totals are **82733/375 USD** and **705193/1200 USD**. The cash scenario keeps the same month-12 storage high water as the amortized comparison and replaces the monthly setup share with the full charge of $56.84 or $149.64.

Hetzner's current configurators identify the standard SKUs as `ROBOT_1719` and `ROBOT_1721`, with default IPv4 as `ROBOT_1266`. The live configurator data reports the prices above for FSN1. The priced SKUs have 8 and 16 physical cores, 64 and 128 GB DDR5, and 2 × 512 GB and 2 × 1.92 TB NVMe, respectively. Step 4 described the machines as ECC. The current `-1` SKUs have standard DDR5. The ECC AX102-3 configurator data lists €452.30/month before IPv4, which alone would exceed $500 at $1.16/EUR. The calculation uses the standard AX102-1 and keeps the specified larger peak host. [AX42 configurator](https://www.hetzner.com/dedicated-rootserver/ax42/configurator/) · [AX102 configurator](https://www.hetzner.com/dedicated-rootserver/ax102/configurator/) · [Live price data](https://www.hetzner.com/_resources/app/data/app/live_data_prices.json) · [AX SKU hardware, updated 2026-12-01](https://docs.hetzner.com/robot/dedicated-server/server-lines/ax-server/) · [IPv4 price, updated 2026-11-27](https://docs.hetzner.com/general/infrastructure-and-availability/ipv4-pricing/)

Cloudflare announced the Standard rate change on the pricing page updated **2026-12-15**. The forward model uses **$0.0185/GB-month** throughout the horizon. New or re-subscribed pay-as-you-go accounts switch on **2027-01-01** and existing pay-as-you-go accounts switch on **2027-03-15**. The former **$0.015/GB-month** appears as a short-term sensitivity. Storage and operations round up to whole GB-months and millions per account. The two buckets share the account's 10 GB-month, 1M Class A and 10M Class B monthly allowances. The model assumes a dedicated Standard account. It prices the combined storage once and allocates the resulting charge across the two ledger lines. R2 internet egress remains free. [Cloudflare R2 pricing](https://developers.cloudflare.com/r2/pricing/)

The registrar confirms at-cost billing and supplies no public exact `.com` price. The domain amount above is the carried-forward assumption. Jev is priced at configured limits. [Cloudflare Registrar .com pricing policy](https://www.cloudflare.com/application-services/products/registrar/buy-com-domains/) · [Resend pricing](https://resend.com/pricing) · [TypeSafe models](https://docs.typesafe.ai/models) · [Caddy](https://caddyserver.com/) · [Let's Encrypt](https://letsencrypt.org/about/)

## Break-even and sensitivity

The calculation starts with the Step 4 headroom and subtracts the sum of all repriced line deltas. For a break-even point, take the ceiling less all new non-storage charges and any extra charge for web or SSE. The maximum retained Archive GB is:

```text
10 + floor(remaining USD / 0.0185) − retained backup GB
```

The 10 GB term restores the one account allowance. The calculator reports the maximum average stored Archive bytes at the fixed 12-month volume and the remaining Archive GB over the measured scenario. The combinations show half, full and double the modeled page and SSE load with unchanged storage operations, plus explicit $10, $25 and $50 cost sensitivities at double load. Those amounts are hypothetical costs, and double load needs a capacity measurement. On the included uplink, traffic within demonstrated capacity has zero marginal transfer cost. More web or SSE traffic can exhaust host resources before reaching a bandwidth charge. A larger host or third-party proxy would consume headroom at its dated price upon remeasurement. The separate archive-size/retention sensitivity doubles retained Archive bytes with the same monthly submissions and backup policy. Longer database retention or a different backup policy also changes disk and backup demand and requires recalculating those lines.

In the peak projection, the storage break-even is 2,747.98 retained Archive GB at zero extra web/SSE cost. At double the modeled page and SSE workload, hypothetical extra costs of $10, $25 and $50/month reduce it to 2,206.98, 1,395.98 and 44.98 GB respectively. The modeled peak retains 71.08 GB of Audit Bundles. The 19% Hetzner VAT sensitivity also exceeds $500, reaching $509.9437333/month at peak.
