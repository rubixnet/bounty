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
