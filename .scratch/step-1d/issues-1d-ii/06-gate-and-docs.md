# 06: Cross-Harness gate test and 1d-ii docs

**What to build:** One integration test proving the Step 1 Exit Gate's "zero duplicates across all 3 fixture sets":
Claude Code, Codex and OpenCode fixtures replayed through one daemon with every source live; plus the protocol and
steps docs that define OpenCode's wire behaviour. See spec "Docs" and Testing "Gate test"; notes D23, D30.

**Blocked by:** 05

**Status:** resolved

- [x] A gate integration test runs Claude hook + transcript fixtures, Codex rollout fixtures, and OpenCode plugin
  posts + DB fixtures through one in-process daemon concurrently; asserts unique `event_id`s, expected per-Harness
  event counts, and zero raw prompt/tool text across every SQLite table and every file in the data dir (the daemon log takes only `&'static str` messages, so it cannot carry fixture text).
- [x] `docs/protocol.md`: "OpenCode mapping" subsection (payload allowlist, V1/V2 plugin and poller tables, versions
  checked: 1.19.6 = anomalyco/opencode `v1.19.6`, 2.4.3 = `dev` @a092283, pause behaviour and spike result, DB path
  and liveness rules, channel-DB and local-provider gaps).
- [x] `docs/steps.md` OpenCode bullet updated; the three skipped hooks (`permission.ask`,
  `experimental.chat.messages.transform`, `experimental.text.complete`) recorded as a deviation. Exit Gate boxes are
  NOT ticked (they await the 3-OS CI run and human sign-off).
- [x] Spec status set to `ready-for-human`. fmt/clippy/test and pnpm test/typecheck green.
