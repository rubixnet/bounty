# Step 6 mixed-load evidence

The [load workflow](../.github/workflows/load.yml) builds the release Rust binaries and packages the production Next.js standalone app. It runs four stages on one Linux runner with real Postgres 17 and versitygw. Use the workflow and its revision-specific raw artifact for the official measurements. A run of the local smoke test verifies the workload wiring.

## Workload

| Offered ingest requests per second | Heartbeat interval | Page visits per second | Owner SSE clients |
| ---: | ---: | ---: | ---: |
| 100 | 15.3 s | 2 | 24 |
| 200 | 7.65 s | 2 | 24 |
| 400 | 3.825 s | 8 | 96 |
| 765 | 2 s | 8 | 96 |

Every stage starts from a clone of the same 15,488-account, 15,488-device database with roughly 6.6 million seeded Work Buckets. The 1,530 ingest devices follow the Step 4 phase function, replay the same offline backlog mix and run ten paced and two synchronized rounds. The last six devices have empty histories at stage start and submit signed Audit Bundles using live Anchors. Owner and submission traffic runs alongside the ingest ladder and has separate counters. The public profile and dashboard hit real projections. Every visit fetches server-rendered HTML and its same-origin Next.js assets with a cold client cache. Owner streams get a refresh after a heartbeat, disconnect across another heartbeat, reconnect and read the expected totals. The workload checks Human Active Time, Credited Time and Agent Compute Time in each owner snapshot.

Two archives of each Frame mix are submitted per stage. Each archive covers 30 Sealed Windows with 45 Frame Records. The mixes have all Frames available, roughly one-quarter owner redactions, and both owner redactions and genuinely expired Frames. The generated source corpus depicts synthetic editor, terminal and documentation screens. Thirty-six WebPs use the default 720 px target height and a nominal quality of 15. Nine use 900 px and quality 50. These are reproducible sizing fixtures. Reported Frame bytes measure the generated corpus and should be used with the archive sizes and explicit retention assumptions.

Clients use the Axum origin for API requests, HTML, assets, SSE and signed uploads. The fixture binary mounts the production Traction router and adds a path for the fixture bucket on the same Axum listener. It relays signed PUT and GET requests to loopback versitygw. The relay records methods, statuses and body bytes. Its CPU and memory are included in the Axum tree. It preserves the signed authority and exact length. The GitHub eligibility recheck uses the repository's loopback GitHub fixture. Completion goes through production verification and heuristic triage. Assertions compare the accepted SHA-256, submitted state, audit and per-state Frame index in Postgres with the upload, then check the physical object bytes and the observed S3 operations. Each Frame with pixels is inside its archive.

## Reading the artifact

- Ingest p95 uses realtime and backlog requests, with synchronized bursts reported separately. Every heartbeat must succeed, ingest p95 must be below 50 ms and Axum's peak RSS must be below 512 MiB. Stages also fail on a page, asset, SSE, archive, storage or required resource measurement failure.
- HTTP traffic figures are body bytes received or sent at the public origin. The S3 relay operations show the object traffic separately. SSE bytes include protocol fields and keepalives within the response body. Host NIC counters include headers, transport and background traffic. Loopback aggregates internal hops as well as public fixture traffic.
- Resource samples share a 200 ms clock. Process RSS is summed within each tree and then across Axum and Next.js at each sample before taking the combined peak. Shared pages may be counted in multiple processes. Process CPU values are the user and system ticks observed since the preceding sample. Very short-lived processes can exit between samples. Raw host counters include Postgres, the proxy and S3. The host demand estimate subtracts the tracked generator CPU and RSS. Kernel and cache costs remain in the host totals. Resources cover paced work, bursts and the drain of outstanding web and submission work.
- Postgres gives database bytes and per-relation table and index bytes, grouped by partitioned parent. Its settings accompany the server pool limit and process file limits. Frame counts and actual object counts and sizes are reported per archive or stage. Workload settings, runner details, build revision and the captured units travel with each stage.

## Ticket 27 run history

