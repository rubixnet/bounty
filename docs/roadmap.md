# Sub-Step Roadmap

Each Step in `docs/steps.md` is split into sub-steps sized for one fresh session (under ~150k tokens). Run every sub-step the same way:

1. Start a fresh session (`/clear`).
2. `/grill-with-docs Step Nx from docs/roadmap.md` (skip this for 1a and 1b, which were grilled on 2026-11-24).
3. `/to-spec` writes `.scratch/step-Nx/spec.md`.
4. `/to-tickets` writes `.scratch/step-Nx/issues/NN-*.md`.
5. `/clear`, then run `/implement .scratch/step-Nx/issues/NN-*.md` once per ticket, clearing context between tickets.
6. At the end of the sub-step, run `/code-review` and tick its gate items. At the end of a Step, get human sign-off before moving on.

The gates below are excerpts from `docs/steps.md`. A Step is complete only when every gate item passes on all 3 OSes in CI.

## Step 1: Passive daemon and the 3 Harnesses

| Sub-step | Scope | Gate items it owns |
|---|---|---|
| **1a: Foundation** | Install Rust (`rustup`, pinned in `rust-toolchain.toml`), AGPLv3 `LICENSE`, Cargo workspace, private GitHub repo with a 3-OS CI matrix (create it only after the human confirms). `traction-core`: `TractionEvent`, canonical JSON. `traction-daemon`: single-instance lock, SQLite WAL with a single writer, ingestion bus (UDS + `127.0.0.1:41937`, bearer token, Host/Origin checks). | Ingestion bus rejects bad token, Host and Origin. No raw text in SQLite. |
| **1b: Project Router** | Project root resolution (git root → nearest marker → session start folder) and `--git-common-dir` worktree collapse without `index.lock`. `dir:`/`git:` IDs and migration. Folder exclusions. File watcher emitting `FILE_MUTATION` events (always on per ADR 0001; Harness attribution only inside exact hook windows or one documented fallback window for log-tailed Harnesses; no retroactive attribution across daemon downtime). `.tractionignore`. Hardened `git` wrapper (plumbing allowlist, `--no-optional-locks`, `core.fsmonitor=false`, `core.hooksPath=/dev/null`, strict timeout, skip `$HOME`-rooted repos). `TractionEvent` schema room on `schema_version: 1`: optional `cwd` plus a closed `attribution_source` enum reserving browser/editor Adapters (full Open Ingestion Spec stays in 6d). | 3 repos + 1 worktree + 2 non-Git folders route correctly. `git init` migrates history. Hand edits emit `FILE_MUTATION`. Red-team fixture: a repo-local `core.fsmonitor` never executes. |
| **1c: Claude Code Adapter** | Install the `claude` CLI. Installer merges HTTP hooks (`timeout: 1`, `onFailure: continue`, token via `allowedEnvVars`, never `WorktreeCreate`) with a version check. Hook `PreToolUse` alongside `PostToolUse`/`PostToolUseFailure` so every Claude tool call opens and closes an exact hook window (`TOOL_PRE`→`TOOL_POST`/`TOOL_FAIL`). Stale-turn timeout (`STALE_TURN_TIMEOUT` = 10 min) for every open Attribution Window, log-tailed turn windows and hook windows alike: an open window whose session has produced no event for that long before a mutation stops claiming it, so a crashed, `kill -9`ed or unterminated turn or tool call (Codex rollout, Claude JSONL fallback, a killed Claude Code mid-tool) stops claiming manual edits instead of holding until daemon restart; the shared mechanism lands here and OpenCode and Codex (1d) inherit it. `/stop-track` and `/resume-track` blocking. JSONL tailer fallback with offsets persisted. Fixtures from real runs that use synthetic prompts. Future polish (not 1b): a `traction --dry-run` installer flag that prints the hook merge without writing it. | Stopped daemon doesn't block Claude. `/stop-track` halts recording. Restart resumes from saved offsets. |
| **1d: OpenCode + Codex Adapters** | Zero-dependency `@traction/opencode-plugin` (`plugin` and `plugins` keys, 15 ms timeout, `pnpm test/typecheck`). Read-only `time_updated` poller that runs only while `opencode` is alive. Codex rollout tailer (event mapping, Windows share flags, Desktop vs CLI detection, never `*.sqlite`). Confirm the Codex error record type. 1d-i (Codex) and 1d-ii (OpenCode plugin, DB poller, live coverage, cross-Harness gate test) are signed off (CI run 47261221880, green on all 3 OSes). | Zero duplicates across all 3 sets of fixtures. Stopped daemon doesn't block OpenCode. |
| **1e: Controls, Auto-start, Budget** | Built (awaiting the 3-OS CI run and human sign-off): Device Pause in the daemon (`device_pause` table; drops Harness events, `FILE_MUTATION`, Presence Minutes and Frame grabs; survives restart); `POST /v1/pause`, `POST /v1/resume`, `GET /v1/pause` and `traction-daemon pause [30m\|2h]` / `resume` / `pause-status`; the Tray Helper `crates/traction-tray` (separate process, outside the workspace; menu, icon, `Ctrl+Alt+Shift+P` hotkey); `traction-daemon install\|uninstall autostart` (HKCU Run, LaunchAgent, `systemd --user` plus XDG autostart, never a Screen Recording prompt); and the `budget` CI job running `traction-budget` (macOS gates `phys_footprint`). Deviations and the gate ledger: `docs/steps.md` (Step 1), `docs/gate-ledger.md`. | Tray Pause halts recording. Idle RSS <15 MB, CPU <1%. |

