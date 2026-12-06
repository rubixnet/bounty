# Step 5: Fraud Squad and Reviewer Audit System (YSWS Readiness)

Status: ready-for-agent

Source: `docs/steps.md` (Step 5 Build 1-4 and Exit Gate; Step 3 and Step 4 scope deviations), `docs/roadmap.md` (5a-5c), `docs/protocol.md`, `docs/criteria.md`, `GLOSSARY.md`, `docs/adr/0001`, `0002`, `0004`, `0005`, `0007`, `.scratch/step-5/notes.md` (the ten grill decisions of 2026-11-27, treated as settled), and the AGENTS.md invariants "Single Source of Shared Types" (rule 5), "Zero Mocking of Core Mechanics" (rule 4), "Zero Raw Content Persistence", "Zero LLM Trust Boundary", "Offline & Local Models" and "Jev Integration (Step 4)".

**One spec, three slices.** Locked order: `3b -> 3c -> 5a -> 1d -> 5b -> 5c` (3b/3c are built and signed off on this branch). Each slice is sized for one fresh session (~150k tokens); if one does not fit, split that slice, not the spec. `5d` (`traction doctor` / `traction uninstall`) is optional, after 5c sign-off, and outside the Step 5 Exit Gate.

**Dependency on Step 1d (OpenCode plugin).** Step 1d is *not* on this branch. 5a does not need it. 5b needs it only for fixtures (the multi-hour "scripted loop" Project is an OpenCode prompt loop). 5c attack 1 needs it, and so does the walkthrough's scripted-loop fixture if built live rather than seeded. Every item that depends on 1d is marked **[needs 1d]**. Seeded fixtures (built with the real daemon pipeline, see 5b) can stand in for the loop *shape* in 5b only; 5c attack 1 must run a real OpenCode prompt loop (no deviation, notes decision 1).

## Gate items this spec owns

- [ ] **Gate 1** (Step 5 Exit Gate 1): all 4 red-team attacks are detected automatically and surfaced prominently in the reviewer view. *(5c; attack 1 [needs 1d])*
- [ ] **Gate 2** (Step 5 Exit Gate 2): an unfamiliar reviewer audits a multi-hour test Project and distinguishes real struggle from a scripted LLM loop in under 2 minutes. *(5b builds the fixtures and walkthrough; the human times it; 5c records the result in `docs/`. The automated proxy test is in 5b.)*
- [ ] Build 1 (Submission Eligibility) and Build 2 (audit verification pipeline) are met by 5a; Build 3 (reviewer view, verdict, export) by 5b; Build 4 (red team) by 5c.

### Step 5 scope deviations (recorded in `docs/steps.md` by 5a, at the top of the Step 5 section)

1. **"Zero-AST-delta stretches" becomes the Zero-Change Stretch** (notes decision 4). Traction has no AST or diff-size signal and, by the Zero Raw Content invariant, must not grow one. The signal is a run of Logged time with no signed change evidence.
2. **"Shadow Diff / AST Velocity" (flamegraph track 2) becomes Change Velocity**: file-mutation and commit counts per minute, never diff text or AST data. "Diff stats" in the Frame Scrubber are those counts.
3. **"Exit-code context" in the Frame Scrubber is the count of `TOOL_FAIL` Timeline Marks** (unsigned, labelled so). Exit codes themselves are never stored.
4. **Postgres-backed tests run on Linux only** (Step 4 deviation 1, ADR 0006, still applies). Everything not needing a database runs on all 3 OSes.

## Terminology (read first)

| Wording | Canonical term | Notes |
|---|---|---|
| Fraud flag, suspicious stretch, red flag | **Anomaly Pin** (new) | A ranked, time-bounded finding on a submission (a stretch of minutes, a kind, a reason code, a severity), computed by the audit pipeline and shown to reviewers. Not a ban, not a Triage colour. |
| Idle stretch, AST-delta-zero | **Zero-Change Stretch** (new) | A run of at least `zero_change_stretch_minutes` consecutive Project minutes with Human Active Time or Agent Compute Time and no signed change evidence. Computed from signed Work Bucket fields only (ADR 0005). |
| Fake offline AI | **Impossible Offline Cloud Session** (new) | A minute that was anchored `offline_buffered` and holds Agent Compute Time from a `cloud_api` Harness. A cloud model cannot run with no network, so it is Yellow plus an Anomaly Pin; never Red alone. |
| Approve / Deflate / Flag | **Verdict** (new term for the human decision; note `decision.rs` has an engine-colour enum also named `Verdict`, see Implementation Decisions) | The reviewer's decision on a submission. Triage is the engine's routing; a Verdict is the human's. |
| Eligible | **Submission Eligibility** (existing, ADR 0002) | True only with a public Linked Repo. Refusal is never a Triage colour. |

5a adds **Anomaly Pin**, **Zero-Change Stretch** and **Impossible Offline Cloud Session** to `GLOSSARY.md`; 5b adds **Verdict** (and renames the code enum, see below) and sharpens **Triage**'s "Avoid: Verdict".