| CI run | Build revision | Runner CPU and Axum Postgres pool | Outcome |
|---|---|---|---|
| [49779082820][readiness-run] | `2746fc0e4aa8e09485fe269082e023edf16dbf31` | — | Stopped at S3 readiness before the ladder. |
| [49800423406][load-16] | `b36683a1ff16b1276c83c5e80430bde6e89b3212` | AMD EPYC 7763, 16 connections | 100, 200 and 400 passed. 765 failed the ingest p95 limit. |
| [49804176530][load-32] | `b36683a1ff16b1276c83c5e80430bde6e89b3212` | AMD EPYC 9V45, 32 connections | All four stages passed. |
| [49825564833][load-release] attempt 1 | `9d6a508d8fd3314fe2b4798b93b5a8488d81e13c` | Intel Xeon Platinum 8573C, 32 connections | 100, 200 and 400 passed. At 765, ingest p95 was 381.798 ms, pool acquisition p95 was 104.221 ms and Axum peak RSS was 159.234 MiB. Zero ingest errors and all mixed sub-checks passed. |
| [49825564833][load-release-2] attempt 2 | `9d6a508d8fd3314fe2b4798b93b5a8488d81e13c` | AMD EPYC 9V74, 32 connections | Ingest p95 was 114.083, 86.758, 204.084 and 261.515 ms on the four stages. Zero ingest errors and all mixed sub-checks passed. |

At `b36683a`, both ladders recorded 15,940 paced requests (including backlog) and 3,060 synchronized burst requests per stage, with zero ingest errors and passing mixed sub-checks. The 32-connection runner exposed four logical CPUs and 16.76 GB RAM. At 765 offered req/s, pool acquisition p95 fell from 325.416 to 1.182 ms and aggregate paced ingest p95 fell from 866.717 to 21.647 ms. Both the CPU model and pool limit changed between those runs. The two release-revision attempts missed the peak gate on different runners. At 100 req/s on the second attempt, Postgres transaction p95 was 111.161 ms and pool acquisition p95 was 0.149 ms. Measure both workloads on the priced deployment before approving capacity.

| Offered ingest req/s | 16 connections, paced / all req/s | 16 connections, ingest / pool p95 (ms) | 16 connections, Axum peak RSS (MiB) and result | 32 connections, paced / all req/s | 32 connections, ingest / pool p95 (ms) | 32 connections, Axum peak RSS (MiB) and result |
|---:|---:|---:|---|---:|---:|---|
| 100 | 92.659 / 110.447 | 7.624 / 0.215 | 132.207, pass | 93.645 / 111.622 | 7.518 / 0.122 | 142.020, pass |
| 200 | 181.436 / 216.266 | 8.506 / 0.262 | 137.500, pass | 184.840 / 220.323 | 6.369 / 0.140 | 135.164, pass |
| 400 | 343.057 / 408.913 | 19.392 / 1.154 | 145.207, pass | 360.187 / 429.332 | 9.834 / 0.240 | 152.777, pass |
| 765 | 524.258 / 624.900 | 866.717 / 325.416 | 161.449, fail | 647.815 / 772.176 | 21.647 / 1.182 | 149.969, pass |

Rates divide the paced count or paced-plus-burst count by the full ingest interval. The 50 ms gate combines realtime and backlog samples across the paced rounds. At 765 offered req/s on the passing run, paced p99 was 193.339 ms, realtime p95 was 13.530 ms, backlog p95 was 247.952 ms and the separately reported burst p95 was 938.562 ms.

### Peak latency diagnosis

The `b36683a..9d6a508` changes leave the Anchor handler, SQL and migrations, load driver, and production Next.js pages unchanged. The production server changes in that range render findings on the Reviewer submission page, which the load driver never requests. The runs below used four logical CPUs, a 32-connection Axum pool, the same Postgres 17 image and recorded settings, and the same offered workload.

| Peak report | Ingest p95 (ms) | Postgres transaction p95 (ms) | Pool acquire p95 (ms) | Mean Postgres CPU cores | Mean Next.js CPU cores | Host samples at least 95% active |
|---|---:|---:|---:|---:|---:|---:|
| [`b36683a`, EPYC 9V45][load-32] | 21.647 | 17.158 | 1.182 | 1.264 | 0.148 | 12 / 125 |
| [`9d6a508`, Xeon 8573C][load-release] | 381.798 | 50.645 | 104.221 | 1.674 | 0.192 | 50 / 134 |
| [`9d6a508`, EPYC 9V74][load-release-2] | 261.515 | 59.895 | 66.564 | 1.507 | 0.159 | 36 / 137 |
| [`6c7d1d7`, Xeon 8573C][load-candidate] | 38.881 | 27.039 | 2.071 | 1.382 | 0.159 | 24 / 127 |

