# Step 6 monthly hosting cost

The Step 4 model started at **$167.95/month** for **15,488 MAU and 109,759 logged hours/month**, leaving **$132.05** below $300. Its modeled peak started at **$450.28/month**, leaving **$49.72** below $500. The [Step 4 model](cost-model.md) preserves those historical figures.

**Evidence pending.** The first full-scale run at `2746fc0e4aa8e09485fe269082e023edf16dbf31` stopped during S3 readiness before measurement. The rerun at `b36683a1ff16b1276c83c5e80430bde6e89b3212` reached the mixed-load ladder. Both scenario totals, line deltas, remaining headroom and capacity verdicts are pending. Attach the raw normal and peak reports and the calculator JSON to the build revision and run URL. Supplement them with the corresponding priced-host reports and deployment details for capacity sign-off. [First run](https://github.com/rubixnet/bounty/actions/runs/49779082820) · [Rerun](https://github.com/rubixnet/bounty/actions/runs/49800423406)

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

Omit the priced-host reports and deployment details to produce a cost projection and provisional capacity screening from the CI reports. Exit 0 requires both exact totals at or under their ceilings, the corresponding deployment details and both priced-host capacity checks to pass. Exit 1 emits the calculation with a failed price or capacity check. Exit 2 rejects absent, invalid, incomplete or failing stage evidence, and invalid deployment details. The result includes the run URL, build revision, SHA-256 of every consumed file, and old, new and delta values by line. The input checks cover the exact stage, ingest rounds and request counts, the three page types, each SSE subscriber, the six stored objects and their Frame variants, Postgres relation and index bytes, and the synchronized resource measurements. Computation uses exact rational arithmetic on decimal inputs, including the setup and domain divisions by 12. The result includes an exact rational for each total and decimal strings for display. Cloudflare usage rounding is applied as part of the bill before comparing the exact monthly totals.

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

## Dated prices and reconciliation

Checked **2026-12-16**. All figures are USD per month unless stated otherwise. The chosen deployment is Falkenstein (`FSN1`) with one primary IPv4 address. Use the Step 4 exchange-rate assumption of **$1.16/EUR** and an assumed tax rate of **0%**. The output also prices Hetzner's published USD rates and a 19% Hetzner VAT sensitivity. The billed currency and actual taxes depend on the payer. The setup charge occurs once at order time, is amortized over the first 12 months in the ceiling check, and drops out in steady state. At peak, the host, setup, Jev, domain and email alone cost $571.01 in the purchase month before storage and operations. The calculator also reports the month-12 modeled bill with the setup charge paid in full for comparison.

| Line | Step 4 normal / peak | Replacement quantity and price |
|---|---:|---|
| Dedicated host, IPv4 included | $114.84 / $300.44 | AX42-1, €97.30/mo plus €1.70/mo IPv4, and AX102-1, €257.30/mo plus the same IPv4. The converted charges remain $114.84 / $300.44. Published USD rates are $117.10 or $302.10 plus $1.90 IPv4. |
| Setup | $4.74 / $12.47 | €49 / €129 once, divided by 12, or approximately $4.74 / $12.47 per month at the modeled conversion. Published USD setup is $59 / $149. |
| Local Postgres | $0 / $0 | Measured Work Bucket and submission table and index bytes projected into included RAID 1 space. |
| R2 Standard, Audit Bundles | $1.24 / $4.03 | Replace 5 MB/bundle with measured stored Archive bytes weighted by Frame variant, across 12 monthly cohorts. $0.0185 per billed GB-month. |
| R2 Standard, backups | $6.20 / $12.41 | Postgres growth including Frame indexes feeds the backup estimate. $0.0185 per billed GB-month. |
| R2 operations | $0 / $0 | Measured GET and PUT per Archive plus reviewer reads and backup operations. $4.50 per billed million Class A and $0.36 per billed million Class B. |
| Jev | $40 / $100 | Keep the configured spending ceilings. TypeSafe prices `jev-1.14.0` at $0.042 per million input tokens with free output. |
| Network | $0 / $0 | Host traffic on the included 1 Gbit/s unlimited uplink. R2 internet egress is free. |
| Proxy and TLS | $0 / $0 | Caddy on the same host and free Let's Encrypt certificates. Proxy CPU, RSS and traffic count in capacity. |
| Domain | $0.93 / $0.93 | $11.17/year for one `.com`, an explicit assumption dated 2026-12-16, divided by 12. |
| Email | $0 / $20 | Resend Free includes 3,000/month and 100/day. Pro is $20/month for 50,000. |
| **Total / headroom** | **$167.95 / $450.28** | **Pending measured inputs.** |

Hetzner's current configurators identify the standard SKUs as `ROBOT_1719` and `ROBOT_1721`, with default IPv4 as `ROBOT_1266`. The prices above agree across the live configurator data and the June adjustment table. The priced SKUs have 8 and 16 physical cores, 64 and 128 GB DDR5, and 2 × 512 GB and 2 × 1.92 TB NVMe, respectively. Step 4 described the machines as ECC. The current `-1` SKUs have standard DDR5. The ECC AX102-3 configurator data lists €452.30/month before IPv4, which alone would exceed $500 at $1.16/EUR. The calculation uses the standard AX102-1 and keeps the specified larger peak host. [AX42 configurator](https://www.hetzner.com/dedicated-rootserver/ax42/configurator/) · [AX102 configurator](https://www.hetzner.com/dedicated-rootserver/ax102/configurator/) · [Live price data](https://www.hetzner.com/_resources/app/data/app/live_data_prices.json) · [Hetzner price adjustment, 2026-06-15](https://docs.hetzner.com/general/infrastructure-and-availability/price-adjustment/) · [AX SKU hardware, updated 2026-12-01](https://docs.hetzner.com/robot/dedicated-server/server-lines/ax-server/) · [IPv4 price, updated 2026-11-27](https://docs.hetzner.com/general/infrastructure-and-availability/ipv4-pricing/)

Cloudflare announced the Standard rate change on the pricing page updated **2026-12-15**. The forward model uses **$0.0185/GB-month** throughout the horizon. New or re-subscribed pay-as-you-go accounts switch on **2027-01-01** and existing pay-as-you-go accounts switch on **2027-03-15**. The former **$0.015/GB-month** appears as a short-term sensitivity. Storage and operations round up to whole GB-months and millions per account. The two buckets share the account's 10 GB-month, 1M Class A and 10M Class B monthly allowances. The model assumes a dedicated Standard account. It prices the combined storage once and allocates the resulting charge across the two ledger lines. R2 internet egress remains free. [Cloudflare R2 pricing](https://developers.cloudflare.com/r2/pricing/)

The registrar confirms at-cost billing and supplies no public exact `.com` price. The domain amount above is the carried-forward assumption. Jev is priced at configured limits. [Cloudflare Registrar .com pricing policy](https://www.cloudflare.com/application-services/products/registrar/buy-com-domains/) · [Resend pricing](https://resend.com/pricing) · [TypeSafe models](https://docs.typesafe.ai/models) · [Caddy](https://caddyserver.com/) · [Let's Encrypt](https://letsencrypt.org/about/)

## Break-even and sensitivity

The calculation starts with the Step 4 headroom and subtracts the sum of all repriced line deltas. For a break-even point, take the ceiling less all new non-storage charges and any extra charge for web or SSE. The maximum retained Archive GB is:

```text
10 + floor(remaining USD / 0.0185) − retained backup GB
```

The 10 GB term restores the one account allowance. The calculator reports the maximum average stored Archive bytes at the fixed 12-month volume and the remaining Archive GB over the measured scenario. The combinations show half, full and double the modeled page and SSE load with unchanged storage operations, plus explicit $10, $25 and $50 cost sensitivities at double load. Those amounts are hypothetical costs, and double load needs a capacity measurement. On the included uplink, traffic within demonstrated capacity has zero marginal transfer cost. More web or SSE traffic can exhaust host resources before reaching a bandwidth charge. A larger host or third-party proxy would consume headroom at its dated price upon remeasurement. The separate archive-size/retention sensitivity doubles retained Archive bytes with the same monthly submissions and backup policy. Longer database retention or a different backup policy also changes disk and backup demand and requires recalculating those lines.
