# 04: `/v1/hooks/opencode` route, OpenCode Session Pause, and live coverage

**What to build:** With the plugin installed and the daemon running, OpenCode sessions (V1 and V2) appear in the
daemon as content-free Traction Events with `attribution_source: harness_plugin`, opening exact Attribution Windows;
`/stop-track` / `/resume-track` pause and resume them; and the "hook coverage" rule becomes "live coverage" so that
plugin-reported spans are later deduplicated against tailed/polled records. See spec "Daemon route", "Session Pause",
"Live coverage" and Testing "Seam A"; notes D7, D8, D17, D24, D25.

**Blocked by:** 03

**Status:** ready-for-agent

- [ ] New bus route `/v1/hooks/opencode` through the same Host / Origin / token / body-cap pipeline; allowlisted
  deserialisation (unknown fields ignored); prompt reduced to `TextMetrics` inside the deserializer; at most one event
  per post; `200 {}` always except pause/resume (`200 {"paused":true}` / `{"resumed":true}`, `503` when busy).
- [ ] Mapping of every `kind` to its Traction Event per the spec; `harness_id: opencode`; `network_class` per D17;
  `parent_orchestrator_id` from `parent_session_id`; deterministic `event_id`s for tools and prompts as the spec
  defines (shared helper the poller will reuse).
- [ ] Session Pause for `(opencode, session_id)` reuses the existing pause machinery.
- [ ] Live coverage: the coverage mechanism treats `harness_hook` and `harness_plugin` as live and `harness_log` and
  `harness_db_poll` as tailed; existing Claude coverage, pause and transcript tests pass unchanged.
- [ ] Integration tests replay every captured V1 and V2 post stream from ticket 03 through a real in-process daemon
  and assert exact event sequences; bus-hardening refusals; pause/resume effect; zero raw prompt text in every table
  and the log; attribution of a `FILE_MUTATION` inside/after a tool window.
- [ ] `docs/protocol.md` section 1 lists the route; "Hook coverage" renamed "Live coverage" with the widened
  predicates. fmt/clippy/test green.