## Step 2: OS presence, Three Clocks, struggle signals

| Sub-step | Scope |
|---|---|
| **2a: OS Presence** | Foreground window categories (without storing raw private window titles), idle timers, Wayland degradation, a way to map the focused IDE to its Project. Resolve the macOS Input Monitoring permission question. Emit privacy-safe activity rollup buckets every 1–5 minutes: window-switch rate, app-category share (`ide`, `terminal`, `browser`, `ai_desktop`, `other`; reconcile with the `steps.md` Step 2 category list in the 2a grill), key/mouse cadence and inter-event timing entropy, HID-injection ratio (filled by 2b's detector), and `telemetry_tier` so Wayland and other reduced-signal sessions degrade cleanly instead of reporting zeros. Counts and ratios only, never keystrokes, titles or URLs. |
| **2b: Injected HID + Cadence** | Detection of `LLKHF_INJECTED`, synthetic `CGEventSource` input and evdev/uinput input. Entropy check for robotic timing. Fixture showing jiggler time routed to Unverified Autonomous Time. |
| **2c: Three-Clock Aggregator** | 60-second Work Buckets, the >90 s rule, `STOP_FAILURE`/`SESSION_END` close open timers, simulation test (10m agent / 0m human). |
| **2d: Struggle Signals** | Prompt specificity (repo symbol index), friction loops, rolling 30-day comfort baseline. Anti-spoof scoring over the 2a rollup buckets: dev-loop interleaving credit (`ide`/`terminal`/`browser`/`ai_desktop` switching that sits around real work) vs. decay for unanchored `browser`/`other` drift, plus downstream outcome anchoring (credit is confirmed by later `FILE_MUTATION`s, commits and Harness turns). Gate: the verified-struggle simulation. |

## Step 3: Vault, hash-chain, review and redaction

| Sub-step | Scope |
|---|---|
| **3a: Hash-Chain in core** | Signed, domain-separated Chain Links over Work Buckets, Activity Rollups and commit oids (frames reserved as `frame_digest`), the Device Signing Key, sealing in the finalizer, frame-less Audit Bundle export and the offline `verify` command. Gate: tampering, deletion and insertion all fail (`tamper_red_team.rs`). Specced in `.scratch/step-3/`. |
| **3b/3c S1: Capture tracer** | `traction-daemon capture-frame` child (native grabs, 720p, dHash, lossy WebP, salt, domain-tagged `frame_hash`), the encrypted Vault (`vault.key`), Frame Records through the single writer, `frame_digest` sealed per window, `visual-proof enable/disable/status`, local-jitter schedule. Gate 1 (records): an edited, deleted or inserted Frame Record fails `verify --data-dir`. Ticket `.scratch/step-3bc/issues/01-capture-tracer.md`. |
| **3b/3c S2: Capture policy** (built; Gate 3 awaits Linux/Windows CI and human sign-off; ticket `.scratch/step-3bc/issues/02-capture-policy.md`) | Screen Recording prompt only in `enable`, the active-Project, category and denylist rules (password managers, private windows, `.env`), event triggers with a 20 s floor, the server Capture Nonce schedule, 45-day retention with pins and a 2 GB cap. Gate 3: zero Frames while a sensitive window has focus. |
| **3b/3c S3: Bundle and verification** | `tar.zst` `.traction-bundle` with `bundle_schema: 2`, Redaction (Vault file deleted, record kept), core frame verification codes, archive hardening, the server's schedule check and verified frames for `JevEngine`. Gates 1 (vault bytes), 2 and 4. |
| **3b/3c S4: Review & Redact UI** | `submit --review`, a one-time code and cookie session, the embedded `/submit` filmstrip with live `% redacted`, Export and Submit. Gate 2 again through the UI. |

All four slices are specced in `.scratch/step-3bc/spec.md`. The offline item (Step 3 Build 2, third bullet) is already met by Step 4 S1.

> **Deferral recorded 2026-11-26:** only 3a is built now. Sub-steps 3b and 3c (Step 3 Exit Gate items 2 and 3) follow Step 4, like 1d/1e were deferred past Step 2, and must pass before Step 5. `frame_digest` is already signed into every Chain Link as 32 zero bytes, so they add no chain format change.

## Step 4: Server, Anchors, DecisionEngine

Step 4 is one spec in five tracer-bullet slices (`.scratch/step-4/spec.md`, tickets in `.scratch/step-4/issues/`), replacing the earlier 4a to 4d plan. Each slice fits one fresh session.

| Slice | Scope |
|---|---|
| **S1: Anchor tracer** | The thinnest path from a real daemon to a live total: `traction-server` crate (Axum, runtime SQLx, embedded migrations, native monthly partitions), the dev `AuthProvider`, Pairing with pinned Device Signing Keys and hashed device tokens, the daemon sync client, `POST /v1/anchors` with per-item validation, and SSE live totals. Records the Step 4 deviations (Linux-only Postgres/MinIO CI, frame tampering moved to 3b/3c). |
| **S2: Trust on the timeline** | Anchor timing flags (`late_anchor`, `offline_buffered`, `clock_skew`), multi-device overlap merging, Project metadata and visibility, roles, `DELETE /v1/me`, unsigned Timeline Marks, the timeline API, and the Hack Club OIDC `AuthProvider`. |
| **S3a: Submission path** | `BlobStore` (R2 and local), bundle upload and `complete`, verification against every Anchor and the live-synced rows, the `DecisionEngine` seam and `HeuristicEngine` (zero network). Gate: the red-team suite (backdating, cut tail, rewritten rows, changed `frame_digest`, two-device clock skew). |
| **S3b: Ecosystem and scale** | GitHub App linking and commit fetch, alias-only Project merge, soft build provenance, the load test (<50 ms p95, <512 MB) and the itemized cost model (<=$300, cap $500), `docs/deploy.md`. |
| **S4: JevEngine** | Install the TypeSafe skill first. `v1/systemone` contract tests, the `"other"` choice, score distributions, WebP to JPEG, hard spend limit with fallback, the 3-way router. |

## Step 5: Fraud Squad and red team

| Sub-step | Scope |
|---|---|
| **5a: Audit Pipeline + Eligibility** | Specced in `.scratch/step-5/spec.md`. Submission Eligibility refused at `POST /v1/bundles` (`not_linked`, `repo_not_public`) and re-checked live at `complete` (fails closed), `repo_visibility_changed` reviewer flag; signed change evidence (`file_mutations`, `agent_cloud_sec`) under `traction-rules/2`; `HeuristicEngine` `heuristic/2` (Zero-Change Stretch, Impossible Offline Cloud Session, `% redacted`) with thresholds in `[heuristic]`; the ranked audit report of Anomaly Pins stored at `complete`. Records the four Step 5 scope deviations in `docs/steps.md`. |
| **5b: Reviewer View** | Specced in `.scratch/step-5/spec.md`. 4-track flamegraph, frame scrubber, verdicts, `ProjectDbExporter`. Session Audit Strip: a time-aligned strip overlaying the activity rollup buckets (window-switch rate, app-category share, cadence entropy, HID-injection ratio, `telemetry_tier`) against `FILE_MUTATION`s, Git commits and Harness turns, so a reviewer can tell a debugging loop from unanchored browsing or synthetic input at a glance. A minimal reviewer UI is allowed here; the Hack Club design seam is not. |
| **5c: Red Team** | Specced in `.scratch/step-5/spec.md`. All 4 attacks automated against the live stack (attack 1 needs 1d), plus a timed walkthrough that a reviewer finishes in under 2 minutes. |

Order: `3b -> 3c -> 5a -> 1d -> 5b -> 5c` (1d lands between 5a and 5b; 1e before Step 6). Gate-proving happens only at human sign-off; no Step 5 Exit Gate box is ticked by a sub-step.

Future polish (Step 5, not Step 1b): `traction doctor` (checks daemon, token, hooks, plugin and tailers, and reports what is wrong) and a clean `traction uninstall` that removes hooks, plugin registration, auto-start entries and local data without touching anything Traction did not write.

## Step 6: Frontend and expansion

| Sub-step | Scope |
|---|---|
| **6a: Design Seam + CI Lint** | `packages/ui/src/design-seam/`, lint rule for seam violations. |
| **6b: Landing + Install + Auth** | Install one-liners for each OS, Login with Hack Club, GitHub linking UI, Project merge UI. |
| **6c: Profiles + Live Dashboard** | Public-by-default profiles (names only, never paths), Build Stories, Craft Breakdown, streaks, badges. |
| **6d: Comparison + Ingestion Spec + T3 Code** | Comparison page, Open Traction Ingestion Spec, T3 Code dedup. Lightweight reference MV3 browser extension Adapter (turns on the reserved `browser_extension` `attribution_source`): classifies the active tab's hostname strictly locally into closed buckets (`dev_docs`, `localhost_preview`, `web_ai`, `other_web`), sending only the bucket, never URLs or titles. `dev_docs` and `web_ai` time earns extended research credit, exempt from 2d's unanchored-drift decay. Gate: everything in `criteria.md`. |
