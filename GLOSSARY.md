# Traction

Traction measures the hours of productive struggle a person spends building projects with AI coding tools, passively and verifiably.

## Activity & Time

**Productive Struggle**:
Time in which the human is actively steering through uncertainty, testing hypotheses against reality, and adapting to feedback.
_Avoid_: Coding time, active time, effort

**Human Active Time**:
Time in which real human hardware input is directed at project work (editing, reviewing diffs, testing, reading docs, composing or approving prompts).
_Avoid_: Active time, coding time

**Agent Compute Time**:
Time in which a Harness is working on a turn (inference or tool execution) between a prompt being submitted and the turn ending.
_Avoid_: AI time, agent time, AI Leverage (that is the profile label, not the concept)

**Unverified Autonomous Time**:
Agent Compute Time that ran for more than 90 seconds with no verified human presence; it counts as zero productive struggle and is kept only for audit.
_Avoid_: Idle time, idle autonomous, AFK time

**Work Bucket**:
One 60-second slice of a Project's timeline holding the three times and the struggle signals for that minute.
_Avoid_: Heartbeat, interval, slot

**Presence Minute**:
One wall-clock minute of device-wide presence: counts, ratios and closed enums only (never a key, a pointer position, a window title or a URL), emitted by the Presence Sensor and later assigned to a Project.
_Avoid_: Heartbeat, input sample, activity log

**Activity Rollup**:
A 120-second, device-wide audit summary of Presence Minutes (category shares, switch rate, cadence entropy, injected ratio, tier), aligned to the 2-minute Anchor cadence and kept beside the 60-second Work Bucket.
_Avoid_: Audit bucket, 2-minute bucket

**Telemetry Tier**:
How much a platform backend could observe in a Presence Minute: `full`, `reduced` (idle + category), `idle_only` or `none`. A weaker tier weighs less as evidence for the user and never counts as evidence against them.
_Avoid_: Permission level, quality

**Ruleset**:
One versioned set of every scoring constant (`traction-rules/1`), recorded on each Work Bucket and Activity Rollup; changing any number means a new ID once buckets leave the device.
_Avoid_: Config, thresholds, settings

