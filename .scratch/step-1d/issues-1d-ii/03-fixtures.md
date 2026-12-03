# 03: OpenCode fixture capture (V1 1.19.6 + V2 2.4.3) and scrubber `--check`

**What to build:** Real, scrubbed OpenCode fixtures for both majors, captured by a script that runs the real
`opencode run` with synthetic prompts in throwaway homes and repos: the plugin's posts (as the daemon would receive
them) and the resulting `opencode.db` schema + rows (for the poller). This ticket also settles D20 (does one
dual-export file load on both majors?) and D28 (V2 process names). See spec "Further Notes" and Testing "Fixture
script"; notes D29.

**Blocked by:** 02

**Status:** ready-for-agent

- [ ] `scripts/opencode_fixtures.py` (stdlib only, Python 3.9+, mirroring `scripts/codex_fixtures.py`): installs
  `opencode-ai@1.19.6` and `@opencode/cli@2.4.3` into temp npm prefixes; per run a fresh temp HOME / XDG dirs, temp
  `OPENCODE_DB`, and a fresh temp Git repo; copies only the user's OpenCode `auth.json` into the temp data dir and
  deletes it afterwards; installs the plugin with `traction-daemon install opencode --config-dir`; points the plugin at
  a loopback capture server (`TRACTION_PORT`, a dummy `TRACTION_TOKEN`) that records every post body. Preflight
  writes nothing on failure. Never reads the developer's real OpenCode DB or sessions.
- [ ] Cheapest available model pinned in the script. Scenarios per major: normal multi-tool turn, tool failure,
  interrupted turn, API error turn, two turns in one session, `/stop-track` then `/resume-track`.
- [ ] Output per scenario: captured posts (JSONL), the DB's `sqlite_master` DDL plus the rows of the V1 and/or V2
  table sets (JSON, read `mode=ro`), and a manifest. Scrubbing replaces repo, home, user, host, account/session
  secrets and any token. `--check` re-applies the rules and fails on any leak; `--rescrub` exists like the Codex script.
- [ ] Python unittest for scrubber and `--check`; CI runs `--check` over committed fixtures.
- [ ] Fixtures captured and committed (the agent runs the script; the user approved billing to their login).
- [ ] Record in `notes.md` and the spec's Further Notes: whether the dual-export file loaded on 1.19.6 and 2.4.3
  (if not, implement the D18 fallback in the installer and plugin package and note it), the V2 server process name(s),
  and any captured JSON shape that differs from the spec's tables.
- [ ] Assert from the captures that `/stop-track` stored no user message and made no model call on either major.
- [ ] **V2 command collision (found after the grill).** V2 also loads markdown commands from `command/` into the same
  name-keyed command map as plugin commands (`core/src/config/plugin/command.ts` on `dev`), so the installer's
  `stop-track.md` / `resume-track.md` and the plugin's V2 `/stop-track` / `/resume-track` collide. On 2.4.3, prove from
  the capture that `/stop-track` runs the plugin's command (a `pause` post, no model call, no stored user message). If
  the markdown command wins instead, implement the fallback: the installer writes the command files only when
  `opencode --version` reports major 1 (and removes Traction-marked ones otherwise), and the V2 plugin's commands still
  register; record the outcome in `notes.md` and the spec's Further Notes.
