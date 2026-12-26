# Open Traction Ingestion Spec v1

Community Adapters submit one content-free Traction Event at a time to the
running local daemon. Use the installed `traction ingest` command or
`POST http://127.0.0.1:41937/v1/event`. Both use the same schema-v1 validation,
Project Router and SQLite WAL writer. The wire format is [Traction Event
v1](protocol.md#2-normalized-tractionevent-payload).

## Try the examples

From the repository root, run either dependency-free preview with Python 3.9+
or Node.js 22.13+. On Windows replace `python3` with `py -3`. The commands work
in a Unix shell or PowerShell.

```sh
python3 -B scripts/community_adapter_example.py
node examples/community-adapter/adapter.mjs
```

Each prints one synthetic JSON object without a working folder. Neither reads
logs, starts the daemon or needs credentials. The [Python starter](../scripts/community_adapter_example.py)
maps a session start. The [JavaScript starter](../examples/community-adapter/adapter.mjs)
maps a completed tool call. Read the [contribution checklist](../CONTRIBUTING.md)
before proposing a new Adapter.

### Check compatibility and test delivery

Community ingestion landed in [8eb81ad](https://github.com/rubixnet/bounty/commit/8eb81adab216c71b49fdef9184b4d7110967a4a6)
after [v0.1.0](https://github.com/rubixnet/bounty/releases/tag/v0.1.0).
Schema version 1 alone does not establish support. Check both the CLI and
daemon revision. The simplest test uses the same executable for both.

**Run the following delivery checks only inside a disposable VM with no
personal desktop activity or profiles.** A real daemon starts its OS Presence
Sensor even with a temporary data directory. Leave Visual Proof Mode off
and the fixture unpaired.

From source, with the pinned Rust toolchain and default Cargo target directory,
build the `traction-daemon` binary. The example selects `.exe` on Windows.

```sh
cargo build --locked -p traction-daemon --bin traction-daemon
node examples/community-adapter/adapter.mjs --fixture source
```

For an installed build, check the trusted `traction` on PATH first.

```sh
traction ingest --help
```

Look for `usage: traction ingest` on stderr. This revision exits 1 for that
probe before reading stdin or opening the bus. An unknown argument means
the installed CLI lacks the command. Use the source build in that case.
With a compatible installation, run the same check against its binary.

```sh
node examples/community-adapter/adapter.mjs --fixture installed
```

The [fixture](../examples/community-adapter/fixture.mjs) creates a temporary
home, isolated Harness paths and a Project. It starts its own daemon with a fresh
`--data-dir`, `--port 0` and an explicit `--socket-path` on Unix. It passes
those paths and the actual port to `ingest`, sends the same bytes twice via
stdin without a shell, checks SQLite read-only, then stops the daemon and
removes the fixture. Expect `Two requests accepted. One event stored in the
disposable daemon.` Node may also print a warning about its built-in SQLite
module. A normal Adapter never needs to open the database.

## Which integrations work?

| Status | Scope |
|---|---|
| Built-in | Claude Code, OpenCode and Codex CLI/Desktop. T3 Code [ancestry attribution](t3-attribution.md) tags supported child Harnesses. The [OpenCode plugin](../packages/opencode-plugin/src/traction.ts), its identity and `/v1/hooks/opencode` belong to the built-in Adapter. |
| Community | External, opt-in helpers can submit the lifecycle signals below through `ingest` or `/v1/event` on compatible builds. The examples are synthetic. |
| Proposed | The [sample editor proposal](../CONTRIBUTING.md#unimplemented-example-proposal) is unimplemented. |
| Unsupported | Browser page scripts calling the daemon, reserved sources, uploading edits, presence claims and requests for Credited Time. |

## Map a Harness lifecycle

Subscribe to deterministic host callbacks after opt-in. A native editor helper
can receive a small, validated message over local IPC from the extension host,
construct a fresh allowlisted object and invoke a trusted CLI off the editor's
critical path. Do not let workspace settings or page content choose an executable,
arguments or bus address. Keep bearer tokens out of webviews and browser page
scripts. Never ask a model to report what the user did.

| Observed transition | Event |
|---|---|
| Session opens or changes working folder | `SESSION_START` or `CWD_CHANGE` with the absolute folder |
| Human submits a prompt | `PROMPT_SUBMIT` once, without prompt text |
| Harness asks permission | `PERMISSION_REQUEST` |
| Tool starts, returns a result or fails | `TOOL_PRE`, then one of `TOOL_POST` or `TOOL_FAIL` |
| Child agent starts or stops | `SUBAGENT_START` or `SUBAGENT_STOP` |
| Turn completes or is cancelled | `TURN_END` with `end_reason` set to `completed` or `aborted` |
| Turn stops on error or session closes | `STOP_FAILURE` or `SESSION_END` |

For example, match a tool's before and after callbacks by its host call ID in
memory. Map a known tool to a fixed identifier such as `check`, copy only its
integer exit code if available, and discard the call ID and result. Ignore
repeated notifications, unobserved transitions and editor focus changes.
Never send keystrokes, command lines or a periodic “still working” event.
A working folder can reveal a username or Project name. Explain [Project
metadata and sync](protocol.md#2a-project-identity) before collecting it.

## Community identity

Use `harness_id: "community"` together with
`attribution_source: "community_adapter"`. Both are additions to existing
closed vocabularies in schema v1. Use a namespace you control, such as the
reverse DNS name of your Adapter, followed by a colon and an opaque Harness
session key. For example, `org.example.local-assistant:7c365fcc-6657-403d-92b9-10af26a257f2`.
The namespace has at least two dot-separated labels of lowercase ASCII letters,
digits and hyphens. Each label starts and ends with a letter or digit. The key
has one or more ASCII letters, digits, dots, underscores or hyphens. The whole
`session_id` is at most 128 bytes. Keep it stable over the session, including
Project changes. The namespace prevents accidental collisions. The bearer
authenticates the local caller with the same device credential used by built-in
Adapters.

Generate a random UUID for the session key when the host opens a session
unless it already supplies an opaque key. Never include a username, account
ID, path or prompt. Use a separate, fresh event ID for each lifecycle moment.
`browser_extension`, `editor_extension` and `manual_pick` remain reserved.
Future native integrations can submit compatible lifecycle metadata using their
own namespace. A new browser or editor source requires its own daemon policy.

## Fields

Send a UTF-8 JSON object. Optional fields can be omitted or set to `null`.
Numbers are integers in the ranges below. Unknown fields at any level are
refused.

| Field | Rule |
|---|---|
| `schema_version` | Required. Exactly `1`. |
| `event_id` | Required. Hyphenated UUID, globally unique for each observed event. Generate it once and retry with identical bytes and the same ID. The SQLite primary key compares the ID as text, so use a consistent spelling. |
| `timestamp_ms` | Required. When the Harness observed the event, in Unix milliseconds, from 0 through 2⁶³−1. |
| `harness_id`, `attribution_source`, `session_id` | Required. Use the community identity above. |
| `event_type` | Required. `SESSION_START`, `PROMPT_SUBMIT`, `PERMISSION_REQUEST`, `TOOL_PRE`, `TOOL_POST`, `TOOL_FAIL`, `SUBAGENT_START`, `SUBAGENT_STOP`, `CWD_CHANGE`, `TURN_END`, `STOP_FAILURE` or `SESSION_END`. |
| `end_reason` | `completed` or `aborted` on `TURN_END`, omitted or null on all other events. |
| `cwd` | Optional. Absolute working folder, up to 4096 bytes and without control characters. Send the folder on session start and when it changes. |
| `project_id` | Optional. Omit it in new Adapters. The daemon resolves the Project from the working folder and replaces the supplied value. If supplied, it must be `git:` or `dir:` followed by 64 lowercase hex digits. |
| `parent_orchestrator_id` | Omitted or null for community events. |
| `model_id` | Optional model identifier. 1–64 ASCII letters, digits, or `._-:/`. |
| `network_class` | Required. `local_model` for local inference, `cloud_api` for a cloud service. |
| `metrics_only` | Required object, which can be empty. Optional `prompt_char_len` and `repo_symbol_hits` are integers from 0 through 2⁶³−1. `has_stacktrace` is boolean. `tool_name` follows the same identifier grammar as `model_id`. `exit_code` and `diff_lines_delta` are signed 64-bit integers. Omit `mutation_kind`. |

Use only generated IDs and actual model and tool identifiers in identifier
fields. Reduce raw material to metrics in memory and discard it. Prompts,
command arguments, file contents, secrets, and tool stdout or stderr belong
outside the event. The daemon's file watcher owns `FILE_MUTATION` and supplies
only metadata from its own live observations. Community turn boundaries feed
the normal Agent Compute pipeline. They create no file Attribution Windows.
Presence and credit are calculated by the daemon.

## HTTP and Unix socket

Send `Authorization: Bearer <token>` using the device's local
`daemon.token` file (normally under `~/.traction`). Keep the token out of
command-line arguments, URLs and logs. The body limit is **16 KiB** (16,384
bytes), including whitespace. Send `Content-Type: application/json`.
Use the loopback `Host` of `127.0.0.1:41937` or `localhost:41937` with the
default port. Omit `Origin` from a native Adapter. When present, it must
match one of the daemon's own HTTP origins. The Unix socket uses the same
request and checks apart from `Host`. It is owner-only (mode `0600`) at
`$XDG_RUNTIME_DIR/traction.sock` or `<data-dir>/daemon.sock` on macOS/Linux.

The daemon replies `202 {"status":"accepted"}` when it queues the event.
Project exclusions, Device Pause and later writer processing still apply.
The Router ignores a community event whose ID is already pending in the writer
batch or committed in SQLite, before updating the session or Project.
The same `202` queue acknowledgement applies to retries, including after
daemon restart.

Refusals return `{"error":"<code>"}` with a fixed code and no submitted value.

| HTTP status | Code |
|---|---|
| 400 | `malformed_event` for invalid JSON, wrong types, unknown fields or unknown enum variants. `unreadable_body` for a failed body read. |
| 400 | `unsupported_schema_version`, `invalid_event_id`, `missing_harness`, `missing_session`, `invalid_session_id`, `invalid_parent_orchestrator_id`, `missing_end_reason`, `unexpected_end_reason`, `invalid_cwd`, `invalid_project_id`, `invalid_model_id`, `invalid_tool_name`, `integer_out_of_range` for field validation. |
| 400 | `invalid_community_identity`, `invalid_community_session_id`, `unexpected_community_parent`, `invalid_community_network_class` for the community rules above. |
| 400 | `reserved_attribution_source` for reserved sources. `external_file_mutation` for an otherwise valid watcher event. `unexpected_file_watcher`, `invalid_attribution_source`, `missing_mutation_kind`, `unexpected_mutation_kind` and `manual_mutation_not_manual` can be returned first for malformed watcher claims. |
| 401 | `unauthorized` for a missing or incorrect bearer. |
| 403 | `forbidden_host` or `forbidden_origin`. |
| 404 | `not_found` for an unsupported route. |
| 405 | `method_not_allowed` for a method other than POST on this route. |
| 413 | `body_too_large`. |
| 503 | `busy` when the daemon or Router is unavailable to accept more work. |

## CLI and working example

For a complete isolated run, [try the JavaScript example](#check-compatibility-and-test-delivery).

`traction ingest [--data-dir <path>] [--port <n>] [--socket-path <path>]`
reads one event from stdin with the same size cap. The command uses the
daemon token in the selected data directory, tries the Unix socket where
supported, and falls back to loopback HTTP if it cannot connect to the socket.
The `--socket-path` option is available on Unix. Connect, read and write
operations have five-second timeouts.

- Exit 0 prints `accepted`.
- Exit 1 prints a fixed validation or refusal code or usage text to stderr.
  CLI-specific codes include `data_dir_unavailable`, `token_unavailable`,
  `forbidden` (HTTP 403), and `unexpected_daemon_response`.
- Exit 3 reports `daemon_unreachable`. A lost reply can follow a successful
  submission, so retry the same event ID and body.

## Delivery, Device Pause and retries

- **HTTP 202 and CLI exit 0 confirm queueing only.** They guarantee
  neither persistence nor Credited Time. The daemon alone measures human
  presence, observes file mutations and computes time.
- **Without internet**, the local daemon still accepts events before or
  after Pairing. Normal sync handles stored Work Buckets on reconnection.
  If the daemon itself is down, neither transport has a queue.
- **On timeout, exit 3 or `busy`**, drop the event or retry from memory
  with a short deadline, backoff and a fixed attempt limit. Never stall the
  host. Serialize once at observation time. Reuse the exact bytes, including
  the same ID and timestamp. Rerunning a preview creates a new observation.
  The Python example derives a stable ID for one session start, but running
  it again changes the timestamp.
- **During Device Pause** the daemon drops events even when it returns 202.
  If the helper observes Pause, stop forwarding and discard pending retries.
  Leave Resume to the user. Never replay paused work, shift timestamps or
  generate replacement events. Watcher observations are live-only and sealed
  Work Buckets never change.
- **On validation, size, authorization or policy failures**, stop retrying.
  Report a fixed reason code, never a payload, token or raw child output.
  Fix the field mapping or installation before sending new events.

## Verify a change

Run the offline tests with Python and Node. Run the daemon integration suite
in the disposable VM.

```sh
python3 -B examples/community-adapter/test_adapter.py
cargo test --locked -p traction-daemon --test community_ingest -- --nocapture
```

The [integration suite](../crates/traction-daemon/tests/community_ingest.rs)
covers real persistence across retries and restart, Device Pause, refusals,
transport checks and watcher ownership. The [release smoke test](../scripts/release.py)
also submits the Python example through the packaged CLI and loopback HTTP.