**Outcome Anchor**:
A moment that proves a real outcome nearby (Manual Work, a Harness edit the human's specific prompt asked for, a human commit, a closed fail-to-pass loop, an approved permission with real input); Human Active Time with no anchor in range earns no Credited Time.
_Avoid_: Checkpoint, proof point

**Credited Time**:
The part of Human Active Time that counts toward Productive Struggle (`struggle_credit_sec`): Human Active Time scaled by anchor, comfort and tier weights, never above Human Active Time itself.
_Avoid_: Approved time, paid time, score

## Tracking Sources

**Harness**:
An AI coding tool that runs a human-prompted agent loop (e.g. Claude Code, OpenCode, Codex CLI, Codex Desktop).
_Avoid_: Client, agent, IDE, editor

**Adapter**:
The Traction component that turns one Harness's hooks, plugin calls, or logs into Traction Events.
_Avoid_: Integration, plugin (unless it is literally a Harness plugin)

**Traction Event**:
A normalized, content-free record of one Harness lifecycle moment.
_Avoid_: Heartbeat, log line

**Project**:
The root folder of a piece of work the user builds, with an AI Harness or by hand, whether or not it is a Git repository.
_Avoid_: Repo, workspace, directory

**Project Root**:
The folder that identifies a Project: its Git repo root if it has one, otherwise the folder the work was created in.
_Avoid_: cwd, working directory

**Attribution Window**:
A span of event timestamps in which one Harness session claims the `FILE_MUTATION`s in its current Project: a hook window (tool call inside an open turn), a log-tailed turn window, or the trailing fallback window after a log-tailed session's events. A closed hook or turn window reaches `WINDOW_CLOSE_GRACE` past its closing event (notification latency). An open hook or turn window goes stale once its session has produced no event for `STALE_TURN_TIMEOUT` (10 min) before the mutation, so a crashed Harness stops claiming edits. The watcher's `LOG_TAIL_HOLD` is not an Attribution Window: it is a delivery-lag buffer that only delays the decision so late events can still be counted.
_Avoid_: Fallback window (that is only one kind), grace period, hold (the hold is `LOG_TAIL_HOLD`, a delay, not a window)

**Manual Work**:
A `FILE_MUTATION` in a Project that falls outside every Attribution Window, so it carries no Harness, no session and `network_class: manual`.
_Avoid_: Unattributed edit, human edit, hand-written code

**Session Pause**:
A span during which one Harness session is not tracked, opened by the user typing exactly `/stop-track` in that session and closed by `/resume-track`. Its events are not stored but still feed the Attribution Windows, so a `FILE_MUTATION` it claims is dropped instead of counted as Manual Work. Per session, kept across daemon restarts.
_Avoid_: Stop tracking (ambiguous with stopping the daemon), mute, tray Pause, global pause (use **Device Pause**)

**Device Pause**:
A device-wide span during which nothing is recorded: no Harness event, no `FILE_MUTATION`, no Presence Minute, no Frame. Set from the tray, the hotkey or the command line, for 30 minutes, 2 hours or until Resume, and kept across daemon restarts. Paused minutes hold no time: neither Credited Time nor Unverified Autonomous Time. Local only: the server never learns of it. Distinct from **Session Pause**, which covers one Harness session.
_Avoid_: Tray pause, global pause, pause everything

**Tray Helper**:
The separate `traction-tray` process that shows the menu, the icon and the hotkey. It is only a client of the Local Ingestion Bus: it records nothing and never starts or stops the daemon.
_Avoid_: Tray app, menu bar app, GUI

**Idle Budget**:
The ceiling the headless daemon must stay under while idle (a watched Project, presence on, visual proof off, no Harness traffic): under 15 MiB of its gated memory figure and under 1% CPU time over a 60 second window, after a 30 second warm-up. Measured on every OS in CI; the Tray Helper's own figures are reported beside it, not gated.
_Avoid_: Performance budget, RAM limit

**Live coverage**:
The rule that gives a session exactly one set of events when a live source (Claude Code hooks, the OpenCode plugin) and a tailed source (the Claude transcript, the OpenCode DB poller) both report it: a tailed record inside a span the live source delivered is dropped, and one outside it (a daemon-down gap, a session whose live source never authenticated) fills the gap. Replaces "Hook coverage".
_Avoid_: Hook coverage, dedupe window

**DB poller**:
The daemon's read-only reader of OpenCode's own SQLite database (`mode=ro`, one cursor per table set), awake only while an `opencode` process runs. It is OpenCode's tailed source, the counterpart of the plugin.
_Avoid_: Fallback poller, DB sync, scraper

**Linked Repo**:
The hosted GitHub repository a user has attached to a Project from the website.
_Avoid_: Remote, origin, connected repo

## Proof & Review

**Logged Hours**:
All time recorded on the user's device, and the live totals the server builds from the Work Buckets the device has synced. Logged Hours are never proof: they are synced but not verified, so a live total can be wrong or forged. Only a verified Audit Bundle (checked against the Anchors the server timestamped) is a verified stat. Live pages say "Logged"; they never say "verified".
_Avoid_: Tracked hours, total hours, verified hours (for a live total)

**Submitted Hours**:
Logged Hours the user has chosen to put forward for review inside an Audit Bundle.
_Avoid_: Claimed hours, approved hours

**Submission Eligibility**:
Whether a Project's hours may be submitted to a program; true only when it has a public Linked Repo.
_Avoid_: Qualification, approval

**Anchor**:
A chain tip sent to the server every two minutes, timestamped by the server on receipt. It carries a Chain Link's `entry_hash`.
_Avoid_: Heartbeat, checkpoint, sync

**Pairing**:
Enrolling a device with the server (`traction login`): the user approves it in a browser on an explicit, CSRF-protected page, the server issues the device token and pins the device's Device Signing Key. Re-pairing a Successor Chain adds the new key and keeps every earlier key trusted.
_Avoid_: Login (that is only the command), registration, linking (linking attaches a Linked Repo)

**Timeline Mark**:
An unsigned, content-free per-Project, per-minute count record (file mutations by origin, turns started, tool failures, the Harness IDs seen) synced beside the Work Buckets but outside the Chain Link. Always labelled `unsigned`: it helps a reviewer line up activity and is never proof.
_Avoid_: Event, heartbeat, activity log

**Anomaly Pin**:
A ranked, time-bounded finding on a submission, computed by the audit pipeline at `complete`: a closed `kind`, a time range, a severity (`info`, `yellow`, `red`), a stable reason code, a minute count and an optional integer magnitude. Value-free (no free text). Shown to reviewers, never to the owner. Not a ban and not a Triage colour.
_Avoid_: Fraud flag, red flag, suspicious stretch

**Zero-Change Stretch**:
A run of at least `[heuristic] zero_change_stretch_minutes` consecutive Project minutes, each with Human Active Time or Agent Compute Time and no signed change evidence (`file_mutations`, `commits_human` and `commits_agent` all zero). A minute with no time breaks the run, and so does a `traction-rules/1` minute (its change evidence is absent, not zero). Computed from signed Work Bucket fields only, never Timeline Marks. Yellow and a pin, never Red.
_Avoid_: AST-delta-zero, idle stretch, dead time

**Impossible Offline Cloud Session**:
An `offline_buffered` minute (server timing flag) that holds signed `agent_cloud_sec`: Agent Compute Time from a Harness whose network class is `cloud_api`. A cloud model cannot run with no network, so a share of the Project's cloud seconds at or above `[heuristic] impossible_offline_share` is Yellow plus a pin, never Red alone. Local-model and manual offline time are never in `agent_cloud_sec` and stay clean.
_Avoid_: Fake offline AI, offline anomaly

**Triage**:
A `DecisionEngine`'s routing of a submitted Audit Bundle: Green (fast-track human confirmation), Yellow (fail-closed human review) or Red (anomaly pin). Never a ban and never an automatic approval.
_Avoid_: Verdict (that is the human reviewer's), score, ban. In code the enum is `TriageColour`.

**Verdict**:
The human reviewer's decision on a submission: approve, deflate (with the hours approved) or flag, with a closed-enum reason code and an optional note. Appended to a log, latest wins, and never changes a Work Bucket, a Triage colour or Logged Hours. Not an engine output.
_Avoid_: Triage colour, decision (when the engine is meant), ruling

**Chain Link**:
The local, signed, hash-chained record of one sealed 120-second window: a header (sequence number, previous link's hash, key and window) and a payload of per-Project row digests, signed with the Device Signing Key. Not an Anchor (that is the tip sent to the server).
_Avoid_: Block, ledger entry, checkpoint

**Seal**:
To compute a finalized window's payload, link it to the previous Chain Link, sign it and commit it in the same transaction as the window's rows.
_Avoid_: Sign, anchor, commit (a commit is a Git commit)

**Sealed Window**:
A 120-second window that holds a Chain Link; its Work Buckets, Commit Observations and Activity Rollup can no longer change without verification failing.
_Avoid_: Closed window, finalized window (finalized only means computed, not yet sealed)

**Chain Tip**:
The highest Chain Link of a Device Signing Key's chain; its `entry_hash` is what an Anchor carries.
_Avoid_: Head, latest hash

**Device Signing Key**:
The per-device Ed25519 key in `signing.key` that signs every Chain Link and Audit Bundle manifest. Different from the device secret (`device.secret`, which keys `dir:` Project IDs).
_Avoid_: Device key, secret key, private key

**Successor Chain**:
A new chain, under a new Device Signing Key, started after `signing.key` was lost; its genesis link names the previous chain's tip. Verification always reports it as a key discontinuity (two chains), never as one unbroken chain.
_Avoid_: Fork, rotated chain, reset

**Audit Bundle**:
The export of one Project's buckets (and, from Step 3c S3, its Frame Records with the pixels and salts of every Frame that is neither redacted nor expired) together with every Chain Link the device holds and a signed manifest, which reviewers verify offline and against Anchors. Frame-less until S3; user Redactions and Expired Frames are counted separately.
_Avoid_: Export, archive, proof pack

**Frame**:
One 720p lossy WebP of the focused display, taken by the short-lived `capture-frame` child while Visual Proof Mode is on and stored encrypted in the Vault. The daemon process never holds its pixels.
_Avoid_: Screenshot, snapshot, image

**Frame Record**:
The signed, text-free part of a Frame (`frame_id`, `frame_hash`, `captured_at_ms`, `trigger`, `scheduled_at_ms`, `nonce_id`), kept in the `frame` table forever and sealed into its window's `frame_digest`. Redacting or expiring the pixels never changes it.
_Avoid_: Frame metadata, frame row

**Visual Proof Mode**:
Opt-in capture of Frames, off by default (`traction-daemon visual-proof enable`). The only path that ever prompts for macOS Screen Recording. `visual-proof status` is `on`, `off`, `permission_missing` or `unsupported(wayland | macos_version)`.
_Avoid_: Screenshot mode, screen recording

**Vault**:
`<data-dir>/vault/`: one XChaCha20-Poly1305 file per Frame plus `vault.key`. It guards copied folders and backups, not same-user malware.
_Avoid_: Frame store, cache

**Capture Nonce**:
A per-device server secret (32 bytes, rotated daily) delivered in the heartbeat reply, from which the daemon derives its scheduled capture times with `traction-core`'s schedule function; the server rechecks those times at submission (Step 3b/3c S2/S3). Until a device has one, and once its last one is older than 7 days, it schedules by local jitter (`nonce_id: null`). Never in a bundle or a log. See `docs/adr/0007`.
_Avoid_: Seed, jitter key

**Active Project**:
A Project with a `FILE_MUTATION` or Harness event in the last 5 minutes (`CAPTURE_ACTIVE_WINDOW`). Visual Proof Mode takes no Frame unless one is active.
_Avoid_: Open project, current project

**Denylist**:
The fail-closed rule that no Frame is taken while a password manager (matched by app identity), a private/incognito browser or editor window or a focused `.env` file (matched by window title, in memory only) has focus, or while the title of a browser, IDE or terminal window cannot be read. On macOS every browser window is refused, since its title does not show private mode. Nothing it matched is stored.
_Avoid_: Blocklist, privacy filter

**Pin**:
`traction-daemon vault pin <project_id>`: the Project's Frames never expire, by age or by the Vault size cap, until unpinned.
_Avoid_: Keep, protect

**Expired Frame**:
A Frame whose pixels retention deleted after 45 days. Exported like a Redaction but counted apart from user Redactions.
_Avoid_: Old frame, deleted frame

**Redaction**:
The user permanently deleting a Frame's pixels and salt (its Vault file) while its Frame Record stays, so `frame_digest` still verifies; the exported Audit Bundle marks it `redacted` and counts it in `% redacted`.
_Avoid_: Deletion, blur
