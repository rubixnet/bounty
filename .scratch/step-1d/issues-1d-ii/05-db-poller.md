# 05: Read-only OpenCode DB poller (V1 + V2 table sets)

**What to build:** When the plugin is absent (not installed, failed to load, OpenCode started before the daemon,
daemon restarted), OpenCode turns are still recorded from `opencode.db`, read-only and only while OpenCode runs,
with no history backfill, no duplicates against plugin-reported spans, and lossless restart. See spec "DB poller"
and Testing "Seam A" (Poller, Live coverage); notes D9, D10, D26, D27, D28.

**Blocked by:** 04

**Status:** ready-for-agent

- [ ] Daemon config option for the OpenCode DB path (default per D27: `$OPENCODE_DB` resolved against the data dir,
  `:memory:` → off, else `<$XDG_DATA_HOME or ~/.local/share>/opencode/opencode.db`), `None` disables; wired into
  daemon start/stop beside the Codex tailer, a poller failure never stops the daemon or other sources.
- [ ] Wake on watcher notifications for `opencode.db` / `-wal` (nearest existing ancestor until the folder exists);
  per wake one liveness check for a process named `opencode` / `opencode.exe` (plus any V2 name recorded by
  ticket 03); queries ≥ 2 s apart; no notifications → no checks, no queries.
- [ ] Each query opens `mode=ro` + `PRAGMA query_only = ON`, reads, closes; never writes, migrates or checkpoints.
- [ ] `sqlite_master` decides which table sets exist; each set has its own persisted cursor (new migration, written
  only through the single writer, per batch with its events); a set's cursor is initialised to that set's own
  `max(time_updated)` the first time it is seen, reading nothing from it then; `time_updated >= cursor` plus
  deterministic ids.
- [ ] Mapping per the spec table using the JSON paths pinned by ticket 03's fixtures; `attribution_source:
  harness_db_poll`; record-derived ids matching the plugin route's where the call id exists; prompt metrics computed
  in memory and text dropped; malformed rows skipped and logged by reason code only.
- [ ] Integration tests build real SQLite DBs from the captured DDL + rows and drive a real in-process daemon:
  exact sequences per scenario and major; first start skips history; V2 set appearing later is not backfilled while
  V1 keeps its cursor; restart resume (zero lost, zero duplicate); same-millisecond rows; `OPENCODE_DB` and
  `:memory:`; no query without a live `opencode`-named process (real child process); DB bytes/mtime unchanged and a
  concurrent writer never blocked; plugin + poller on the same session store each fact once; a plugin-absent span is
  filled from the DB. fmt/clippy/test green.