Host activity is the change in active ticks divided by the change in total ticks between consecutive 200 ms samples. At 100 offered req/s on attempt 2, transaction p95 was already 111.161 ms while pool acquisition p95 was 0.149 ms. At peak the slow transactions coincided with both higher host saturation and long waits for a free connection. The later candidate passed the same gate on the same Xeon model with the same ingest code. This points to runner-dependent Postgres slowdown amplified by connection-pool queueing. The artifacts lack Postgres wait events and per-request timing correlation, so the relative effects of scheduling, I/O and locks within transactions remain unmeasured.

### Raw report digests

Both artifacts share the name `mixed-load-evidence-b36683a1ff16b1276c83c5e80430bde6e89b3212`. GitHub lists artifact ID `17003666139` for the 16-connection run with ZIP SHA-256 `c3a34daf745e43eebca98caca67e8005041f90dcbd51c2346d9c4dd4f1593a4a`, and `17005650284` for the 32-connection run with ZIP SHA-256 `5704fea78c9d893b5465a8687884fea695c36cfdf0684a8f0772be37f8e4ae35`. The table hashes the original extracted JSON files. [16-connection artifact listing][load-16] · [32-connection artifact listing][load-32]

| Raw report | SHA-256, 16 connections | SHA-256, 32 connections |
|---|---|---|
| `mixed-load-15300ms.json` | `abd00f3e74581615b3617863ccef50d4c0795f4ab69f1c5399502a82ee39f5d7` | `7e571289c414ebd1e8298463975aa62f562ce3d75f9753796eab3f384e156e77` |
| `mixed-load-7650ms.json` | `41a1b9a7c0c3d8f87c5363dcaa16c2281f16f6f6afd34c477a5aba99ee2db738` | `75e635d329c8ef4a11dd756a04377785f2820dd25ef75f1d4033d5d1fdd5312d` |
| `mixed-load-3825ms.json` | `f8ce4a570a89b7893cb132e24e7163b2f5d5be85c11e6b9a6c9b98da1a076807` | `8b522e8edf1b10cba324c870d54e9794022d62f28cf01d73a262d55960a12888` |
| `mixed-load-2000ms.json` | `be420795deadd707fae2cd2656f013585dde7a26f26e6d8961dc92e4f9ed755a` | `01a12f60c6bc8aa5b87813573239c91e65fe1c4e477174d4be0b052de145868c` |

### Passing run resource measurements

RSS entries are arithmetic mean / sampled peak in MiB. CPU entries are cumulative CPU seconds followed by mean / sampled peak in cores. Combined peaks come from the synchronized sums at each 200 ms sample.

| Offered ingest req/s | Axum RSS | Next.js RSS | Axum + Next.js RSS | Axum CPU | Next.js CPU | Axum + Next.js CPU |
|---:|---:|---:|---:|---:|---:|---:|
| 100 | 46.39 / 142.02 | 144.44 / 155.93 | 190.83 / 293.46 | 14.77, 0.08665 / 1.15121 | 5.29, 0.03104 / 0.50168 | 20.06, 0.11769 / 1.35412 |
| 200 | 44.23 / 135.16 | 138.03 / 150.05 | 182.26 / 284.11 | 14.76, 0.17072 / 1.20066 | 3.14, 0.03632 / 0.54846 | 17.90, 0.20704 / 1.35370 |
| 400 | 58.52 / 152.78 | 155.51 / 163.84 | 214.04 / 312.28 | 15.37, 0.34498 / 1.30638 | 5.66, 0.12704 / 0.54851 | 21.03, 0.47202 / 1.59183 |
| 765 | 68.06 / 149.97 | 153.50 / 163.83 | 221.56 / 312.85 | 15.23, 0.61296 / 1.44589 | 3.67, 0.14771 / 0.59865 | 18.90, 0.76066 / 1.55346 |

