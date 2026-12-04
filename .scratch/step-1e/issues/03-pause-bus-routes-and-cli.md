# 03: Pause bus routes and CLI

**What to build:** `POST /v1/pause`, `POST /v1/resume`, `GET /v1/pause` on both bus transports, and `traction-daemon pause [30m|2h]`, `resume`, `pause-status`.

**Blocked by:** 02

**Status:** ready-for-agent

**Spec:** `.scratch/step-1e/spec.md`, "Bus routes and CLI"; notes decisions 9, 10.

Acceptance criteria:
- [ ] Routes with the exact bodies/replies in the spec; `for` is the closed set `"30m" | "2h" | null`, anything else `400`. Same bearer token, Origin, Host (HTTP only) and body-size checks as every bus route; served on the Unix socket and loopback HTTP.
- [ ] Tests on both transports for every refusal and for the happy path, including the reply carrying `until_ms` so a client can update without a second request.
- [ ] CLI subcommands in `main.rs` with `--data-dir`, `--port`, `--socket-path`; read `daemon.token`; prefer the Unix socket on Unix; one human line of output; exit 0 on success; a distinct non-zero exit with a clear message when the daemon is unreachable, within a bounded timeout (never a hang).
- [ ] CLI integration tests against a real daemon: pause 30m → status shows paused with an end → resume → status shows tracking; a pause via CLI makes a hand edit go unrecorded (end-to-end tray-Pause-equivalent proof for Step 1 Exit Gate 5); unreachable-daemon exit code.
- [ ] Usage text updated.

**Files likely touched:** `src/bus.rs`, `src/http.rs`, `src/socket.rs`, `src/main.rs`, new `src/pause_client.rs` (or similar), new `tests/pause_cli.rs`.

**Verification:** every cargo call with `CARGO_TARGET_DIR=~/.cache/traction-cargo-target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. TDD, red first. No mocks of core mechanics. No raw content in any table or payload. Commit on `step-1e-controls`; never stage `.env`; never `git push`.

## Comments
