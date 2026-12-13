# Step 6 — Distribution, user dashboard and open ingestion

Status: ready-for-agent

**Execution gate.** Step 5 Gate 1 has human sign-off. On 2026-12-13 the maintainer approved proceeding with Step 6 and deferring the Step 5 Gate 2 walkthrough to [Ticket 30](issues/30-readable-anomaly-pins.md). Before final bounty sign-off, a fresh reviewer must identify the scripted Project and cite Anomaly Pin or Flamegraph evidence in under 120 seconds using the two seeded four-hour Projects. [Walkthrough](../../docs/walkthrough-step-5.md) · [Step 5 dispositions](../../docs/redteam-step-5.md#human-dispositions-of-the-open-items-2026-12-06)

**Execution order.** Use one checkout, one ticket at a time, in numerical order. Complete and verify a ticket before starting its successor. Run Cargo build, lint and test invocations serially, including Step 6 release verification across platforms. Each ticket fits one fresh session. The status label describes specification readiness. Gate evidence and human sign-off are recorded separately.

## Problem Statement

A teenager should be able to install Traction on an ordinary laptop, work on a Project before school, and see that work on a dashboard. Today the daemon and server can record and sync those minutes, but an end user needs several commands, has limited ways to diagnose the installation, and lacks a public profile with control over what others see. Reviewers also depend on Verdict history surviving direct database edits and need a bounded allowance for work submitted just before a sync. Operators need to know whether serving the website and storing submitted Frames still fits the hosting budget.

## Solution

Ship per-user installers and lifecycle commands for all three operating systems. Build the public and owner pages in the Next.js App Router under `apps/web/` using TypeScript, Tailwind CSS and the Hack Club design seam. Add T3 Code attribution and a documented local interface for community Adapters. Verify the distributed binaries, privacy controls, submission safeguards and all-in hosting cost at one release revision.

## User Stories

1. As a new user, I want an OS-appropriate one-liner and visible alternatives so that I can start passive tracking in 15 seconds.
2. As a macOS user, I want Intel and Apple Silicon packages through shell or Homebrew so that I can use my usual install method.
3. As a Linux or Windows user, I want a per-user x64 package so that I can install and start Traction without administrator access.
4. As a Harness user, I want the installer to configure detected Claude Code and OpenCode installations and discover Codex rollouts so that my next session is tracked automatically.
5. As an offline user, I want tracking before Pairing and control over Visual Proof Mode so that I choose when data leaves my device.
6. As a returning user, I want an upgrade to preserve my Device Signing Key, history and configuration so that I can resume work through an interrupted upgrade.
7. As a user asking for help, I want a shareable doctor report so that I can identify the failed component without exposing personal data.
8. As a user leaving Traction, I want to preview exactly what uninstall owns so that I keep later edits and can reinstall with my history.
9. As a user erasing my device data, I want separate consent for local state and exports so that the scope of irreversible deletion is clear.
10. As a reviewer, I want Verdicts to remain append-only so that prior decisions are auditable.
11. As an account holder, I want account erasure to remove the Verdicts covered by its cascades so that the database guard respects deletion.
12. As an offline builder, I want an actionable sync-and-resubmit response for a long unanchored tail so that my recorded work can still be reviewed.
13. As a teenager, I want to sign up or sign in with Hack Club and explicitly approve Pairing so that I control which device contributes to my account.
14. As a tester, I want to exercise the OIDC redirect and callback locally so that CI and demos can run without Hack Club credentials.
15. As a Project owner, I want to link a folder to GitHub later and merge duplicate Projects so that one Project represents my work across devices.
16. As a profile owner, I want public-by-default sharing with profile and Project controls so that I can choose exactly which work appears publicly.
17. As a builder, I want live Logged Hours, Build Stories, Craft Breakdown, streaks and growth so that I can see progress on Projects I may never submit.
18. As a profile owner, I want cards and README badges that honor my current visibility settings so that sharing reveals only what I publish.
19. As a prospective user, I want sourced tracker comparisons with hardware and methods so that I can judge privacy, accuracy and performance.
20. As an Adapter author, I want a stable local HTTP and CLI contract so that my integration can contribute content-free events.
21. As a T3 Code user, I want an orchestrated session in a linked worktree counted once so that Logged Hours reflect my actual work.
22. As a release maintainer, I want checksums on every artifact and verifiable platform signing when configured so that releases can be checked in either configuration.
23. As an operator, I want a reproducible mixed-load run and an itemized cost model so that I can verify spending at normal and peak usage.
24. As a bounty reviewer, I want corresponding source and revision-specific evidence for every criterion so that I can reproduce the sign-off.

## Implementation Decisions

### Distribution and lifecycle

- Publish versioned release archives for macOS arm64 and x86_64, Linux x86_64 and Windows x64. Include the public `traction` command, compatible `traction-daemon` entry point and separate Tray Helper. Expose Homebrew and shell on macOS, shell on Linux, PowerShell on Windows. Package the server separately from the end-user install.
- Verify archive checksums before extraction or execution. Publish the checksum manifest with release provenance. Keep checksum-manifest authentication, native platform signing, and the existing device build-provenance statement distinguishable. An environment with no platform signing credentials must produce checksum-verified artifacts and report their platform signing state truthfully. When configured, perform and verify Developer ID signing and notarization on macOS and Authenticode signing on Windows. Partial, invalid or failed configured signing fails that platform's release. Publish the exact CI secret names, expected format, setup, verification and activation checklist with the release process.
- Time each advertised install path from invocation through the packaged daemon's first authenticated local health response. Record cold-cache download conditions, platform, architecture and elapsed time against the 15-second target. Provide the commands for manual OS selection as well as detection. Keep passive tracking available offline, Pairing explicit and Visual Proof Mode opt-in.
- Use existing installer ownership rules and user-space auto-start (LaunchAgents, Linux user service and desktop entry, Windows HKCU). Start the daemon immediately and arrange login-start. Install the Tray Helper where supported. Detect Claude Code and OpenCode before wiring their existing integrations. Use Codex's rollout tailer. Preserve per-Harness failure, token and permission contracts. Record which installer owns each binary and configuration fragment, including pre-existing or modified entries. Avoid persisting original secret values in an install receipt.
- Rerunning installation converges. Verify an upgrade before committing to it, preserve SQLite/WAL, Vault, exports, Pairing and device identity, and restore a working compatible installation after a failed launch. Use Homebrew to manage Homebrew-owned binaries. Define the recovery point before any data migration that could make the old binary unusable.
- `traction doctor` is a read-only, offline-first check with equivalent human and `--json` output, stable reason codes and repair guidance. Cover authenticated daemon/bus health, login-start, configured Tray Helper, Claude hooks, OpenCode plugin, tailer state including Codex, capture capability, Pairing and local sync state. Exit 0 for healthy or informational, 1 for an actionable fault, 2 for bad invocation. Unpaired, absent optional Harnesses, visual proof off and supported reduced telemetry are informational. A report is safe to share and contains no token, path, raw activity or OS username. Inspection must work on an uninitialized installation without creating identity, data or permissions prompts.
- `traction uninstall --dry-run` previews the same ownership decisions as removal. Stop and flush the correct daemon, quiesce the Tray Helper, disable its and the daemon's login entries, then remove verified binaries, hooks, plugin registrations, commands, and managed shell/registry fragments. Preserve foreign entries and user changes, report ambiguous legacy files and allow a retry after interruption. Default removal keeps local history, keys, Pairing and exports. An explicitly confirmed `--purge-local` erases verified owned local state including SQLite and Vault keys. Exports require separate explicit opt-in. Keep the purge path usable before the executable disappears. Confine deletion to proven targets, including on custom data directories, symlinks and Windows junctions. Account deletion and server-side device revocation are separate actions.

### Submission hardening

- **Disposition (a).** Keep the existing append-only Verdict history and UPDATE/TRUNCATE guards. PostgreSQL must refuse direct row deletion while both referenced parents exist. Allow an actual cascade from deletion of the parent bundle or reviewer account. Parent existence is the boundary under the current database-owner deployment. An application flag or trigger nesting depth alone does not grant permission. An account can own bundles and author Verdicts on another user's submissions.
- **Disposition (c), case 4g.** At submission completion compare verified chains against stored device Anchors. Use a server-configurable limit defaulting to five signed 120-second Sealed Windows after the newest matching Anchor. Count actual windows across all Projects, keys and Successor Chains on that device. An idle gap uses no allowance. Zero adds no tail reason. One through five add the existing Yellow `unanchored_tail` finding. Six or more return HTTP 409 `unanchored_tail_too_large` on an otherwise valid bundle. Existing deterministic verification failures take precedence. An over-limit refusal creates no submitted state, Triage decision, reviewer audit or Jev charge. Show the owner how to sync, review a fresh export and resubmit. Offline capture, backlog ingestion and existing Anchor integrity rules still apply.

### Web, privacy and expansion

- **Web deployment.** Build Next.js 16+ / React 19 with `output: "standalone"`. Axum owns the public origin and handles `/auth/*`, `/v1/*`, `/api/*` and `/review/*` directly, including the existing Step 5 Reviewer UI. Its same-origin proxy forwards web pages and their assets (including `/_next/*`) to the standalone Next.js process on loopback on the same host. Keep the Step 5 Reviewer UI untouched. Next.js renders landing, sign-in, Project connections and visibility controls, the dashboard, public profiles at `/u/[handle]`, SVG cards and badges, and the comparison page. Server-render the initial view and use client components for live updates and interactions.
- Keep Hack Club tokens, theme including native web components, and icons behind the single swappable design seam. CI enforces imports, raw color literals, custom spacing scales and third-party icon use throughout `apps/web/`, including TSX, Tailwind configuration and utilities, CSS and SVG. Only `packages/ui/src/design-seam/` imports `@hackclub/*`. Serve required assets locally and keep local review available offline. Preserve existing reviewer and local review flows and privacy policies.
- Axum handles Hack Club OIDC, signs people in and creates an account on first login. Issue an HttpOnly same-origin browser session in Axum, check Origin and CSRF on writes, keep device credentials on the device, and preserve the separate Pairing approval and reviewer authorization paths. A loopback test/local issuer exercises the real authorization-code, callback and token validation path. Production builds exclude mock sign-in capability and production configuration rejects local/mock auth selection or test issuer configuration.
- Reuse the GitHub App linking and Project alias/merge operations, including folders tracked before Git. The owner sees all their Projects. Profiles start public and can opt out. Private-repo and unlinked Projects start owner-only, including pre-existing data. Axum filters Projects before aggregating public names, totals, milestones or streaks. Next.js uses this public projection for anonymous HTML, serialized page data and both SVG embeds. Apply the policy to existing public APIs as well as pages. Withdrawing visibility applies to later reads and caches under Traction's control. Include authorized reviewer access and the existing public Linked Repo requirement for Submission Eligibility in regression coverage.
- Render **Logged Hours** on live pages using existing merged Work Buckets. The owner receives initial totals, SSE updates and recovery after a missed update. Derive Build Stories (e.g. an evidenced fail-to-pass loop), Craft Breakdown (Human Active, AI Leverage, debugging/verification), deep-flow streaks and comfort-zone growth deterministically from available signals. Document the derivation, units, overlap and missing evidence for each. Show evidence limits where an older Ruleset or reduced Telemetry Tier lacks detail. Keep unsigned Timeline Marks labelled when used. Historical or overlapping clocks must not inflate totals. Shared cards and GitHub README badges render the same public view.
- Compare Traction, Hackatime, Lapse and relevant Hack Club trackers across privacy, passive tracking, productive-struggle accuracy with AI, low-spec RAM and reviewer audit speed. Cite versions, sources, comparable hardware/workloads and measurement dates. Explicitly mark unavailable measurements.
- Publish the Open Traction Ingestion Spec for the authenticated loopback event endpoint and `traction ingest`. Reuse schema v1 validation and reason codes in traction-core and daemon-side routing. Show a deterministic third-party Adapter contributing a real event. Retain Host, Origin, bearer-token, value-free errors and daemon-only file mutation rules. Add T3 Code process-parent attribution and canonical Git worktree deduplication across orchestrator and supported underlying Harness observations. Keep unrelated sessions distinct. Never scan or lock T3's state database or a Codex SQLite database.

### Hosting evidence

| Monthly scenario | Step 4 baseline | Ceiling | Headroom before Step 6 changes |
|---|---:|---:|---:|
| 15,488 MAU / 109,759 logged hours | $167.95 | $300.00 | $132.05 |
| Documented peak | $450.28 | $500.00 | $49.72 |

The table is the starting budget. Step 6 passes only after recomputing both all-in totals from the mixed workload and dated provider prices. [Prior cost model](../../docs/cost-model.md) · [Load and cost ledger](../../docs/gate-ledger.md#step-4-exit-gate)

- Run reproducibly in GitHub Actions against a single-host stack with real Traction server, Postgres, the release standalone Next.js app behind the Axum proxy, Axum SSE and a compatible blob store. The same load driver accepts an explicit deployed base URL. Preserve the Step 4 ingest ladder and measure web traffic, active SSE clients, delivery/reconnects and submitted Frame storage alongside ingest. Publish revision, topology, seed, workload mix, sample periods, errors, latency, CPU, RSS, traffic bytes, relation/index sizes, object sizes and operation counts. Separate measured quantities from monthly usage assumptions.
- Size **Frame storage** from submissions per month × measured archive bytes with representative Frames × retention, with explicit Frames per submission, redaction/expiry mix, object operations and backup policy. Reconcile against the old 5 MB bundle assumption and account for Frame indexes in Postgres. Count only submitted objects in hosted storage. Calculate **web/SSE** load from page visits, response sizes, concurrent streams, time connected, update cadence, reconnects and bytes per event. Measure Axum and Next.js process-tree CPU and RSS at the same sampling times. Use their combined demand plus other host services, disk and bandwidth to check included host capacity and price any required tier change.
- Give both scenario input tables. Carry the documented peak assumptions (three times baseline submission volume, twice backup volume, larger host and $100 Jev cap versus $40 baseline). Explicitly size peak web/SSE concurrency and show sensitivity to larger Frames, retention and traffic. Retain all baseline cost lines, including domain, mail, backups, operations, egress and amortized setup. Reprice with dated provider sources, currency and applicable tax assumptions. Avoid double counting storage or free allowances. Report net change and remaining headroom for both scenarios. With the Step 4 bases held fixed, the allowable **net** increments are $132.05 and $49.72 respectively. Fail the gate for missing measurements or either unrounded total above its ceiling. A full billing cycle is unnecessary.

## Testing Decisions

| Observable seam | Evidence to collect during implementation |
|---|---|
| Installed command and packaged daemon | Clean per-user install, idempotent reinstall, working upgrade, failed-upgrade recovery, doctor, preview, uninstall, purge and reinstall through advertised channels. Use real processes, config, local SQLite/WAL and OS login entries in isolated user locations. Verify cold timing, identity and data survival. Run the headless Idle Budget and report Tray Helper figures separately. |
| HTTP submission and direct SQL | Extend existing Postgres Verdict/account-erasure and submission/4g tests. Use distinct submitter and reviewers. Check direct DELETE/UPDATE/TRUNCATE refusal, unrelated history survival, 0/1/5/6-window boundaries, configurable limit, cross-key history, no-Anchor and mismatch precedence, and successful resubmission after sync. Keep Postgres-backed tests on Linux per ADR 0006. |
| Browser through the Axum proxy to the standalone Next.js build | Exercise navigation, OIDC, new/returning users, logout, Project linking/merge, public and private reads, two distinct owners, sharing and SSE reconnect. Run seeded examples through the same queries as production. The local issuer substitutes only for the external identity provider. |
| Local Ingestion Bus and real Harness activity | Compare CLI and HTTP acceptance and refusals. Use a real T3-orchestrated child in a linked worktree and an independent same-repo control. Verify Project identity, counts and time through the normal daemon output. |
| Release and single-host measurements | Use the same release revision for cross-platform CI, a production web build and same-host browser tests, downloadable artifacts, design-seam lint, AGPLv3 license/notices/corresponding source, mixed-load reports, cost inputs and the 11-criterion evidence ledger. Clearly identify historical evidence reused and the matching release regression run. |

## Out of Scope

Step 5 disposition (b) accepts the honest-exporter Vault swap as the existing redaction signal. Static-Frame tuning (d) belongs to desktop dogfooding. The injectable server clock (e) is accepted fixture debt. The extra live walkthrough fixture (f) was waived. Step 6 implements (a), (c) and the lifecycle commands in (g). The MV3 reference Adapter and new browser research-credit Ruleset need separate decisions. The 1,000 weighted Projects figure is a post-launch adoption objective.

## Further Notes

The final sign-off has three open boxes. The first requires zero design-seam violations, AGPLv3 compliance evidence and verified Windows, macOS and Linux artifacts. The second requires the two measured cost projections above. The third requires evidence against every numbered bounty criterion, including the signed-off walkthrough from Ticket 30. The operator records links, results, limits and the release revision, then requests human sign-off. [Step 6 exit gates](../../docs/steps.md#exit-gate-bounty-win-condition) · [Bounty criteria](../../docs/criteria.md) · [Design seam](../../docs/design-tokens.md)

### Serial tickets

01. [Guard Verdict deletion](issues/01-verdict-delete.md)
02. [Bound the post-Anchor tail](issues/02-unanchored-tail.md)
03. [Package the CLI and Tray Helper](issues/03-release-archives.md)
04. [Sign releases when credentials are configured](issues/04-platform-signing.md)
05. [Install and start on Linux](issues/05-linux-install.md)
06. [Install and start on macOS](issues/06-macos-install.md)
07. [Install and remove through Homebrew](issues/07-homebrew.md)
08. [Install and start on Windows](issues/08-windows-install.md)
09. [Upgrade and recover a working installation](issues/09-upgrade.md)
10. [Diagnose a local installation](issues/10-doctor.md)
11. [Preview and remove an installation](issues/11-uninstall.md)
12. [Purge verified local data by consent](issues/12-purge.md)
13. [Serve the install landing page through the design seam](issues/13-landing.md)
14. [Enforce the design seam across shipped interfaces](issues/14-design-lint.md)
15. [Sign in through Hack Club OIDC](issues/15-oidc.md)
16. [Run the browser login against a local test issuer](issues/16-local-oidc.md)
17. [Link and merge Projects from the web](issues/17-connections.md)
18. [Publish a profile with Project visibility controls](issues/18-visibility.md)
19. [Stream Logged Hours to the dashboard](issues/19-live-dashboard.md)
20. [Explain Build Stories and Craft Breakdown](issues/20-stories-craft.md)
21. [Show deep-flow streaks and comfort-zone growth](issues/21-streaks-growth.md)
22. [Share a profile card and README badge](issues/22-embeds.md)
23. [Publish a reproducible tracker comparison](issues/23-comparison.md)
24. [Ingest a community Adapter event](issues/24-community-ingest.md)
25. [Count a T3-orchestrated session once](issues/25-t3-code.md)
26. [Verify the release lifecycle and corresponding source](issues/26-release-evidence.md)
27. [Measure ingest, web and SSE together](issues/27-mixed-load.md)
28. [Verify both monthly cost ceilings](issues/28-monthly-cost.md)
29. [Assemble the bounty sign-off ledger](issues/29-criteria-ledger.md)
30. [Explain Anomaly Pins and complete the timed reviewer walkthrough](issues/30-readable-anomaly-pins.md)