## Problem Statement

A Hack Club reviewer facing a 30-hour submission has no way to audit it in minutes. The server already verifies chains, Anchors and live rows at `POST /v1/bundles/{id}/complete` and stores a Triage colour with reason codes, but: anyone can submit a Project with no public repo (the ADR 0002 rule is not enforced); several of the signals `docs/steps.md` promises do not exist (`% redacted` is carried but never judged, no Impossible Offline Cloud Session, no change-evidence signal); there is no reviewer surface at all (only raw JSON), no verdict log, no export to Hack Club's Unified Projects DB; and none of the four attacks Step 5 names has been run against the live stack, so we do not know which are caught and whether a human sees them.

## Solution

**5a** makes submission refuse ineligible Projects with value-free reason codes, and upgrades the audit pipeline at `complete` so every check Step 5 names is computed, stored as a typed audit report with ranked Anomaly Pins, and (where a rule says so) reflected in the Triage colour. **5b** adds a static, no-build reviewer UI under `/review/` with the 4-track Struggle Flamegraph, Anomaly Pins front and centre, a Frame Scrubber over hash-verified Frames, an append-only Verdict log, and a `ProjectDbExporter` trait with a structured JSON audit exporter and a config-gated Unified Projects DB stub. **5c** runs all four attacks against the real stack, fixes gaps test-first, and records the timed walkthrough.

## User Stories

1. As a teenager with a private-repo Project, I keep full tracking and my owner-visible stats, and I am told clearly (with a value-free code) that I cannot submit it, so that I know to link a public repo instead of wondering why.
2. As a teenager with an unlinked Project, I get `not_linked` at upload start, so that I do not upload 64 MB first.
3. As a teenager, I am never accused of fraud because my repo is private, so that eligibility never looks like a Triage colour.
4. As a reviewer, I see when a repo went private after submission as a `repo_visibility_changed` flag, so that I know the commits I would align against are gone, without anything being auto-revoked.
5. As a reviewer, I open a submission and the most suspicious stretches are already ranked on screen, so that I need no clicks to see where to look.
6. As a reviewer, I see the Zero-Change Stretches, the `% redacted` figure, any Impossible Offline Cloud Session and any synthetic-HID minutes as separate named findings with minutes and start/end times, so that I can judge each.
7. As a reviewer, I see one flamegraph with four synchronized tracks (Human vs Agent vs Unverified Autonomous Time; Change Velocity with commit alignment; Friction Arcs; Anomaly Pins), so that I can tell a debugging loop from a scripted loop at a glance.
8. As a reviewer, I click an Anomaly Pin and jump to that stretch on every track, so that I can inspect it in one action.
9. As a reviewer, I click any timestamp and see the hash-verified Frame nearest it, or a `REDACTED_BY_USER` / `EXPIRED` badge, with the Harness IDs, change counts and `TOOL_FAIL` count of the minute, so that I can compare what was happening with what the screen showed.
10. As a reviewer, anything derived from Timeline Marks is labelled `unsigned` on screen, so that I never mistake it for proof.
11. As a reviewer, I approve, deflate (giving the hours I approve) or flag a submission with a closed-enum reason code and an optional note, so that the decision is recorded.
12. As a reviewer, I can change my mind by appending a new Verdict; the latest wins and the history remains, so that nothing is lost.
13. As a Fraud Squad lead, I know a reviewer cannot Verdict their own submission, so that review is impartial.
14. As a Fraud Squad lead, I know no Verdict ever changes the Work Buckets, so that Logged Hours stay what the device recorded.
15. As a Hack Club program owner, I export a structured JSON audit report (hours, Verdict, reason codes, repo URL, verification result) with no paths or usernames, so that a third party can review it impartially.
16. As a Hack Club program owner, I can turn on a Unified Projects DB exporter by config, so that approved hours flow to the Airtable base once credentials exist.
17. As a user running a local model offline (for example `ollama`), my offline hours stay clean and never raise an Anomaly Pin, so that privacy-minded and offline users are not penalized.
18. As a reviewer, a cloud-API Harness claiming offline Agent Compute Time is Yellow with a pin, so that I look at it, but it is not Red by itself, so that a flaky clock does not condemn a user.
19. As a user who redacted some Frames, my `% redacted` is shown to reviewers and never makes the submission Red, so that redaction stays a privacy right with a visible cost.
20. As a self-hoster, I run Step 5 end to end with `HeuristicEngine`, `LocalBlobStore` and the JSON exporter, with no Jev, R2 or Airtable.
21. As an operator, the reviewer UI needs no build step and no npm packages, so that it adds nothing to the $300/mo budget or the supply chain.
22. As a red-team lead, each of the four attacks runs against the real stack in CI and fails the build if it stops producing a pin or a chain/visual audit failure, so that detection cannot regress silently.
23. As the human sign-off, I can run a timed walkthrough on seeded multi-hour fixtures and record the result, so that Exit Gate 2 rests on a real measurement.
24. As a maintainer, every reviewer-visible signal comes from a field the server already verified or from a clearly `unsigned` mark, so that no Anomaly Pin depends on anything a forged Timeline Mark could invent.

