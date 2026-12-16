# Open Traction Ingestion Spec v1

Community Adapters submit one content-free Traction Event at a time to the
running local daemon. Use the installed `traction ingest` command or
`POST http://127.0.0.1:41937/v1/event`. Both use the same schema-v1 validation,
Project Router and SQLite WAL writer. The wire format is [Traction Event
v1](protocol.md#2-normalized-tractionevent-payload).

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

Built-in Adapters keep their existing identities, sources and routes.
Community events require a daemon release that recognizes the two new enum
values.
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

[The example Adapter](../scripts/community_adapter_example.py) turns a local
Harness session-start observation into an event using the Harness's opaque
session key, observed timestamp and working folder. Its deterministic event ID
comes from the namespaced session and lifecycle moment. With the daemon running
and this checkout as the current folder, generate and submit one observation
over both transports. Choose a fresh session UUID for another observation.

```sh
python3 scripts/community_adapter_example.py 7c365fcc-6657-403d-92b9-10af26a257f2 "$PWD" > event.json
traction ingest < event.json
printf 'Authorization: Bearer %s\n' "$(cat "$HOME/.traction/daemon.token")" |
curl --noproxy '*' --max-time 1 --header @- \
  --header 'Content-Type: application/json' --data-binary @event.json \
  http://127.0.0.1:41937/v1/event
```

The same request can be sent to `/v1/event` through the Unix socket. Release
smoke tests run the example through the packaged command and HTTP and poll
SQLite for the daemon-resolved Project and single row per ID.

The daemon accepts events with the internet disconnected or before Pairing.
Normal sync handles stored Work Buckets when the device reconnects. If the
daemon is down, the CLI and endpoint provide no queue. Use a short, bounded
timeout off the Harness's critical path. An Adapter that retries can keep a
bounded queue of normalized events with their original timestamps. Device
Pause spans and sealed Work Buckets still apply, and the watcher's live file
observations are never backfilled.
