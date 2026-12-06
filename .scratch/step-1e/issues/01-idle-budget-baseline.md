# 01: Idle Budget baseline and the `budget` CI job

**What to build:** `traction-budget`, a release-built sampler that measures the headless daemon's idle RSS and CPU per OS, and a new 3-OS `budget` CI job that runs it. This is the Step 1 Exit Gate 6 "spike first" measurement.

**Blocked by:** none

**Status:** resolved

**Spec:** `.scratch/step-1e/spec.md`, "Budget measurement"; notes decisions 7, 14, 16.

Acceptance criteria:
- [x] `crates/traction-daemon/src/bin/traction-budget.rs` spawns a real `traction-daemon` (temp data dir, temp socket, free port), registers one throwaway Project via `/v1/project`, presence on, visual proof off, waits 30 s, samples every 1 s for 60 s, prints one JSON report (OS, page size, metric names, every sample, peak, mean, CPU ratio) and exits non-zero on a breach. Flags allow shorter warm-up/window for tests, but defaults are 30 s / 60 s.
- [x] Per-OS readers of another process, no entitlements: Linux `VmRSS` (gated) + `RssAnon`, CPU via `/proc/<pid>/stat` and `_SC_CLK_TCK`; macOS `proc_pid_rusage(RUSAGE_INFO_V4)` `ri_phys_footprint` (gated, amended 2026-12-04) + `ri_resident_size` (recorded), CPU converted with `mach_timebase_info` (never `task_for_pid`); Windows `GetProcessMemoryInfo` `WorkingSetSize` (gated) + `PrivateUsage`, CPU via `GetProcessTimes`.
- [x] Gate as pure, unit-tested functions: any gated sample ≥ `15 * 1024 * 1024` bytes fails; CPU time / wall time ≥ 0.01 over the window fails. Peak reported, not gated.
- [x] Unit tests read the test process's own pid on the host OS (plausible values, CPU monotonic).
- [x] `--extra-pid <pid>` / `--tray <path>` hook for a second, reported-but-not-gated process (used by ticket 04); a stub flag is fine if documented, but the report shape must already carry an `extra` section.
- [x] New `budget` job in `.github/workflows/ci.yml`: matrix ubuntu/macos/windows, independent of `rust` (no shared cache), `cargo build --release -p traction-daemon --bins` with `CARGO_PROFILE_RELEASE_DEBUG=0` and `CARGO_INCREMENTAL=0`, Linux run under `xvfb-run -a`, JSON report uploaded as an artifact. The `rust` job is unchanged.
- [x] Run once locally on macOS in release; paste the JSON summary (resident_size and phys_footprint peak/mean, CPU ratio) into this ticket's Comments.
- [x] **STOP RULE:** if the local macOS `resident_size` peak is ≥ 15 MiB, do not trim or change the metric; record both `resident_size` and `phys_footprint` in Comments, set `Status: needs-info`, and stop the run for a human decision.

**Files likely touched:** `crates/traction-daemon/src/bin/traction-budget.rs` (+ a small `budget` module if cleaner), `crates/traction-daemon/Cargo.toml` (`libc` for Linux), root `Cargo.toml` workspace deps, `.github/workflows/ci.yml`.

**Verification:** every cargo call with `CARGO_TARGET_DIR=~/.cache/traction-cargo-target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. TDD, red first. No mocks of core mechanics. No raw content in any table or payload. Commit on `step-1e-controls`; never stage `.env`; never `git push`.

## Comments
- **STOP RULE TRIGGERED (macOS, release build, default 30 s warm-up / 60 s window, 61 samples, Apple Silicon aarch64, page size 16384).** No trimming, no metric change.
  - `resident_size` (gated): peak 17,907,712 B (17.08 MiB), mean 17,883,001 B (17.05 MiB); limit 15,728,640 B. Gate fails.
  - `phys_footprint` (recorded): peak 5,620,240 B (5.36 MiB), mean 5,600,095 B (5.34 MiB).
  - CPU: 46,586,667 ns over 60.005 s wall = ratio 0.000776 (limit 0.01). Passes.
  - Reading: `resident_size` includes shared system-library pages (dyld shared cache) mapped into the process; `phys_footprint` is the process's own dirty/compressed memory. Decision needed: keep gating `resident_size` (the daemon must then shrink ~2.4 MiB), or pick `phys_footprint` as the macOS gated figure (notes decision 16 forbids switching silently).
  - Harness detail: `traction-budget` runs the daemon with a scratch `$HOME` (the OS temp folder may never be a Project Root; a folder below `$HOME` may), so no real Harness data is read.
  - Linux and Windows figures wait for the human's push and the `budget` CI job.
- **Resolved by the human (Option 1), 2026-12-04:** macOS gates `phys_footprint`; `resident_size` is recorded. Linux `VmRSS` and Windows `WorkingSetSize` stay gated. Scratch HOME and `#[allow(deprecated)]` on `mach_timebase_info` approved.
- **Re-run, macOS release, defaults 30 s / 60 s, 61 samples, page size 16384: PASS (exit 0).**
  - `phys_footprint` (gated): peak 5,980,664 B (5.70 MiB), mean 5,958,908 B (5.68 MiB); limit 15,728,640 B.
  - `resident_size` (recorded): peak 18,382,848 B (17.53 MiB), mean 18,361,092 B (17.51 MiB).
  - CPU: 46,280,625 ns / 60.005 s = ratio 0.000771 (limit 0.01).

Resolved 2026-12-04: independent review PASS (nits: AC text now matches the amended macOS gate; `budget` job gained `timeout-minutes: 15`; daemon kill is Drop-only, so SIGINT on a local run can orphan it, accepted). Linux/Windows readers clippy-clean via a scratch cross-check, but first real run is the `budget` CI job after the human's push.
