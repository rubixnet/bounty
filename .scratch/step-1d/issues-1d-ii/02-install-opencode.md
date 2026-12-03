# 02: `traction-daemon install opencode`

**What to build:** A user can run `traction-daemon install opencode` and get the Traction plugin (and the V1 pause
command files) installed into their OpenCode config, with the bus token available to OpenCode, without any of their
own OpenCode config being edited. See spec "Installer" and Testing "Seam C"; notes D21, D25.

**Blocked by:** 01

**Status:** ready-for-agent

- [ ] New subcommand `install opencode [--config-dir <dir>] [--opencode-program <path>] [--port <n>]` beside
  `install claude-code`, with usage text and the main-binary docs updated.
- [ ] Config dir default `<$XDG_CONFIG_HOME or ~/.config>/opencode` on all three OSes.
- [ ] Writes `plugins/traction.ts` from the package source embedded at build time (`include_str!` of the single
  plugin file; a test asserts the written bytes equal the package source) and `command/stop-track.md` /
  `command/resume-track.md` (description front matter + the harmless body from the spec), each carrying the Traction
  marker. Re-running is idempotent; a same-named file without the marker is not overwritten (error with a clear
  message).
- [ ] Never reads-for-write or modifies `opencode.json` / `opencode.jsonc` (test: bytes and mtime unchanged).
- [ ] Sets `TRACTION_TOKEN` in the user environment by reusing the Claude installer's profile / user-env code (no
  duplication of that logic).
- [ ] Warns but still installs when `opencode --version` fails/is missing, when its major is not 1 or 2, or when
  another Traction registration exists (a `plugin`/`plugins` entry mentioning traction in `opencode.json(c)`, or
  another file in `plugin/` / `plugins/` containing the Traction marker). Version check reuses the existing version
  helper and its timeout.
- [ ] Integration tests in the style of the Claude installer tests, on all three OSes. fmt/clippy/test green.
