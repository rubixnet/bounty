# Step 6 bounty evidence ledger

The historical release candidate was **`9d6a508d8fd3314fe2b4798b93b5a8488d81e13c`**. The original cost model uses the earlier passing mixed-load baseline at **`b36683a1ff16b1276c83c5e80430bde6e89b3212`**. The Ticket 30 UI landed at **`6a86499878c3af56524078af78d24346c3979594`**. Hosted release evidence, priced-host proof, bounded production billing, a fresh timed walkthrough and human approval remain open. [Ticket 29](../.scratch/step-6/issues/29-criteria-ledger.md) · [Release candidate](#release-candidate) · [Ticket 30 evidence](#ticket-30-reviewer-evidence) · [Mixed load and cost](#mixed-load-and-all-in-cost)

## December 24 working tree

The checked-out and remote `step-6` baseline was
`3368f022091adb3b494de2b06bc8e43237cd3718`. Its freeze changed 32 paths
when both sides of renames are counted. [Exact CI run 51556000480](https://github.com/rubixnet/bounty/actions/runs/51556000480)
finished with 12 passes, 2 cancellations and 1 skipped aggregate job. The
macOS Idle Budget and OpenCode plug-in jobs both reported unavailable
macOS arm64 runners. The three Rust jobs, the packaged Chromium and
PostgreSQL 17 job with pinned Versity S3, and the packaged mixed-load
smoke all passed. The frozen run predates the working-tree engineering
changes. The previously published release remains `v0.1.0`.

The December 19 Linux load archive belongs to
`ce3ed9b22e12252ac75e1a5adf4682221ee5f869`. All four downloaded report
hashes matched the ledger. The strict calculation using that run's normal
and peak reports returned exit 1. Both price screens passed. Both capacity
screens still require the priced-host public edge measurements and matching
deployment receipts. [December 19 reports and hashes](mixed-load.md#linux-mixed-load-on-2026-12-19)

Release preparation in the working tree uses `v0.2.0-beta.1`. The
repository reported no Actions secret or variable names, no configured
environments, and no protected main branch or active tag rulesets. The
owner must provision and approve the protected release path and exercise
signed rehearsal before tagging. [Signing and evidence procedure](releases.md#configure-release-signing)

### Local verification

macOS arm64 verification used isolated profiles and PostgreSQL 17.12.
The daemon's multi-home fixtures exercised first enrollment, resumed byte
offsets, overlapping source activity and reused native IDs, older replay
suppression, links outside valid dated folders, and recovery after a source
went offline. The migration test retained V20 primary offsets and events
when the designated primary changed. Doctor showed the discovered sources,
actual watches and pending evidence with no root paths. The Windows
junction fixture and real login on each OS await matching native evidence.

- Rust workspace checks reported 1,314 passing cases and 7 ignored entries.
  Five of the reported passes represented explicit runtime skips for the Mac
  injection path and the Linux S3 fixture. The Tray Helper passed 37 tests
  with the built daemon. Workspace, Tray and local-OIDC Clippy passed with
  warnings denied. The ignored workspace capture, browser, mixed-load,
  reviewer launcher and OpenCode stand-in cases retain their platform or
  execution prerequisites.
- Seven packaged landing and reviewer browser cases ran. Five local-OIDC
  cases passed, including a read-only totals comparison across device
  Work Buckets, the authenticated timeline and the dashboard. PostgreSQL
  submission exercised 48 cases. One submission case and two S3-only
  cases skipped without the pinned Linux Versity fixture.
- Four beta installer URLs and the corresponding-source URL rendered with
  the expected tag and working-tree base revision. Standalone packaging
  had 1 passing check. The complete standalone Workbench script passed.
  Design had 14 passing tests and zero seam violations. OpenCode had 18
  passing tests and passed typecheck. The comparison retains the 18
  Unavailable cells and the prior evidence qualifications.
- Apple Silicon debug packages reported `v0.2.0-beta.1`. Both native
  installer rehearsals passed clean install, failed and interrupted
  upgrade recovery, retry, uninstall and reinstall. Time to authenticated
  health from the loopback mirror was 2.003 s for the macOS shell and
  3.575 s for Homebrew. Both had two fixture Codex homes using the same
  native session ID. These measurements used an existing graphical login.
  Native platform signing was `not_performed`.
- In a local 30-second warmup and 60-second Idle Budget sample with four
  explicitly configured Codex roots, the debug daemon peaked at
  6,652,480 bytes physical footprint with 0.091% CPU. The Tray Helper
  separately peaked at 11,125,504 bytes with 0.022% CPU.
- The Python release suite exercised 21 tests with one Windows SignTool
  skip. The disposable OpenPGP signature passed fingerprint and detached
  manifest verification. A modified manifest and a wrong fingerprint
  failed. A separate fixture Ed25519 build statement verified, and
  changed revision and version fields failed verification. All 13 cost
  tests passed.
- The disposable reviewer launcher emitted both randomized review URLs
  and shut down cleanly. R2 did not run. R1 retains its assisted status.

## Release candidate

Candidate `9d6a508` passed three-OS CI, including Idle Budget and the production standalone Chromium checks through Axum. The same candidate passed all four native package builds, archive assembly and rendered source and installer link checks. The assembled `SHA256SUMS` file has SHA-256 `583f58b6cb1f7872c9c2946098261f12834f3d2264d7f5f7c5dc5f26b9505fad`. The corresponding source archive for `9d6a508` has SHA-256 `2346458cd7e6f3468e42c592d07549c92b2b81970641f0eab4301dd2debf0fb7`. [Three-OS CI](https://github.com/rubixnet/bounty/actions/runs/49815970444/attempts/2) · [Release and assembled archives][release-current]

| Target for `9d6a508` | Client archive SHA-256 | Server archive SHA-256 |
|---|---|---|
| `x86_64-unknown-linux-gnu` | `f920ddcaa43ec36f8bac7b235a9baec0db83aebbb0f7be16f4f246cd87ef48ae` | `3d00632005f826fb18a67baab7fdd462bf2074aa7599236f606a896b71515c79` |
| `x86_64-pc-windows-msvc` | `718d492583a71edfe889a9b5fa10bb57b11cdafe382722ad8016ac84ad06e09d` | `73568907337717a093109ffdae1b142094f27e92bc32f04c7d3e37e4d8e3e3a5` |
| `x86_64-apple-darwin` | `d74c797404a85b6232669d1125dd12a8704d3b7ca40b6abea9e9db8d9a04f431` | `30d202ce352848ad6518035acf419a715407c156dd6a345d035d9f86fa5de4f4` |
| `aarch64-apple-darwin` | `a17fac5ef8173119955147c72069c9f76de61172eeaf8977ca0a0fbc8f276a09` | `94e963f60441b5ad65467e83984f0ff5031486f4da3942869ac9ed400b6a321b` |

| Native installer for `9d6a508` | Verification environment | Time to authenticated health |
|---|---|---:|
| Linux shell | Hosted CI | 0.559 s |
| Windows PowerShell | Hosted CI | 1.829 s |
| Intel macOS shell | Hosted CI | 1.437 s |
| Intel macOS Homebrew | Hosted CI | 5.187 s |
| Apple Silicon shell | Local native Mac, exact assembled CI archive | 1.314 s |
| Apple Silicon Homebrew | Local native Mac, exact assembled CI archive | 2.217 s |

Both local Apple Silicon lifecycles passed, including the prior-version upgrade fixture. GitHub canceled three Apple Silicon installer attempts for hosted runner capacity. The aggregate hosted gate and publication remain open. Commit `831982f` records the cash-cap calculation and hosting plan. The later browser harness fix at `c36b777` passed three-OS CI, including the Postgres and Chromium suites and the shutdown regression. The reduced ingest smoke passed on retry at 10.864 ms p95 after an initial 122.857 ms result. [Last Apple Silicon attempt](https://github.com/rubixnet/bounty/actions/runs/49815969297/attempts/4) · [Latest code CI](https://github.com/rubixnet/bounty/actions/runs/49873790214/attempts/2) · [Hosted browser job](https://github.com/rubixnet/bounty/actions/runs/49873790214/job/153690767074) · [Earlier candidate run for `90f8ba9`][release-90f8]

### Historical complete release run

[Release run 49761784908, attempt 3][release] succeeded. Its [CI evidence matrix][ci] confirmed Rust, OpenCode plugin, design lint and Idle Budget on Linux, macOS and Windows. The [Linux Postgres 17 job][web] ran the server suites with S3 and built the standalone Next.js app with `npm run build -w apps/web`. It ran typecheck and packaged Chromium coverage through Axum on the same origin, including the landing and comparison pages, reviewer route, local OIDC, Project linking and merge, visibility and SVG embeds, and authenticated SSE with reconnect. The browser OIDC test uses the repository’s local issuer. [CI workflow at the candidate revision](https://github.com/rubixnet/bounty/blob/c80e0868890760faf0fef8c5e1807e2ee11b199c/.github/workflows/ci.yml)

The [assembled candidate artifact][package] contains `SHA256SUMS`, `release.json`, the installers, source and native archives. All four native targets passed authenticated CLI smoke. The [aggregate verification job][verify] required the candidate revision and digests to match the CI and installer receipts. The [combined receipt][receipt] contains `release-evidence.json` with SHA-256 `85b1849556a9c2d8e2429484cfe616e04f952c6b370ea7d2bb682b102b2729e0`. Both artifacts are listed on the run and require GitHub sign-in to download. The SHA-256 of the `SHA256SUMS` file is `3fd188897256fd365207f9a9ce89103c5b5ad5cb8d7aec6580f19fae94dedb90`. [Assembly job][assemble]

| Target | SHA-256 of `traction-v0.1.0-<target>` archive | SHA-256 of `traction-server-v0.1.0-<target>` archive |
|---|---|---|
| `x86_64-unknown-linux-gnu` (`.tar.gz`) | `4f09440ef40a72680ca576302b1dc6d026fbbebe25d3bce1429b04aefcd669b0` | `c0a4dbf08d299c999b2a6619489424fb23155e73eea01b08c6887d8c7cd7dda2` |
| `aarch64-apple-darwin` (`.tar.gz`) | `f18c14ceb3546cb37b836fa5e2f0e894a297a57d7072a718ab4ab4ace838d4d1` | `4e8ce360a298db339ce41af55d761ed64e5335b86859f9aa25e62bc446d9f280` |
| `x86_64-apple-darwin` (`.tar.gz`) | `81c9518fb80fdbb4ad868a6993507f16180ff3c2bbbe4f85d0320e822e48ae92` | `fa36790eb0d21ae2c41f837de286104f5befbdace31a55c5cdaca1b2483b783d` |
| `x86_64-pc-windows-msvc` (`.zip`) | `4599559133013ae7d1d6d3e6fe4603247da8a749b6adb8eb09ae36d0ea6022dd` | `a1daae5e9bc580ca2b75b0ce941011958c48694fe53a6add1485269322e6f40e` |

The [AGPLv3 license](../LICENSE), [NOTICE](../NOTICE), [dependency notices](notices/) and [corresponding source policy](source-distribution.md) accompany the candidate. `traction-source-c80e0868890760faf0fef8c5e1807e2ee11b199c.tar.gz` has SHA-256 `af034e25a220add51778c61d354969e61fbf689c9434ffc6dc5e3a3762c17763`. The release checked the exact tracked source, vendored Rust dependencies, locked web sources and notices. The built landing page’s source and installer URLs were checked against candidate bytes. Publication and live download checks were skipped on this untagged run. Linux platform signing was `not_applicable`, macOS and Windows signing was `not_performed`, and all four daemon build receipts report `self_built`. Configured signing, public downloads and the deployed source offer still need evidence for the final distribution as applicable. [Candidate link and checksum job][links] · [Release and signing procedure](releases.md)

### Native installation and lifecycle

Each entry is from native CI on the candidate archive in the table above. Time runs from installer invocation to the installed daemon’s first authenticated local health response. Client staging was fresh and the runner disk was warm. Downloads used local or loopback HTTP without WAN or TLS. Homebrew had a cold cask/archive cache and warm API metadata, and cleared quarantine only on the checksum-verified fixture executables. The 15-second result covers those conditions.

| Advertised path | CI environment | Time to health | Result and native CI job |
|---|---|---:|---|
| Linux shell | x86_64, glibc 2.35, systemd user service, X11 tray | 0.512 s | Pass · [Linux][linux-install] |
| Windows PowerShell | x64, Windows Server 2022 build 20348, standard user | 1.625 s | Pass · [Windows][windows-install] |
| macOS shell | arm64, 15.8.3, Aqua | 0.611 s | Pass · [Apple Silicon][arm-install] |
| Homebrew | arm64, 15.8.3, Homebrew 7.0.19 | 3.500 s | Pass · [Apple Silicon][arm-install] |
| macOS shell | Intel x86_64, 15.8.3, Aqua | 1.190 s | Pass · [Intel][intel-install] |
| Homebrew | Intel x86_64, 15.8.3, Homebrew 7.0.19 | 4.857 s | Pass · [Intel][intel-install] |

The receipts cover checksum refusal, authenticated `doctor`, Harness ingestion with Visual Proof Mode off and the device unpaired, idempotent reinstall, removal and reinstall, and consented purge followed by a fresh identity. They also cover versioned upgrade, failed launch recovery, interruption and retry. The older `0.0.0` fixture was built from the same source with a lower version. The preceding attempt cancelled the Apple Silicon job for runner capacity. Attempt 3 supplied both native Apple Silicon results. [Combined receipt][receipt] · [Attempt 2](https://github.com/rubixnet/bounty/actions/runs/49761784908/attempts/2)

### Idle Budget

The daemon watched one Project with Presence enabled, Visual Proof Mode off and Harness traffic idle. CI sampled once per second for 60 seconds after a 30-second warmup. The daemon gate is strictly under 15 MiB on the named OS counter and under 1% CPU time over the sample window. The Tray Helper was running and is reported separately. Memory values are peak bytes. These are hosted runners. Measurements on the older Windows laptop described by the bounty and synchronized total desktop overhead are unavailable. [Historical method and baseline](gate-ledger.md#step-1-exit-gate) · [Tracker comparison source at the candidate revision](https://github.com/rubixnet/bounty/blob/c80e0868890760faf0fef8c5e1807e2ee11b199c/apps/web/app/comparison/page.tsx)

| OS and memory counters | Daemon gated peak / other peak / CPU | Tray Helper peak on the same counters / CPU | Result |
|---|---:|---:|---|
| Linux `VmRSS` / `RssAnon` | 11,640,832 / 2,134,016 / 0.000% | 89,657,344 / 11,333,632 / 0.050% | Pass · [Linux job][linux-idle] |
| macOS `phys_footprint` / `resident_size` | 5,604,800 / 19,202,048 / 0.076% | 9,652,096 / 45,236,224 / 0.046% | Pass · [macOS job][mac-idle] |
| Windows `WorkingSetSize` / `PrivateUsage` | 12,300,288 / 3,850,240 / 0.000% | 11,436,032 / 2,048,000 / 0.000% | Pass · [Windows job][windows-idle] |

## Ticket 30 reviewer evidence

The two curated four-hour Projects now drive both the first-paint regression
and the same-origin packaged Chromium check. These cover the four-finding
submission's cloud AI and file-change findings and the one-finding
submission's build signature finding. The Chromium check signs in through
the reviewer session, uses Tab, Enter and Space, and checks the Flamegraph
range and shared cursor against the selected pin. [First-paint regression](../crates/traction-server/tests/review_proxy.rs) · [Packaged Chromium check](../apps/web/scripts/landing.test.mjs)

The four-finding page includes “Activity synced later” after the three stored
Anomaly Pins. It uses the existing informational Triage reason and the
buffered minutes recorded at submission. Its duration counts those minutes,
and its selection spans the first through the last buffered minute.

Local checks passed on macOS arm64 with Postgres 17 for the Ticket 30 working
tree based on `81aa13633da93c409c9fa2094235be38d79cc939`.

- `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test -p traction-server --lib flamegraph` (7 tests).
- Postgres targets `review_proxy` (1 automated test), `postgres_submission` (48 exercised, 1 MinIO round trip skipped because no S3 endpoint was configured), `postgres_verdicts` (16), and `redteam_attack1` through `redteam_attack4` (14 combined).
- `npm run lint:design` (0 violations), `npm run test:design` (14 tests), and `npm run typecheck -w apps/web`.
- `../../node_modules/.bin/next build --webpack && node scripts/package.mjs` from `apps/web`, followed by the Postgres-backed `landing -- --include-ignored --nocapture` test target (6 tests, including Chromium through Axum).
- The walkthrough launcher served both reviewer URLs with the expected finding counts in a local smoke check. The timed human result stays pending.

| Final evidence | Status |
|---|---|
| Full release SHA | Final release approval is pending. [Current release attempt][release-current] |
| Matching candidate rebuild | Production build, packaged Chromium, three-OS CI, Idle Budget, assembly, source links and the six native lifecycle checks passed. Apple Silicon lifecycle was verified locally on the exact CI bytes. Its hosted result and the aggregate release receipt remain open. [Current release attempt][release-current] · [Candidate verification](releases.md#run-and-verify-a-release-candidate) |
| Fresh, unfamiliar reviewer | Pending the timed two-URL walkthrough. Record the SHA, order, elapsed seconds, answer, evidence cited and result. [Facilitator setup and result table](walkthrough-step-5.md) |
| Full load and all-in monthly cost | The full mixed ladder passed in CI. The single AX42-1 clears the modeled cash ceilings for both workloads. Direct capacity, deployment and bounded production billing evidence are pending. [Mixed load and cost](#mixed-load-and-all-in-cost) |
| Maintainer sign-off | Pending review of the walkthrough, matching release evidence and remaining bounty criteria |

## Bounty criteria

The numbers follow [the bounty criteria](criteria.md). Verified release receipts apply to `c80e086`. The corresponding regression jobs are linked alongside historical evidence.

The regression run at `b36683a` passed Postgres 17 with packaged Chromium, load smoke, Rust, design seam, OpenCode plugin and Idle Budget on their configured platforms, and the aggregate CI evidence job. [Regression run][later-ci]

| # | Requirement and evidence | Open evidence |
|---|---|---|
| 1 | **AGPLv3.** Candidate license, notices, exact corresponding source and rendered download links checked. [Release candidate](#release-candidate) | Final revision artifacts and live source and download evidence. |
| 2 | **Accurate Productive Struggle tracking.** The deterministic Three Clocks and credit tests distinguish an idle ten-minute agent turn from supervised work and score an error/edit/test loop. Persona and property tests cover inflated cadence, event floods and the elapsed-time cap. [Ruleset](protocol.md#2c-work-buckets-activity-rollups-and-commit-observations-three-clock-rollup) · [Step 2 evidence at `7195279`][history] · [Candidate Rust matrix][ci] | No independently labelled real-world accuracy measurement is recorded. |
| 3 | **Personal Projects and motivation.** The packaged dashboard test drives an unsubmitted Project through Axum and shows Logged Hours, a fail-to-pass Build Story, Craft Breakdown, deep-flow streak and comfort-zone growth. It includes no-milestone and insufficient-evidence controls. [Dashboard demo fixture](../crates/traction-server/tests/browser_oidc/dashboard.rs) · [Chromium assertions](../apps/web/scripts/dashboard.test.mjs) · [Candidate browser job][web] | The fixture demonstrates the experience. User motivation and repeat use remain unmeasured. |
| 4 | **Passive short, long and multi-Project work.** Real daemon watcher tests record ordinary hand edits without a Harness. Routing switches among three Git Projects including a linked worktree and two non-Git folders. The long-work fixture models four hours, including human debugging, and runs through real daemon signing and Anchors. [Passive routing and watcher evidence at `7195279`][history] · [Four-hour fixture](../crates/traction-server/tests/common/review_fixtures.rs) · [Candidate Rust matrix][ci] · [Candidate Postgres regression][web] | Short edits and synthetic multi-hour coverage are available. No timed five-minute or multi-hour end-user passive session is recorded. |
| 5 | **Accounts, public profiles, GitHub and live stats.** Packaged Chromium checks first and returning login, logout and Pairing boundaries, the public-by-default profile, linking a previously local Project, merge and account isolation. Live SSE refreshes and reconnects on the same Axum origin using Postgres data. [Browser suite](../crates/traction-server/tests/browser_oidc.rs) · [Candidate browser job][web] | Local issuer and GitHub fixture evidence is available. Live Hack Club login and GitHub linking on the deployed release are unverified. |
| 6 | **Privacy, visibility and redaction.** Raw-content canaries, Pause and transport checks cover local collection. Frames stay local until a submitted Archive includes them. In the archive and Review UI tests, three redacted Frames lose all pixel and salt bytes while chain verification and the redaction percentage still pass. The server receives Project paths and OS usernames for owner and reviewer access. Packaged browser tests withdraw a hidden Project from public stats and embeds. [Step 3 regression at `f6a0958`][vault] · [Project metadata ADR](adr/0001-track-every-project-folder-with-full-paths.md) · [Candidate Rust matrix][ci] · [Candidate visibility and embed checks][web] | Final revision regression and any user assessment of comfort with the privacy controls remain open. See the declared platform limits below. |
| 7 | **Harness coverage and open Adapter.** Real-derived fixtures cover Claude Code, OpenCode 1.x and 2.x, and Codex CLI/Desktop. The local-model path accepts offline work. The packaged community Adapter demo submits the same normalized observation via `traction ingest` and authenticated HTTP and checks one stored row under the resolved Project. T3's local linked-worktree demo at `fcb6162` records one native Codex turn and a distinct same-repo control. [Three-Harness CI at `6246027`][harness] · [Candidate Rust and plugin matrix][ci] · [Native package demo][linux-package] · [Open Ingestion Spec](open-ingestion.md#cli-and-working-example) · [Local T3 receipt and limits](t3-attribution.md#ticket-25-evidence) | Final revision regression is pending. The documented T3 native live coverage is macOS arm64 with Codex. |
| 8 | **Windows, macOS, Linux and low-spec use.** Six native installer runs passed on four targets. All three headless Idle Budget jobs passed with the Tray Helper accounted for separately. [Native installation](#native-installation-and-lifecycle) · [Idle Budget](#idle-budget) | Older Windows hardware, combined desktop overhead and final revision results. |
| 9 | **Trustworthy submitted hours.** Deterministic verification checks signed Chains and Anchors, frame hashes, submission eligibility and overlap. Candidate Postgres tests cover the bounded post-Anchor tail, resubmission after sync and append-only Verdicts with legitimate account erasure. Step 5 tested attack detection and reviewer surfacing. Heuristic Triage runs first, and Jev can only escalate. [Step 4 gate evidence](gate-ledger.md#step-4-exit-gate) · [Step 5 report](redteam-step-5.md) · [Historical run at `7195279`][history] · [Candidate Postgres regression][web] | Automated fixtures establish the tested checks. The fraction of accepted hours that represents real Productive Struggle in ordinary use remains unmeasured. |
| 10 | **External audit.** The reviewer UI exposes a Flamegraph, readable Anomaly Pins and submitted Frame evidence. The two four-hour Projects drive the first-paint and packaged Chromium checks in Postgres. The 2026-12-13 assisted attempt is recorded with unconfirmed familiarity and no time from the first URL. [Ticket 30 evidence](#ticket-30-reviewer-evidence) · [Existing walkthrough record](walkthrough-step-5.md#result-table) | Qualifying walkthrough and maintainer sign-off pending. A fresh reviewer must correctly identify the scripted Project and cite an Anomaly Pin or Flamegraph reason under 120 seconds from opening the first review URL. |
| 11 | **All-in hosting.** The historical Step 4 ingest-only run reached 28.15 ms p95 and 126.31 MiB Axum RSS at 765 req/s, with zero request errors. The passing Step 6 mixed run recorded 21.647 ms ingest p95 and 149.969 MiB Axum RSS at 765 offered req/s, with zero errors. The single AX42-1 projects $168.518/month normal and $257.1575/month peak amortized. Its highest modeled cash amounts are $271.0005 and $359.64 including full setup, annual domain and host tax sensitivity. [Step 4 full-scale run at `2daf396`][old-load] · [Step 6 cost and load evidence](#mixed-load-and-all-in-cost) | Direct fit on one AX42-1 in FSN1 for both workloads, matching deployment receipts and a bounded production billing configuration. |

### Declared platform limits

- Linux X11 can detect injected XTEST input. Wayland without observable X11 Presence reports tier `none`. macOS and Windows run reduced Presence without a prompt-free injection signal. The real scripted OpenCode and X11 jiggler tests run in Linux CI. macOS and Windows have reason-coded skips for those real tests and exercise the reduced-tier regression. [Presence backends](protocol.md#backends-and-spike-outcomes) · [Step 5 limits](redteam-step-5.md#known-limitations-that-remain) · [Candidate Rust matrix][ci]
- macOS CI exercises recorded Frames and the denied-permission path. The real ScreenCaptureKit grab and focused-window refusals were recorded locally on macOS 26.5.2 (25F84) during Step 3, with the three-OS `f6a0958` CI evidence at the time. macOS browser capture is conservatively blocked when the private state is unknown. Linux Xvfb and Windows exercise real capture in CI. Postgres-backed checks run on Linux. [Step 3 gate record](steps.md#step-3-tamper-evident-local-vault-sparse-snapshots--reviewredact-flow) · [Step 3 CI][vault] · [ADR 0006](adr/0006-linux-only-db-ci.md)
- T3 provenance depends on live process evidence. Windows supports the OpenCode PID path. Claude and Codex on Windows retain ordinary routing without the T3 provenance tag. The database fallback and ambiguous or expired observations also keep ordinary routing. [T3 attribution and local test limits](t3-attribution.md)

## Mixed load and all-in cost

On 2026-12-19, `ce3ed9b22e12252ac75e1a5adf4682221ee5f869` passed [all 15 CI jobs](https://github.com/rubixnet/bounty/actions/runs/50457729019) and [all four Linux mixed-load stages](mixed-load.md#linux-mixed-load-on-2026-12-19) with zero ingest errors. At 200 and 765 offered req/s, paced ingest p95 was 5.385 and 19.110 ms, and Axum peak RSS was 141.289 and 143.844 MiB, respectively. These measurements predate the Workbench changes. The cost table below retains its original baseline. Production capacity, billing, release verification and the independent walkthrough remain open.

The first Ticket 27 run at `2746fc0` failed at S3 readiness. The 16-connection AMD EPYC 7763 run at `b36683a` passed 100, 200 and 400 offered req/s and failed at 765 with 866.717 ms ingest p95. The 32-connection AMD EPYC 9V45 run at the same build revision passed the full 100/200/400/765 ladder with zero errors. Peak pool acquisition p95 moved from 325.416 to 1.182 ms. The two runner CPU models prevent isolating the effect of pool size. [First run](https://github.com/rubixnet/bounty/actions/runs/49779082820) · [16-connection run][mixed] · [32-connection run][mixed-32] · [Raw hashes and rate comparison](mixed-load.md#ticket-27-run-history)

| Evidence from the `b36683a` baseline | Normal (200 offered ingest req/s) | Peak (765 offered ingest req/s) |
|---|---:|---:|
| Paced / all ingest req/s over full interval, ingest p95 | 184.840 / 220.323, 6.369 ms | 647.815 / 772.176, 21.647 ms |
| Axum / Next.js peak RSS (MiB), mean CPU cores | 135.16 / 150.05, 0.17072 / 0.03632 | 149.97 / 163.83, 0.61296 / 0.14771 |
| Synchronized Axum + Next.js mean / peak RSS and CPU cores | 182.26 / 284.11 MiB, 0.20704 / 1.35370 cores | 221.56 / 312.85 MiB, 0.76066 / 1.55346 cores |
| Whole CI host mean / peak CPU cores and peak used RAM excluding generator | 0.7205 / 3.7534 cores, 1.572 GB | 2.6816 / 3.9017 cores, 1.639 GB |
| Observed SSR visits / asset requests, SSE refreshes / reconnects | 173 / 1,385, 72 / 24 | 197 / 1,577, 288 / 96 |
| Verified Audit Bundles and S3 operations | 6 objects, 7,649,187 bytes, 6 PUT and 6 GET | 6 objects, 7,649,005 bytes, 6 PUT and 6 GET |
| Projected monthly host requests and wire traffic including backups | 7.271M, 1.288 TB | 19.805M, 3.135 TB |
| CPU, RAM, month-12 disk demand and uplink screened against one AX42-1 | 3.753 cores / 8, 1.572 / 64 GB, 199.647 / 512 GB, 466.35 / 1,000 Mbit/s | 3.902 cores / 8, 1.639 / 64 GB, 232.060 / 512 GB, 787.05 / 1,000 Mbit/s |
| Step 4 historical price / headroom | $167.95 / $132.05 | $450.28 / $49.72 |
| Exact amortized total, ceiling and headroom | 84259/500 USD ($168.518), $300, $131.482 | 102863/400 USD ($257.1575), $500, $242.8425 |
| Exact cash month including full setup and annual domain, EUR at $1.16 and 0% VAT | 461721/2000 USD ($230.8605) | 639/2 USD ($319.50) |
| Highest modeled cash month, headroom | $271.0005, $28.9995 | $359.64, $140.36 |
| Binding cash allocation including R2 reserve, headroom | $277.99, $22.01 | $372.99, $127.01 |
| Strict calculator price / capacity / combined verdict | true / false / false | true / false / false |
| Direct proof with public edge and mixed disk I/O on one AX42-1, FSN1 | Pending normal measurement | Pending peak measurement |

Ticket 28 prices 15,488 MAU and 109,759 logged hours/month in both scenarios. The former AX102-1 peak passed amortized at $450.490833333… and fails the strict cash check at $597.90 before VAT. The strict command exits **1** because priced-host evidence is pending even though the AX42-1 passes the modeled price checks. Hosting approval requires passing measurements on the actual AX42-1 with the public edge, deployment records and matching report hashes, and a production configuration that bounds all invoices at $500 peak. Usage-based R2 charges and email overages can exceed calculator estimates. [Measured resources and Frame mixes](mixed-load.md#passing-run-resource-measurements) · [Strict receipt](step-6-cost.md#measured-github-actions-run) · [Capacity screen](step-6-cost.md#capacity-screening) · [Production billing requirements](step-6-cost.md#production-billing-requirements)

## Step 6 exit gates

- [ ] **CI, design seam, AGPLv3 and cross-platform builds.** The earlier candidate checks passed. The final candidate needs matching production build and browser results, three-OS CI and Idle Budget, archive digests, advertised install receipts, corresponding source and publication evidence. [Release candidate](#release-candidate)
- [ ] **Hosting at or below $300/month normal and $500/month peak.** The mixed ladder and the AX42-1 cash-month price checks passed in the model. Direct capacity for both workloads on the single priced host, deployment records and bounded production billing remain pending. [Mixed load and cost](#mixed-load-and-all-in-cost)
- [ ] **All 11 criteria, including the passing walkthrough and recorded human sign-off.** Ticket 30 owns the fresh timed walkthrough on the revised UI, final revision evidence and handoff for human approval. The walkthrough and human sign-off are pending. [Bounty criteria](#bounty-criteria) · [Ticket 30](../.scratch/step-6/issues/30-readable-anomaly-pins.md)

## Step 5 dispositions and post-launch objective

The prior Step 5 record defers (a) the Verdict delete guard with account erasure preserved and (c) the post-Anchor tail cap to Step 6. It schedules (g) `doctor` and `uninstall` for Step 6 packaging. Candidate evidence for these is linked above. It accepts (b) an honest-exporter Vault swap as Yellow `redacted_share`, leaves (d) static-Frame threshold tuning for desktop dogfooding, accepts (e) the non-injectable server clock as fixture debt, and waives (f) the additional live Project B′ walkthrough fixture. The two seeded four-hour Projects still apply to Ticket 30. [Recorded Step 5 dispositions](redteam-step-5.md#human-dispositions-of-the-open-items-2026-12-06) · [Step 6 scope](../.scratch/step-6/spec.md#out-of-scope)

The 1,000 weighted Projects figure is a post-launch adoption objective. [Step 6 objective](steps.md#step-6-strictly-last-nextjs-frontend-uiux--post-v1-expansion)

[release-current]: https://github.com/rubixnet/bounty/actions/runs/49815969297
[release-90f8]: https://github.com/rubixnet/bounty/actions/runs/49807024202
[release]: https://github.com/rubixnet/bounty/actions/runs/49761784908/attempts/3
[ci]: https://github.com/rubixnet/bounty/actions/runs/49761784908/job/153355662549
[later-ci]: https://github.com/rubixnet/bounty/actions/runs/49800424163
[web]: https://github.com/rubixnet/bounty/actions/runs/49761784908/job/153355736532
[assemble]: https://github.com/rubixnet/bounty/actions/runs/49761784908/job/153355662517
[package]: https://api.github.com/repos/rubixnet/bounty/actions/artifacts/16984653991
[verify]: https://github.com/rubixnet/bounty/actions/runs/49761784908/job/153361309497
[receipt]: https://api.github.com/repos/rubixnet/bounty/actions/artifacts/16990141408
[links]: https://github.com/rubixnet/bounty/actions/runs/49761784908/job/153355664749
[linux-package]: https://github.com/rubixnet/bounty/actions/runs/49761784908/job/153355659187
[linux-install]: https://github.com/rubixnet/bounty/actions/runs/49761784908/job/153355664095
[windows-install]: https://github.com/rubixnet/bounty/actions/runs/49761784908/job/153355665481
[arm-install]: https://github.com/rubixnet/bounty/actions/runs/49761784908/job/153355661837
[intel-install]: https://github.com/rubixnet/bounty/actions/runs/49761784908/job/153355665279
[linux-idle]: https://github.com/rubixnet/bounty/actions/runs/49761784908/job/153355660359
[mac-idle]: https://github.com/rubixnet/bounty/actions/runs/49761784908/job/153355767934
[windows-idle]: https://github.com/rubixnet/bounty/actions/runs/49761784908/job/153355723908
[history]: https://github.com/rubixnet/bounty/actions/runs/47615860046
[vault]: https://github.com/rubixnet/bounty/actions/runs/46664046687
[harness]: https://github.com/rubixnet/bounty/actions/runs/47261221880
[old-load]: https://github.com/rubixnet/bounty/actions/runs/48059104218
[mixed]: https://github.com/rubixnet/bounty/actions/runs/49800423406
[mixed-32]: https://github.com/rubixnet/bounty/actions/runs/49804176530
