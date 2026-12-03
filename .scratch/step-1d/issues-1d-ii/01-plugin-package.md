# 01: Zero-dependency `@traction/opencode-plugin` (V1 + V2 in one file)

**What to build:** The OpenCode plugin itself, as a tested and type-checked package: one zero-runtime-dependency
TypeScript file whose default export `{ id: "traction", server, setup }` forwards allowlisted, fire-and-forget posts
to `/v1/hooks/opencode` from both OpenCode 1.19.x (`server` hooks) and 2.x (`setup(ctx)`), including the
`/stop-track` / `/resume-track` behaviour on both majors. See spec "Plugin package", "Session Pause" and Testing
"Seam B"; notes D20, D22–D25.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

- [ ] New package `packages/opencode-plugin` (`@traction/opencode-plugin`, AGPL-3.0-only, `private: true`), no
  runtime dependencies; dev dependencies only `typescript` and `@types/node`. Scripts: `test` (Node built-in test
  runner with type stripping) and `typecheck` (`tsc --noEmit`). No `apps/web` or `packages/ui` touched.
- [ ] One source file, erasable TypeScript only (no enums, namespaces, parameter properties), loadable as `.ts` by Bun
  and by Node type stripping. A first-line marker comment identifies it as the Traction plugin (the installer uses it).
- [ ] Minimal hand-written ambient types for the V1 and V2 surfaces actually used (no OpenCode packages installed).
- [ ] Transport: `http://127.0.0.1:${TRACTION_PORT ?? 41937}/v1/hooks/opencode`, `Authorization: Bearer
  $TRACTION_TOKEN`, `AbortSignal.timeout(15)`, every error swallowed, never awaited by a hook except the V1 pause.
  No token → no request.
- [ ] Payloads carry only the spec's allowlisted fields (`major`, `kind`, ids, `tool`, numeric `exit_code`, `cwd`,
  `model_id`, `provider_id`, `prompt` on `prompt` kind only, `ts`). Tests feed hook inputs that contain tool
  input/output/error text and assert none of it appears in any request body.
- [ ] V2 `setup(ctx)` registers the D22 hooks, consumes `ctx.event.subscribe()` in a background loop stopped by the
  returned cleanup, and registers `stop-track` / `resume-track` via `ctx.command.transform` whose `execute` only posts
  `pause` / `resume` (test asserts `session.prompt` is never called).
- [ ] V1 `server(input)` returns hooks for the D23 map. `command.execute.before` for `stop-track` / `resume-track`
  awaits the post (15 ms), calls `input.client.tui.showToast` inside `try/catch` with the paused/resumed or
  busy/not-running text, then always throws; tests cover toast present, absent and throwing, and server up/down.
- [ ] With the server stopped and with a server that never answers, every non-pause hook returns promptly (within the
  15 ms budget plus slack) and never throws.
- [ ] CI: a job on `ubuntu-latest`, `macos-latest`, `windows-latest` runs `pnpm install --frozen-lockfile && pnpm test
  && pnpm typecheck` in the package (lockfile committed).
- [ ] `cargo fmt/clippy/test` still green (no Rust change expected).