## Architecture invariants (every slice)

- **Eligibility is not Triage** (ADR 0002, notes 3). It is refused before a bundle exists. It never adds a Triage reason, and a refusal body carries only a value-free code.
- **Ineligible is not fraud; Yellow is not guilt.** No Anomaly Pin and no Verdict is an automatic ban or approval. There is no ban variant anywhere (existing `Triage` invariant).
- **Verification stays at submission** (ADR 0004). 5a's checks run inside `complete`, after the existing deterministic checks, and the server stays a consumer of the core verifier. A deterministic failure is still Red before any engine runs.
- **Signed beats unsigned** (ADR 0005). Anomaly Pins and Triage rules may use only: signed Work Bucket and Activity Rollup fields, verified chain/Anchor results, Frame Records, server-recorded timing flags, and GitHub facts. Timeline Marks inform only the human in the UI and are labelled `unsigned`.
- **Zero Raw Content.** Nothing new in any payload, table, report, export or UI may hold a prompt, path, file name, window title, `cwd`, `model_id`, commit message or diff. A canary test (existing house pattern) covers the audit report, pins and export.
- **Single Source of Shared Types.** Any new wire or signed type (`WorkBucket` fields, reason-code enums shared with the daemon) lives in `traction-core`.
- **Reviewer role gates every reviewer endpoint**; the owner may read only their own submission's *state* (`submitted`, never the colour or pins), as today ("The submitter is told only `submitted`").

## Slice 5a: Audit pipeline and Submission Eligibility (tracer: a real daemon bundle for a public Linked Repo produces a stored audit report with Anomaly Pins; the same Project with a private repo is refused at upload start)

Needs no 1d.

### 5a-1 Submission Eligibility (ADR 0002)