| Observed input | Normal, 200 offered req/s | Peak, 765 offered req/s |
|---|---:|---:|
| Whole host excluding generator, mean / peak CPU cores | 0.7205 / 3.7534 | 2.6816 / 3.9017 |
| Whole host excluding generator, peak used RAM (GB) | 1.572 | 1.639 |
| Largest sampled disk device rate (MB/s) | 263.29 | 107.33 |
| Peak NIC / loopback (Mbit/s per direction) | 70.60 / 399.84 | 116.23 / 654.03 |
| Axum pool / Postgres max connections | 32 / 100 | 32 / 100 |
| Observed SSR visits, visits/s | 173, 2.005 | 197, 7.991 |
| Asset requests / response body bytes | 1,385 / 103,599,285 | 1,577 / 117,970,909 |
| Landing / dashboard / public profile / asset p95 (ms) | 51.199 / 101.111 / 62.841 / 42.897 | 70.985 / 298.685 / 235.677 / 43.943 |
| SSE connected seconds, opens including reconnects / reconnects | 2,060.399, 48 / 24 | 2,294.655, 192 / 96 |
| SSE refreshes / keepalives, stream / snapshot body bytes | 72 / 120, 2,160 / 45,432 | 288 / 96, 7,488 / 181,728 |
| SSE update-to-refresh / update-to-totals / reconnect-to-totals p95 (ms) | 17.957 / 29.731 / 10.609 | 270.753 / 410.872 / 183.703 |
| Stored Audit Bundle bytes, total / mean | 7,649,187 / 1,274,864.5 | 7,649,005 / 1,274,834.17 |
| Postgres database bytes, `submission_frames` table / index bytes | 10,046,420,659, 81,920 / 114,688 | 10,046,674,611, 81,920 / 98,304 |

Each passing stage verified six stored Audit Bundles, six PUTs and six GETs. The ranges below cover two samples per mix in each of the two pricing stages. Each bundle has 45 Frame Records. The equally weighted mix redacts 15.56% and expires 6.67% of Frame slots.

| Frame mix | Available / redacted / expired | Compressed Audit Bundle bytes | Included WebP bytes per bundle | Omitted WebP bytes, redacted / expired |
|---|---:|---:|---:|---:|
| All available | 45 / 0 / 0 | 1,638,964–1,639,173 | 1,638,786 | 0 / 0 |
| Owner redactions | 33 / 12 / 0 | 1,195,887–1,196,059 | 1,188,566 | 450,220 / 0 |
| Owner redactions and expiry | 27 / 9 / 9 | 989,429–989,677 | 981,132 | 331,810 / 325,844 |

