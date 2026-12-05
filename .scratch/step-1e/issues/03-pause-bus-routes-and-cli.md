# 03: Pause bus routes and CLI

**What to build:** `POST /v1/pause`, `POST /v1/resume`, `GET /v1/pause` on both bus transports, and `traction-daemon pause [30m|2h]`, `resume`, `pause-status`.

**Blocked by:** 02

**Status:** resolved

**Spec:** `.scratch/step-1e/spec.md`, "Bus routes and CLI"; notes decisions 9, 10.

Acceptance criteria:
- [x] Routes with the exact bodies/replies in the spec; `for` is the closed set `"30m" | "2h" | null`, anything else `400`. Same bearer token, Origin, Host (HTTP only) and body-size checks as every bus route; served on the Unix socket and loopback HTTP.
- [x] Tests on both transports for every refusal and for the happy path, including the reply carrying `until_ms` so a client can update without a second request.
- [x] CLI subcommands in `main.rs` with `--data-dir`, `--port`, `--socket-path`; read `daemon.token`; prefer the Unix socket on Unix; one human line of output; exit 0 on success; a distinct non-zero exit with a clear message when the daemon is unreachable, within a bounded timeout (never a hang).
- [x] CLI integration tests against a real daemon: pause 30m → status shows paused with an end → resume → status shows tracking; a pause via CLI makes a hand edit go unrecorded (end-to-end tray-Pause-equivalent proof for Step 1 Exit Gate 5); unreachable-daemon exit code.
- [x] Usage text updated.

**Files likely touched:** `src/bus.rs`, `src/http.rs`, `src/socket.rs`, `src/main.rs`, new `src/pause_client.rs` (or similar), new `tests/pause_cli.rs`.

**Verification:** every cargo call with `CARGO_TARGET_DIR=~/.cache/traction-cargo-target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. TDD, red first. No mocks of core mechanics. No raw content in any table or payload. Commit on `step-1e-controls`; never stage `.env`; never `git push`.

## Comments

### Implementation summary (ticket 03)

- Bus: `PAUSE_PATH`/`RESUME_PATH` in `bus.rs`; `POST /v1/pause` (`{"for":"30m"|"2h"|null}`), `POST /v1/resume`, `GET /v1/pause`. Same pipeline as every route (Host on HTTP only, Origin, token, body cap, method). Awaits `RouterSender::try_device_pause` asynchronously (30 s bound); Router full/gone/slow is `503 busy`. Timestamps are the daemon's wall clock. Replies: `{"paused":true,"from_ms":..,"until_ms":..|null}` or `{"paused":false}` (same shape for POST pause and GET).
- CLI: new `src/pause_client.rs`; `pause [30m|2h]`, `resume`, `pause-status` with `--data-dir/--port/--socket-path`. Unix socket first, loopback HTTP fallback, minimal HTTP/1.1 with 5 s connect/read/write bounds and a 64 KiB response cap (no ureq: avoids proxy env on loopback). One stdout line (`Tracking`, `Paused until YYYY-MM-DD HH:MM UTC`, `Paused until Resume`). Exit 0 ok, 1 refusal/bad usage/token problem, 3 daemon unreachable.
- Choices (fail-closed): a missing `for` is `400 malformed_pause` (reversed at review to follow the spec's closed set; only an explicit `null` means until Resume); unknown body fields are `400 malformed_pause`, any other duration `400 invalid_duration`; a `405` on `/v1/pause` advertises `Allow: GET, POST`. Times in the CLI line are UTC (no time-zone data source in the daemon).
- Tests: `tests/pause_routes.rs` (8, both transports), `tests/pause_cli.rs` (5, real binary vs real daemon incl. hand edit unrecorded while paused, unreachable exit 3), 2 unit tests in `pause_client.rs`.

Resolved 2026-12-05: review CHANGES_REQUIRED (1 ms `until_ms` flake; `{}` accepted against the spec) fixed in 3e6ab4f/c9c4408/fa6d155 (pause length carried to the Router, end computed from the committed start; missing `for` is 400); re-review PASS, `pause_routes` 15/15 + 5/5 loops. Left: a read timeout after a partial reply reports 'not running' (rare, nit). Seen during re-review, unrelated and pre-existing: `codex_rollouts::partial_lines_wait_and_malformed_or_oversized_lines_are_skipped` flaked once, then 18/18.