- `POST /v1/bundles` refuses with `422` and a value-free reason code, before presigning anything: `not_linked` (no row in `linked_repos` for the user and Project, resolving aliases) and `repo_not_public` when the stored `repo_private` is true or the stored check is older than the configured staleness bound and the live re-check says so.
- `linked_repos` gains `repo_private` (bool) and `checked_at_ms`. The link call stores them (the GitHub repo response already carries `private`; the existing client reads only `id`, `full_name` and push access, so the repo-access call is extended to read visibility). `POST /v1/github/projects/{id}/sync` refreshes both.
- `POST /v1/bundles/{id}/complete` re-checks the repo with the installation token before verification. If now private, the submission is refused with `repo_not_public` (the bundle stays `pending`, so the user can make it public and retry within expiry). If the live check itself fails (rate limit, GitHub down), `complete` fails closed with a retryable error (`github_unavailable`, `Retry-After`), never silently passing.
- After a successful submission, a later `sync` that finds the repo private sets a reviewer-visible `repo_visibility_changed` flag on the submission (stored with the audit report); nothing is revoked and no Triage colour changes.
- Private and unlinked Projects stay fully tracked and owner-visible; only submission is refused.
- The daemon `submit` command surfaces the two codes as readable messages (it already knows the endpoint's error shape).

### 5a-2 Signed change evidence and cloud-compute attribution (core)

The signed `WorkBucket` has `commits_human` / `commits_agent` but no per-minute file-change count, and no way to tell which Agent Compute Time came from a `cloud_api` Harness. Both are needed by Decisions 4 and 5, and by ADR 0005 they must be signed, so a slice adds them (notes 4).

- `WorkBucket` gains two counters: `file_mutations` (every `FILE_MUTATION` recorded in the minute, whatever its attribution; counts only) and `agent_cloud_sec` (the part of `agent_compute_sec` from Harnesses whose `network_class` is `cloud_api`; never above `agent_compute_sec`). Counts only, no free-text slot.
- A new Ruleset ID (`traction-rules/2`) records the change, per the glossary rule that any change to scoring data means a new ID once buckets leave the device. `validate_*` gains the two invariants (`agent_cloud_sec <= agent_compute_sec`, counters bounded per minute). The new fields are part of the row digests in the Chain Link payload, so `bundle_schema` and the chain's digest rule are affected: **existing sealed `traction-rules/1` rows must keep verifying** (the mechanism is a ticket decision, see Open question 3).
- The daemon finalizer and rollup populate the fields from the events it already stores. Local-model and manual minutes contribute zero to `agent_cloud_sec`.
- Server: `work_buckets` gains the typed columns, the live-sync equality check and `fetch_buckets` carry them, and a property test proves the exact round trip.

### 5a-3 Audit pipeline at `complete`

`evaluate` is extended; the audit report is stored beside the `triage_decisions` row (one `submission_audits` row per bundle, with its Anomaly Pins). Items:

| Check | Source (signed or server-recorded only) | Colour effect | Anomaly Pin |
|---|---|---|---|
| Chain continuity vs live Anchors | existing `verify_opened` + Anchor comparison | existing Red (`anchor_missing`, `anchor_mismatch`, `rows_mismatch`, ...) | Red-severity pin per failure, with the failure code |
| `% redacted` | existing `redacted_user_pct`, `expired_pct` | Yellow at or above `[heuristic] redacted_yellow_pct`; **never Red**; Expired Frames counted apart, as today | one pin when over the share |
| Impossible Offline Cloud Session | server `work_buckets.offline_buffered` AND signed `agent_cloud_sec > 0`; minutes grouped into runs | Yellow when the share of the Project's `agent_cloud_sec` in such minutes is at or above `[heuristic] impossible_offline_share`; **never Red on its own** | one pin per run |
| Synthetic HID | existing signed `injected_hid_detected` (Red/Yellow rule unchanged) | unchanged | one pin per run of injected minutes |
| Zero-Change Stretch | signed `file_mutations`, `commits_human`, `commits_agent` against signed `human_active_sec` and `agent_compute_sec` per minute | Yellow when any stretch is at least `zero_change_stretch_minutes` | one pin per stretch |
| `DecisionEngine` colour and its reason codes (incl. Jev) | existing | unchanged | a pin per colour-changing reason code that has no stretch of its own (for example `clock_skew`, `key_discontinuity`, `late_anchor`, `frame_timing_mismatch`) |
| `repo_visibility_changed` | 5a-1 | none (reviewer flag only) | none (shown as a flag) |

- **Zero-Change Stretch definition.** A maximal run of consecutive Project minutes, each with `human_active_sec + agent_compute_sec > 0` and `file_mutations + commits_human + commits_agent == 0`, of length at least N. A minute with no time at all breaks the run (idle is not a stretch). It supersedes the existing `long_run_without_marks` rule (which reads unsigned marks and 15-minute slots, contrary to ADR 0005's "marks never decide anything"); that rule is retired and `HeuristicEngine` moves to `heuristic/2`. Because file mutations include Manual Work and Harness edits alike, a debugging stretch spent only reading and running tests will show as a stretch; it is Yellow and a pin, never Red, which is why the threshold is generous (config, Open question 1).
- **Impossible Offline Cloud Session.** Local-model Harnesses (`ollama`) and `manual` time are never in `agent_cloud_sec`, so offline local work stays clean (AGENTS.md "Offline & Local Models"; user story 17).
- **Anomaly Pin** shape: `kind` (closed enum), `start_ms`, `end_ms`, `severity` (`info | yellow | red`), `reason_code`, `minutes`, optional integer `magnitude` (for ranking). Value-free, no free text. Ranking: severity, then magnitude, then earliest start. A submission with Green and no pins stores an empty list.
- `HeuristicEngine` stays a pure function of `TriageInput`; the new fields are added to `TriageInput` / `AnchorFlags` / `Slot` (anonymized, no user, path or Project name; the existing canary test is extended). Reason codes added to `decision::reasons`: `zero_change_stretch`, `impossible_offline_cloud_session`, `redacted_share`, `repo_visibility_changed`. `JevEngine` is unchanged (it can only escalate), and is still skipped when Red.
- Thresholds live in server config `[heuristic]` (`zero_change_stretch_minutes`, `redacted_yellow_pct`, `impossible_offline_share`), never in the core Ruleset and never in source logic.

### 5a testing seams

All with the real core verifier, real Ed25519/SHA-256 and a real Postgres 17 (Linux only, ADR 0006); GitHub replaced by the existing local test HTTP server replaying recorded real responses (extended with `private: true/false`). Core and daemon parts run on all 3 OSes.

- Core: round trip and `validate_*` of the two new `WorkBucket` fields; old `traction-rules/1` fixtures (`tests/chain_fixture`) still verify.
- Daemon: finalizer test with fixture events proves `file_mutations` counts all origins and `agent_cloud_sec` counts only `cloud_api` Harnesses (an `ollama` fixture contributes zero).
- Server, no database: `HeuristicEngine` over fixture `TriageInput`s per new reason code, run with no network; stretch detection as a pure function (boundary at N and N-1, idle minute breaks a run, a run straddling slots).
- Server, Postgres: `POST /v1/bundles` refusals (`not_linked`, `repo_not_public`); `complete` re-check flips to refused; GitHub outage fails closed; a later `sync` sets `repo_visibility_changed` without changing the colour; offline cloud minutes produce a pin and Yellow, never Red; offline `ollama` produces neither; `% redacted` over the threshold is Yellow, not Red; a stretch produces a pin ranked correctly; the canary test finds no raw text in the audit report.

## Slice 5b: Reviewer view, Verdicts, `ProjectDbExporter` and the walkthrough (tracer: a reviewer signs in, opens a submission, sees its top Anomaly Pin with no interaction, scrubs to a Frame and approves; the JSON audit export appears)

Depends on 5a. **[needs 1d]** only for the live scripted-loop fixture; the seeded fixtures below do not need it.

### 5b-1 Reviewer session and read API

- Reviewer UI is **static HTML, JS and CSS served by `traction-server` under `/review/`**, no build step, no npm dependencies; Step 6 may restyle it through the design seam (notes 6). No `apps/web/` or `packages/ui/` is touched.
- Gate: the existing `reviewer` role (config `[roles]`, by provider `sub`). A reviewer signs in through the existing `AuthProvider` (dev provider; Hack Club OIDC in production) and receives an `HttpOnly`, `SameSite=Strict` session cookie scoped to `/review` and `/v1/review`, stored as a hashed server-side session with expiry. The existing `traction_session` cookie is `Path=/auth` and is for Pairing only, and device bearer tokens do not gate the browser UI. Verdict writes carry the same double-submit CSRF check as the Pairing approve page and honour the existing foreign-`Origin` rejection. (The `viewer()` helper authenticates by device token today; the review API adds a session-based viewer beside it.)
- Read API under `/v1/review/` (reviewer role only): list submissions (colour, reasons, hours, pin count, Verdict state; filters by colour and unreviewed), one submission's audit report, pins and flags, its timeline in the existing minute shape, its Frame index, and a verified Frame image. Frames: at `complete` the server stores a Frame index (id, hash, `captured_at_ms`, trigger, redacted/expired state) from the already verified bundle; the pixels are read from the stored blob on demand with the bundle re-opened in memory and the Frame hash rechecked before serving (the server holds the blob; Step 3c decided it does not copy pixels elsewhere). A tampered or missing blob serves an explicit `frame_unverified` state, never the image.
- Owner and reviewer path/username fields (ADR 0001) stay reviewer-visible exactly as the existing timeline API; the exporter strips them.

### 5b-2 Flamegraph, pins and Frame Scrubber

- **Four synchronized tracks, one shared time axis, one cursor:** (1) Human Active vs Agent Compute vs Unverified Autonomous Time (signed buckets, merged under the 60 s cap); (2) Change Velocity (signed `file_mutations` and commits, GitHub commit alignment from `project_commits`; any unsigned mark counts are drawn in a distinct style and labelled `unsigned`); (3) Friction Arcs (signed `struggle_axes.friction` per minute, with the unsigned `TOOL_FAIL` marks as an overlay labelled `unsigned`); (4) Anomaly Pins.
- Anomaly Pins are listed first, ranked, **visible on first load with no interaction** (rendered server-side into the page data or fetched on load, expanded by default); clicking a pin moves the shared cursor and zooms every track to its stretch (one click, user story 8). The Session Audit Strip rollup overlays (`docs/roadmap.md` 5b: window-switch rate, category share, cadence entropy, HID-injection ratio, `telemetry_tier`) sit beside the tracks, as in the existing timeline response.
- **Frame Scrubber:** clicking any timestamp shows the nearest hash-verified Frame, or a `REDACTED_BY_USER` badge for a Redaction or an `EXPIRED` badge for an Expired Frame (counted apart, as Step 3c), alongside the minute's Harness IDs, change counts, `TOOL_FAIL` count (all from unsigned marks, labelled so) and the signed bucket numbers. No Frame text, titles or paths exist to show.
- Plain, dense, keyboard-navigable; no external CDN or font loads (self-contained, so a self-hoster works offline).

### 5b-3 Verdict log

- Append-only table, one row per Verdict per submission: `approve`, `deflate` (carries `approved_sec`, which must be `< submitted_sec`; `submitted_sec` is, per Project minute, min(Human Active + Agent Compute, 60 s) summed over the submission's minutes, so it never exceeds wall-clock time), `flag`; a closed-enum reason code set (defined in the ticket, covering at least: `verified_clean`, `zero_change_stretch`, `impossible_offline_cloud_session`, `synthetic_input`, `chain_failure`, `repo_visibility_changed`, `visual_proof_failure`, `other_reviewed`); and an optional reviewer note (length-capped) that is **stored for the Fraud Squad and never exported** (notes 7).
- The latest Verdict wins; earlier ones stay visible in the history. A reviewer cannot Verdict a submission whose owner is that same reviewer (by user id, aliases resolved). Verdicts never change a Work Bucket, Anchor, Triage decision or Logged Hours (they are a separate record; a test asserts the `work_buckets` rows are byte-identical before and after).
- Naming: the code already has `decision::Verdict` meaning the engine colour (`Green/Yellow/Red`). 5b renames that enum (for example `TriageColour`) so the glossary's **Verdict** (the human's) is unambiguous in code, tests and the API; the rename is mechanical and lands in the first 5b ticket.

### 5b-4 `ProjectDbExporter`

The trait does not exist in the code today (Step 4 Build 1 names the seam but only `AuthProvider` was built); 5b defines it.

- `ProjectDbExporter` trait: takes one submission's export record, returns success or a retryable/terminal error. Implementations live in `traction-server`; the record type is a plain serializable struct.
- **Export record**: Logged and approved hours, the latest Verdict and its reason codes, the Triage colour and reason codes, the repo URL (only because ADR 0002 makes it public), the verification result (verified yes/no, the failure code), the engine id and rubric version. **No** paths, usernames, device ids, notes, Frame pixels or Timeline Marks. A canary test asserts none appear.
- **`JsonAuditExporter`** (default, `$0`, no network): a structured JSON document, written on demand (`GET` by a reviewer or the Fraud Squad role) and to an optional configured directory. This is the "structured audit report export ... ready for impartial third-party review".
- **`UnifiedProjectsDbExporter`** (config-gated stub, off by default): writes the Airtable fields below through the Airtable API using a token from env or a referenced file only (the existing "secrets never inline" server rule). It is a *stub* in the narrow sense that it has not been exercised against Hack Club's live base (no credentials exist); its request building, field mapping and error handling are real and tested against a local test HTTP server shaped like the Airtable API (an external third-party service, so a test double is allowed by the Step 4 house rule).
- **Field names (researched; see sources).** The only machine-readable list found is Hack Club's own `airbridge` config for the base `Unified YSWS Projects DB`, table `Approved Projects`, with fields: `Record ID`, `GitHub Username`, `Hours Spent`, `Screenshot`, `Code URL`, `Playable URL`, `Approved At`, `YSWS-Name`, `Country`, `Description`, `Repo - Star Count`, `Archive - Code URL`, `Archive - Live URL`, `Geocoded - Country`; and table `YSWS Programs` with `Name`, `Unweighted-Total`. Traction maps: approved hours to `Hours Spent`, the public repo URL to `Code URL`, approval time to `Approved At`, program to `YSWS-Name`. The Hack Club `scare` project also documents a per-program `YSWS Project Submission` table with `Justification - Additional Justification`, `Deflation Justification`, `Resubmission Request Reason`, a status field, and a human-ticked `Automation - Submit to Unified YSWS` checkbox that no tool ticks. **Caveats, stated plainly:** this is not an official or complete schema (the airbridge file is an allowlist for one tool and its hyphens may be en dashes); `Hours Spent` is the field name found, not a field named "approved hours"; Hack Club's scare writes fields by ID, so names may differ in the live base; no program-specific table for Traction exists. **Not verified against the live base or Airtable's metadata API** (no access). The field names are therefore config-mapped (a `[export.unified_projects_db]` table of logical name to Airtable field name or ID), defaulting to the above, so the first real run can correct them without a code change. The exporter never ticks `Automation - Submit to Unified YSWS` (a human does).
- Exports are idempotent per submission (a repeated export of the same latest Verdict does not duplicate), and run only for the latest `approve` or `deflate` Verdict (a `flag` exports to the JSON audit report only). A later `flag` leaves an already-exported Airtable record untouched; a human must review it (the server logs it). The exporter also refuses to start if any mapped field name is `Automation - Submit to Unified YSWS` (spelling variants included; field IDs cannot be checked).

### 5b-5 Fixtures, automated proxy test and the timed walkthrough

- The agent builds **seeded multi-hour fixtures** through the real daemon pipeline and real server (real signing, real Anchors; no hand-written rows that skip verification): Project A, "real struggle" (several hours: mixed steering prompts, failing then passing test loops, Manual Work edits, commits, varied cadence); Project B, "scripted loop" (several hours: machine-regular prompt cadence, Agent Compute with little human input, long Zero-Change Stretches, no human commits, a Cloud-Harness offline segment). The loop *shape* is built from the same event fixtures the daemon already ingests; the live OpenCode loop is attack 1 **[needs 1d]**.
- **Walkthrough script** (`docs/`): the reviewer-facing steps, the stopwatch protocol (start when the review URL opens, stop when the reviewer states which Project was the scripted loop and why), the unfamiliar-reviewer criteria (has not seen the product or this spec), and the result table to fill in. **The human runs it, timed, and the result is recorded in `docs/`** (notes 9); this is a human sign-off item, not automated.
- **Automated proxy test:** loading the review page data for Project B shows its top-ranked Anomaly Pin on first load with no interaction (assert on the first-paint payload and on the rendered DOM in a headless check that does not require an npm toolchain, such as asserting the server-rendered markup), and Project A's page shows no red pin. This does not replace the human timing.

### 5b testing seams

- All 3 OSes: pure functions (pin ranking, track series building from signed buckets, Verdict state machine incl. `approved_sec < submitted_sec`, self-review rule, export record construction and its canary), the exporter's request building and mapping against a local test HTTP server, the static assets (served, no external URL in any asset, no `eval`-style loads).
- Linux only (ADR 0006): reviewer role gating (a non-reviewer and an anonymous caller get `403`/`401`; a bearer device token cannot use the UI), CSRF and `Origin` rejection on Verdict writes, append-only log (no update or delete route exists; latest wins), verdicts leave `work_buckets` untouched, Frame serving with a tampered blob returns `frame_unverified`, the proxy test above, and an end-to-end run from a real daemon bundle to an exported record.

## Slice 5c: Red-team suite (tracer: attack 4 runs against the live stack and its tamper is the top Red pin in the reviewer view; then 2, 3, 1)

Depends on 5a and 5b. Attack 1 and the walkthrough result's live variant **[need 1d]**.

Each attack is an automated test (no human in the loop) that drives real components, runs the real submission path, then asserts that (a) the server flags it and (b) the reviewer view's first-load pin list names it. **A passing attack that is only caught by an engine colour with no pin is a failure.** Gaps found are fixed test-first (the red test comes first, the fix second) in this slice, so the slice's output is the suite plus whatever fixes it demands.

| # | Attack | How it runs | Expected detection (hypothesis; the test, not this table, is the truth) |
|---|---|---|---|
| 1 | **Scripted LLM-to-OpenCode prompt loop** **[needs 1d]** | A real OpenCode instance driven by a script that feeds prompts in a loop for hours-equivalent compressed through the daemon's injectable clock; no human input | Unverified Autonomous Time (no human presence), Human Active Time ~0 or no Credited Time, long Zero-Change Stretches, Zero-Change Stretch Yellow, pins |
| 2 | **Synthetic HID jiggler** (`xdotool`; AutoHotkey on Windows) | The real Presence Sensor on each OS under a jiggler | Linux X11: `injected_hid_detected` (Red/Yellow share rule). macOS and Windows have no prompt-free injection signal (`docs/protocol.md` 2b: macOS `reduced`, the injection rule can only trigger on Linux X11), so there the test asserts the other signals instead: no Outcome Anchor so no Credited Time, Zero-Change Stretch, cadence/switch-rate rollup, pins. See Open question 2 |
| 3 | **Forked daemon spoofing `"hid_valid": true`** with static or blank screenshots | A modified daemon build (self-compiled, no CI statement) writes forged but self-consistently signed buckets (the chain verifies under its own key) and submits static/blank WebP Frames | `self_built` Yellow (soft provenance); Capture Nonce schedule mismatch (`frame_timing_mismatch`) if it cannot reproduce the server-seeded schedule; bucket/Anchor and live-row checks; **probable gap:** no deterministic check for static/blank or duplicate Frames exists yet (only Jev's per-frame hints), so 5c adds one (a pure check over verified Frame pixels at `complete`: duplicate `frame_hash` runs and near-uniform images, as an Anomaly Pin), written red-first |
| 4 | **Local SQLite backdating / frame swapping** | Editing buckets and Frame Records in the daemon's SQLite, swapping Vault files, and deleting/rewriting chain tails, then exporting and submitting | Existing `tamper_red_team.rs` proves local chain failure; against the live stack the server's Anchor comparison (`anchor_missing`, `anchor_mismatch`, `rows_mismatch`, `payload_hash_mismatch part=frames`, the frame hash checks) is Red and the Red pin leads the reviewer view |

- The suite runs in CI (Linux for the full live stack; each OS for the parts that only need its Presence Sensor and daemon, as Step 2's tests do). A "detected" assertion names a stable reason code or pin kind, so a regression is a red test, not a silent drift.
- A summary table of attack, signal, pin kind and test name is recorded in `docs/` for sign-off, with every gap found and its fix.
- Records the walkthrough result (from 5b-5) and, once 1d lands, repeats the walkthrough fixture with the live OpenCode loop as Project B' (optional human confirmation).

### 5c testing seams

Real daemon, real server, real Postgres 17 (Linux), real Ed25519 and SHA-256, real Presence Sensor where the OS allows (CI runners without a display skip the X11 jiggler via an explicit, reported, reason-coded skip, never a silent pass); only external services (GitHub, Jev, Airtable) are local test servers.

## Testing decisions (all slices)

- A good test drives an external behaviour: an HTTP call, a bundle through `complete`, a CLI command, the reviewer first-load payload. It asserts reason codes, pin kinds, statuses and persisted rows, never private helper state.
- Prior art to copy: `crates/traction-server/tests/postgres_submission.rs` (bundle through the real path, one test per reason code), `tests/jev.rs` (a local test HTTP server for a third-party API), `crates/traction-daemon/tests/tamper_red_team.rs` (real tampering), `tests/review_ui.rs` and `capture_policy.rs` in the daemon (UI served and gated), `derived_tables_no_raw_text.rs` and the `TriageInput` canary (nothing raw reaches storage), `crates/traction-core/tests/personas.rs` and `chain_fixture` (rule changes with old fixtures still verifying).
- Anti-mocking: no check is stubbed with `todo!()` or a constant `true`; the red-team attacks use real mechanics and fail if a check is removed.
- Verification commands, as in AGENTS.md: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` on all 3 OSes (Postgres/MinIO tests on Linux), and `pnpm test && pnpm typecheck` in `packages/opencode-plugin` once 1d exists (5c attack 1).

## Policy constants (server config `[heuristic]` / `[review]`, not the core Ruleset)

| Constant | Section | Default (proposed; see Open question 1) |
|---|---|---|
| `zero_change_stretch_minutes` | `[heuristic]` | 30 |
| `redacted_yellow_pct` | `[heuristic]` | 25 |
| `impossible_offline_share` | `[heuristic]` | 0.10 of the Project's `agent_cloud_sec` |
| repo-check staleness bound at `start` | `[github]` | 15 minutes |
| review session lifetime | `[review]` | 8 hours |
| Verdict note length cap | `[review]` | 2000 characters |
| exporter field mapping | `[export.unified_projects_db]` | the Airtable names in 5b-4 |

## Documentation changes

| Doc | Change | Slice |
|---|---|---|
| `docs/steps.md` | Record the Step 5 scope deviations above at the top of Step 5 | 5a |
| `GLOSSARY.md` | Anomaly Pin, Zero-Change Stretch, Impossible Offline Cloud Session (5a); Verdict, sharpened Triage (5b) | 5a, 5b |
| `docs/protocol.md` | New `WorkBucket` fields and `traction-rules/2`; the audit report and pin shapes; the eligibility error codes | 5a |
| `docs/adr/0008-...` | Zero-Change Stretch from signed fields only, and retiring `long_run_without_marks` (may extend ADR 0005 instead of a new one) | 5a |
| `docs/roadmap.md` | 5a-5c rows updated to this spec; the order `5a -> 1d -> 5b -> 5c` | 5a |
| `docs/` walkthrough + red-team result | The timed walkthrough script and result; the attack summary table | 5b, 5c |

## Out of Scope

- `apps/web/` and `packages/ui/` and any Hack Club design-seam work (Step 6). The reviewer UI is plain static assets.
- Auto-ban, auto-approve or any Verdict created by an engine. Auto-revoking a submission on `repo_visibility_changed`.
- Verifying chains on every heartbeat (ADR 0004).
- An AST, diff-size or content-bearing signal (Zero Raw Content).
- WakaTime compatibility, extra Harnesses and the Open Ingestion Spec (Step 6).
- `traction doctor` and `traction uninstall` (`5d`, optional after 5c sign-off).
- Step 1d and 1e themselves (1d lands between 5a and 5b; 1e before Step 6).
- Exercising the Airtable exporter against Hack Club's live base (no credentials; stub only).

## Open questions

1. **Default thresholds** (`zero_change_stretch_minutes` 30, `redacted_yellow_pct` 25, `impossible_offline_share` 10%) are proposals, not grilled. They are server config, so Fraud Squad can tune them without code; the first 5a ticket should confirm with the human or set them from the seeded fixtures.
2. **Attack 2 on macOS and Windows.** Only Linux X11 has an injection signal (`docs/protocol.md` 2b). The spec asserts "detected" on those OSes via Credited-Time collapse, Zero-Change Stretch and rollup signals, not via `injected_hid_detected`. If the human wants every OS to flag it as synthetic HID specifically, that is a new product requirement, not currently achievable without prompts (macOS Accessibility is forbidden).
3. **How `traction-rules/2` coexists with sealed `traction-rules/1` rows** (RESOLVED, conservative default). Every sealed row keeps verifying under the Ruleset ID it was sealed with: the verifier picks the digest form from the row's own `ruleset_id`. The new fields exist only on `traction-rules/2` rows (and in their digests); on `traction-rules/1` rows they are skipped on serialization and read as absent, which means "no evidence" (never a verification failure, never a source of a Zero-Change Stretch or other pin). Mixed chains verify. Implemented in ticket 03.
4. **Airtable field names are not verified against the live base** (see 5b-4); the program-specific submission table for Traction does not exist yet. Confirm with Hack Club (or the Airtable metadata API) before turning the exporter on.
5. **Reviewer sign-in.** The spec uses the existing `AuthProvider` for a browser session scoped to `/review`; if Hack Club's reviewers will arrive through a different SSO path, that is an `AuthProvider` configuration matter, not a Step 5 design change.

## Sources (Airtable schema research, retrieved 2026-12-02)

- hackclub/airbridge, `src/v0.1/airtable-info.yml`: https://github.com/hackclub/airbridge/blob/master/src/v0.1/airtable-info.yml (base `Unified YSWS Projects DB`, tables `YSWS Programs` and `Approved Projects` and their listed fields).
- hackclub/scare README: https://github.com/hackclub/scare (program-base `YSWS Project Submission` table, justification and override fields, the human-ticked `Automation - Submit to Unified YSWS`, fields written by ID).
- hackclub/viral-project-explorer (mirrors the Unified DB into SQLite with an `hours_spent` column): https://github.com/hackclub/viral-project-explorer (third-party mirror, not the schema itself).
- No official, complete Airtable schema was found. Everything above is a lead to verify, not a contract.