The CI run used Axum as the entry point with loopback upstreams and no separate public edge. Direct measurements on the two priced tiers, including mixed disk I/O and the public edge, are still required for cost sign-off. [Capacity screening](step-6-cost.md#capacity-screening)

### Linux mixed load on 2026-12-19

[Run 50460288263](https://github.com/rubixnet/bounty/actions/runs/50460288263) exercised `ce3ed9b22e12252ac75e1a5adf4682221ee5f869` on Linux x86-64. All four reports passed. Each stage recorded 15,940 paced requests including backlog and 3,060 burst requests. The p95 column excludes the synchronized bursts. The achieved paced rate uses the full ingest interval.

| Offered req/s | Achieved paced req/s | Ingest p95 (ms) | Axum peak RSS (MiB) | Errors |
| ---: | ---: | ---: | ---: | ---: |
| 100 | 93.694 | 4.878 | 142.617 | 0 |
| 200 | 185.179 | 5.385 | 141.289 | 0 |
| 400 | 360.759 | 7.049 | 155.293 | 0 |
| 765 | 660.641 | 19.110 | 143.844 | 0 |

At 765 offered req/s, realtime p95 was 10.696 ms, backlog p95 was 122.296 ms and burst p95 was 914.508 ms. The [raw archive](https://github.com/rubixnet/bounty/actions/runs/50460288263/artifacts/17299471241) has SHA-256 `7a3471f928d298b04b3ecbee19e4baf5b1e6b8765533e750df7383db0979bb95`. The runner results apply to this revision only. The subsequent Workbench changes and the public deployment still need separate measurements.

| Report | SHA-256 |
| --- | --- |
| `mixed-load-15300ms.json` | `288d10799ee7f3dfb855f088b04474985b962dba7ba72ae867e5f9d6f2aab5f8` |
| `mixed-load-7650ms.json` | `99eafbc2af49bc98d03b257a42208ce8f0011eda8b61b05c7d8a5e80319b1e6e` |
| `mixed-load-3825ms.json` | `38695eb4ff95a0e04c1d2cf23db2469d33198f128fda15426645d377aa5a1ff6` |
| `mixed-load-2000ms.json` | `30d5a5bbdb816de9cb4177c3c3dc02800a8b8d121122e6e1dc8cedbc898b4b74` |

## Linux WAL placement comparison

The scheduled ladder and the manual dispatch default use 32 server pool connections. Manual dispatch also accepts 8 and 16. The production server pool default remains 16. The load workflow still uses its PostgreSQL 17 service and pinned Versity store.

On December 25, 2026 UTC, the public-profile fixture refresh was tested as uncommitted work based on `fa364811293f3919ac0b4eefde779de04b90d197`. The comparison used one Debian arm64 guest with four CPUs, 9 GiB RAM, PostgreSQL 17.12, and the exact pinned Linux arm64 Versity executable with its POSIX backend. Both Axum and the generator used soft and hard open-file limits of 65,536. An earlier attempt at a 1,024 soft limit failed during the 1,530-client bursts and lost resource samples. The corrected runs used the same optimized binary and all original workload, resource and correctness gates.

| Offered ingest req/s | Btrfs WAL, 16 connections p95 (ms) | Btrfs WAL, 32 connections p95 (ms) | ext4 WAL, 16 connections p95 (ms) | ext4 WAL, 32 connections p95 (ms) |
|---:|---:|---:|---:|---:|
| 100 | 27.027 | 27.962 | 9.323 | 9.285 |
| 200 | 29.044 | 31.332 | 11.420 | 13.485 |
| 400 | **332.911** | **804.421** | 16.429 | 15.778 |
| 765 | **504.583** | 45.478 | **83.624** | 15.234 |

Bold values missed the under-50 ms ingest gate. All four corrected ladders had zero ingest, web, SSE and storage errors. The ext4 WAL ladder at 32 connections passed every stage, with peak Axum RSS of 143.492 MiB. At 400 req/s with Btrfs WAL and 32 connections, PostgreSQL repeatedly had all 32 pool connections waiting on WAL, and pool acquisition p95 was 120.902 ms. The ext4 WAL run reduced it to 0.069 ms at that load. The guest's one-write `pg_test_fsync` probe measured 7.830–8.069 ms for `fdatasync` on Btrfs and 4.044–4.113 ms on ext4. PostgreSQL data stayed on Btrfs while the comparison moved WAL to the guest's ext4 disk. A guest kernel fault interrupted the first ext4 attempt during seeding. The completed comparison retained the same settings after recovery.

### Reproduce and verify durability

On an isolated Linux fixture, put `TRACTION_FIXTURE_DATA_ROOT` and `TRACTION_FIXTURE_WAL_ROOT` on the filesystems to compare. Use writable roots with physical space for the database template, a full stage clone and WAL. A sparse disk's virtual free space needs a separate physical-space check. The example starts a fresh fixture cluster on an unused loopback port. Use the same dedicated shell for setup, probes, both ladders and shutdown. Use the same PostgreSQL version, data filesystem, server settings, package, Frames and optimized binary in both runs. For the baseline, use a WAL root on the same filesystem as the data root.

```sh
set -eu
pg_bin=$(pg_config --bindir)
pg_data=$(mktemp -d "${TRACTION_FIXTURE_DATA_ROOT:?}/pg-data.XXXXXX")
pg_wal=$(mktemp -d "${TRACTION_FIXTURE_WAL_ROOT:?}/pg-wal.XXXXXX")
pg_run=$(mktemp -d)
fixture_port=${TRACTION_FIXTURE_PG_PORT:-5432}
fixture_url="postgres://postgres:postgres@127.0.0.1:$fixture_port/postgres"
printf '%s\n' postgres > "$pg_run/password"
"$pg_bin/initdb" -D "$pg_data" --waldir="$pg_wal" --username=postgres \
  --auth-local=trust --auth-host=scram-sha-256 --pwfile="$pg_run/password"
rm "$pg_run/password"
"$pg_bin/pg_ctl" -D "$pg_data" -l "$pg_run/postgres.log" \
  -o "-h 127.0.0.1 -p $fixture_port -k $pg_run -c track_io_timing=on -c track_wal_io_timing=on" \
  -w start
trap '
  pg_status=$?
  "$pg_bin/pg_ctl" -D "$pg_data" -m fast -w stop || :
  exit "$pg_status"
' 0
findmnt -T "$pg_data" -o TARGET,SOURCE,FSTYPE,OPTIONS
findmnt -T "$(readlink -f "$pg_data/pg_wal")" -o TARGET,SOURCE,FSTYPE,OPTIONS
durability=$(psql -XAt "$fixture_url" -v ON_ERROR_STOP=1 -c \
  "SELECT current_setting('fsync') || '|' || current_setting('synchronous_commit') || '|' ||
          current_setting('full_page_writes') || '|' || current_setting('wal_sync_method')")
printf '%s\n' "$durability"
test "$durability" = 'on|on|on|fdatasync'
```

Probe both target filesystems outside the measurement window.

```sh
data_probe=$(mktemp -d "$TRACTION_FIXTURE_DATA_ROOT/pg-sync.XXXXXX")
wal_probe=$(mktemp -d "$TRACTION_FIXTURE_WAL_ROOT/pg-sync.XXXXXX")
"$pg_bin/pg_test_fsync" -s 1 -f "$data_probe/sync-probe"
"$pg_bin/pg_test_fsync" -s 1 -f "$wal_probe/sync-probe"
```

Follow the [load workflow](../.github/workflows/load.yml) to run both complete ladders sequentially, passing `--database-url "$fixture_url"` and the test service PIDs. Before launching each ladder, set `ulimit -Sn 65536` and `ulimit -Hn 65536` in its shell, and record `TRACTION_DB_MAX_CONNECTIONS`. Check the Axum and generator `max_open_files` fields in every report. Retain all stage reports, their SHA-256s, the build fingerprint, the mount and durability receipts, and any interrupted attempts. Stop the disposable cluster after the ladders.

```sh
"$pg_bin/pg_ctl" -D "$pg_data" -m fast -w stop
trap - 0
```

This comparison establishes the result for the tested guest and WAL placement. The workflow's PostgreSQL storage layout is managed by the runner. Fresh Actions measurements on the changed source and direct capacity and cost measurements on the priced host remain pending.

## Running on a deployed fixture

Use a dedicated authorized fixture host with a fresh Postgres database, an isolated S3 bucket and the packaged standalone app. The driver has a fixture provisioning mode that creates a fresh database and writes a scope manifest with owner-only permissions on Unix. Provision one database per deployed stage and use its printed database name for the Axum config. Run within the two-hour lifetime of the fixture owner sessions. The file contains the seed for disposable test identities and belongs outside the repository and report artifacts.

```sh
load --database-url "$FIXTURE_PG_ADMIN_URL" --devices 15488 --seed-buckets 6600000 \
  --peak-devices 1530 --interval-ms 2000 --keep-db --prepare-dataset "$FIXTURE_DATASET"
```

Start the standalone app on loopback with its Axum port in `TRACTION_AXUM_PORT`. Configure the corresponding `[server].web_port` and public origin in the Axum config. Start `load --serve-mixed-fixture CONFIG LOOPBACK_S3_ORIGIN OPERATIONS_JSONL` on that host. Keep the fixture listener on loopback. Route the public edge to it, preserving the original authority for signed S3 requests. Configure the S3 endpoint as that same public origin and use the `traction-load` bucket with fixture-only credentials. Set `[server].benchmark_timing = true` and the server and driver to the same `TRACTION_DB_MAX_CONNECTIONS`. Use `[github].app_id = "123456"` with the repository’s test RSA key at `crates/traction-server/tests/data/idp_test_rsa.pem` as the fixture `private_key_file`. On the fixture host, run the client with the stage options used to provision the dataset.

```sh
load --database-url "$FIXTURE_PG_DATABASE_URL" --base-url "$FIXTURE_PUBLIC_ORIGIN" \
  --dataset "$FIXTURE_DATASET" --devices 15488 --seed-buckets 6600000 --peak-devices 1530 \
  --interval-ms 2000 --frames "$FIXTURE_FRAME_DIR" --revision "$BUILD_REVISION" \
  --axum-pid "$FIXTURE_AXUM_PID" --next-pid "$FIXTURE_NEXT_PID" \
  --postgres-pid "$FIXTURE_POSTGRES_PID" --object-store-pid "$FIXTURE_S3_PID" \
  --object-dir "$FIXTURE_BUCKET_DIR" --object-operations "$FIXTURE_S3_OPERATIONS" \
  --report "$FIXTURE_REPORT"
```

Pass `--proxy-pid` when a separate edge proxy terminates the public connection on the host. The driver checks the dataset against the database and verifies the scoped owner session at the origin before applying load. It follows the declared origin for signed uploads and refuses redirects. Reprovision after each stage to avoid replaying an existing fixture's Anchors.

[readiness-run]: https://github.com/rubixnet/bounty/actions/runs/49779082820
[load-16]: https://github.com/rubixnet/bounty/actions/runs/49800423406
[load-32]: https://github.com/rubixnet/bounty/actions/runs/49804176530
[load-release]: https://github.com/rubixnet/bounty/actions/runs/49825564833
[load-release-2]: https://github.com/rubixnet/bounty/actions/runs/49825564833/attempts/2
[load-candidate]: https://github.com/rubixnet/bounty/actions/runs/49967025306
