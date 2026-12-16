import { afterEach, before, beforeEach, describe, it } from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import type { AddressInfo } from "node:net";
import plugin from "../src/traction.ts";

interface Seen {
  method?: string;
  url?: string;
  auth?: string;
  raw: string;
  body: Record<string, unknown>;
}

let srv: http.Server;
let seen: Seen[];
let status = 200;
let hang = false;
let confirmControl = true;
let port = 0;

async function start(listenPort = 0) {
  srv = http.createServer((req, res) => {
    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", () => {
      seen.push({ method: req.method, url: req.url, auth: req.headers.authorization, raw, body: JSON.parse(raw || "{}") });
      if (hang) return;
      res.statusCode = status;
      const kind = seen.at(-1)?.body.kind;
      res.end(JSON.stringify(confirmControl && kind === "pause" ? { paused: true }
        : confirmControl && kind === "resume" ? { resumed: true } : {}));
    });
  });
  await new Promise<void>((r) => srv.listen(listenPort, "127.0.0.1", r));
  port = (srv.address() as AddressInfo).port;
  process.env.TRACTION_PORT = String(port);
}
async function stop() {
  srv.closeAllConnections();
  await new Promise<void>((r) => srv.close(() => r()));
}
async function waitFor(n: number) {
  for (let i = 0; i < 200 && seen.length < n; i++) await new Promise((r) => setTimeout(r, 10));
}
const settle = () => new Promise((r) => setTimeout(r, 150));

const SECRET = "SECRET-TOOL-TEXT";

const withTimeout = AbortSignal.timeout;

before(async () => {
  // Untimed warm-up so the first real request does not pay connection/DNS/JIT setup.
  seen = [];
  await start();
  await fetch(`http://127.0.0.1:${port}/warmup`, { method: "POST", body: "{}" });
  await stop();
});

beforeEach(async (t) => {
  assert.ok("mock" in t);
  t.mock.method(AbortSignal, "timeout", (ms: number) => {
    assert.equal(ms, 15);
    return withTimeout(2000);
  });
  seen = [];
  status = 200;
  hang = false;
  confirmControl = true;
  process.env.TRACTION_TOKEN = "tok";
  await start();
});
afterEach(async () => {
  await stop();
});

describe("shape", () => {
  it("default export has id, server and setup", () => {
    assert.equal(plugin.id, "traction");
    assert.equal(typeof plugin.server, "function");
    assert.equal(typeof plugin.setup, "function");
  });
});

describe("V1 hooks", () => {
  it("each hook posts exactly the allowlisted fields", async () => {
    const h = await plugin.server({ directory: "/proj" });
    await h.event({ event: { type: "session.created", properties: { info: { id: "s1", parentID: "p0", directory: "/proj/sub" } } } });
    await h["chat.message"](
      { sessionID: "s1", messageID: "m1", model: { providerID: "anthropic", modelID: "opus" } },
      { message: { id: "m1" }, parts: [{ type: "text", text: "hello" }, { type: "text", text: "world" }, { type: "file", text: SECRET }] },
    );
    await h["tool.execute.before"]({ tool: "bash", sessionID: "s1", callID: "c1" }, { args: { command: SECRET } });
    await h["tool.execute.after"](
      { tool: "bash", sessionID: "s1", callID: "c1", args: { command: SECRET } },
      { title: SECRET, output: SECRET, metadata: { exit: 3, output: SECRET } },
    );
    await h.event({
      event: {
        type: "message.part.updated",
        properties: { part: { type: "tool", callID: "c2", tool: "edit", sessionID: "s1", messageID: "m2", state: { status: "error", error: SECRET, input: SECRET } } },
      },
    });
    await h.event({ event: { type: "session.idle", properties: { sessionID: "s1" } } });
    await h.event({ event: { type: "session.error", properties: { sessionID: "s1", error: { name: "MessageAbortedError", message: SECRET } } } });
    await h.event({ event: { type: "session.error", properties: { sessionID: "s1", error: { name: "APIError", message: SECRET } } } });
    await h.event({ event: { type: "session.deleted", properties: { info: { id: "s1" } } } });
    await waitFor(9);
    const kinds = seen.map((s) => s.body.kind).sort();
    assert.deepEqual(kinds, ["prompt", "session_end", "session_start", "stop_failure", "tool_fail", "tool_post", "tool_pre", "turn_abort", "turn_end"]);
    const by = (k: string) => seen.find((s) => s.body.kind === k)!;
    assert.equal(by("session_start").body.parent_session_id, "p0");
    assert.equal(by("session_start").body.cwd, "/proj/sub");
    assert.deepEqual(
      { ...by("prompt").body, ts: 0 },
      { major: 1, kind: "prompt", session_id: "s1", message_id: "m1", cwd: "/proj/sub", model_id: "opus", provider_id: "anthropic", prompt: "hello\nworld", ts: 0, pid: process.pid },
    );
    assert.equal(by("tool_post").body.exit_code, 3);
    assert.equal(by("tool_pre").body.call_id, "c1");
    assert.equal(by("tool_fail").body.tool, "edit");
    for (const s of seen) {
      assert.equal(s.method, "POST");
      assert.equal(s.url, "/v1/hooks/opencode");
      assert.equal(s.auth, "Bearer tok");
      assert.ok(!s.raw.includes(SECRET), `leak in ${s.raw}`);
      assert.equal(typeof s.body.ts, "number");
      if (s.body.kind !== "prompt") assert.ok(!("prompt" in s.body));
    }
  });
});

describe("V2 setup", () => {
  function makeCtx() {
    const hooks = new Map<string, (a: Record<string, unknown>) => unknown>();
    const disposed: string[] = [];
    let promptCalls = 0;
    const commands: Record<string, { execute: (i: Record<string, unknown>) => Promise<void> }> = {};
    const queue: Record<string, unknown>[] = [];
    let wake: (() => void) | undefined;
    let closed = false;
    const mk = (ns: string) => ({
      hook: async (name: string, cb: (a: Record<string, unknown>) => unknown) => {
        hooks.set(`${ns}.${name}`, cb);
        return { dispose: async () => void disposed.push(`${ns}.${name}`) };
      },
    });
    const ctx = {
      location: { directory: "/v2dir" },
      session: { ...mk("session"), prompt: () => void promptCalls++ },
      tool: mk("tool"),
      permission: mk("permission"),
      event: {
        subscribe: () => ({
          [Symbol.asyncIterator]: () => ({
            next: async () => {
              while (!queue.length && !closed) await new Promise<void>((r) => (wake = r));
              if (closed) return { done: true as const, value: undefined };
              return { done: false as const, value: queue.shift()! };
            },
            return: async () => {
              closed = true;
              wake?.();
              return { done: true as const, value: undefined };
            },
          }),
        }),
      },
      command: { transform: (fn: (e: { add: (c: { name: string; description: string; execute: (i: Record<string, unknown>) => Promise<void> }) => void }) => void) => fn({ add: (c) => void (commands[c.name] = c) }) },
    };
    return {
      ctx,
      hooks,
      disposed,
      commands,
      promptCalls: () => promptCalls,
      push: (e: Record<string, unknown>) => {
        queue.push(e);
        wake?.();
      },
      isClosed: () => closed,
    };
  }

  it("maps hooks and events to allowlisted payloads and cleans up", async () => {
    const t = makeCtx();
    const cleanup = await plugin.setup(t.ctx);
    assert.equal(typeof cleanup, "function");
    t.push({ type: "session.created", properties: { info: { id: "s", parentID: "p", directory: "/d" } } });
    await waitFor(1);
    t.hooks.get("session.prompt")!({ sessionID: "s", messageID: "m", prompt: { text: "do it", attachments: [SECRET] }, delivery: "x" });
    t.hooks.get("tool.execute.before")!({ tool: "bash", sessionID: "s", id: "c1", input: { command: SECRET }, agent: "a" });
    t.hooks.get("tool.execute.after")!({ tool: "bash", sessionID: "s", id: "c1", status: "completed", result: { metadata: { exit_code: 0 }, output: SECRET } });
    t.hooks.get("tool.execute.after")!({ tool: "bash", sessionID: "s", id: "c2", status: "error", error: SECRET });
    t.hooks.get("permission.evaluate")!({ sessionID: "s", action: SECRET, resources: [SECRET], effect: "ask" });
    t.hooks.get("permission.evaluate")!({ sessionID: "s", action: SECRET, resources: [], effect: "allow" });
    t.push({ type: "session.execution.succeeded", data: { sessionID: "s" } });
    t.push({ type: "session.execution.interrupted", properties: { sessionID: "s" } });
    t.push({ type: "session.execution.failed", properties: { sessionID: "s", error: SECRET } });
    t.push({ type: "session.deleted", properties: { info: { id: "s" } } });
    await waitFor(10);
    await settle();
    const kinds = seen.map((s) => s.body.kind).sort();
    assert.deepEqual(kinds, ["permission", "prompt", "session_end", "session_start", "stop_failure", "tool_fail", "tool_post", "tool_pre", "turn_abort", "turn_end"]);
    assert.equal(seen.find((s) => s.body.kind === "prompt")!.body.prompt, "do it");
    assert.equal(seen.find((s) => s.body.kind === "tool_post")!.body.exit_code, 0);
    assert.equal(seen.find((s) => s.body.kind === "session_start")!.body.parent_session_id, "p");
    for (const s of seen) {
      assert.equal(s.body.major, 2);
      assert.ok(!s.raw.includes(SECRET), `leak in ${s.raw}`);
    }
    await cleanup();
    assert.ok(t.isClosed());
    assert.equal(t.disposed.length, 4);
  });

  it("a prompt for a session with no session.created event announces it once, before the prompt", async () => {
    const t = makeCtx();
    const cleanup = await plugin.setup(t.ctx);
    t.hooks.get("session.prompt")!({ sessionID: "s9", messageID: "m1", prompt: { text: "one" } });
    t.hooks.get("session.prompt")!({ sessionID: "s9", messageID: "m2", prompt: { text: "two" } });
    await waitFor(3);
    await settle();
    assert.deepEqual(seen.map((s) => s.body.kind), ["session_start", "prompt", "prompt"]);
    assert.equal(seen[0].body.session_id, "s9");
    assert.equal(seen[0].body.cwd, "/v2dir");
    await cleanup();
  });

  it("the command execute returns a promise (OpenCode 2.4.3 chains .then on it)", async () => {
    const t = makeCtx();
    const cleanup = await plugin.setup(t.ctx);
    const r = t.commands["stop-track"].execute({ sessionID: "s" });
    assert.equal(typeof (r as { then?: unknown })?.then, "function");
    await r;
    await cleanup();
  });

  it("registers stop-track/resume-track that post without calling session.prompt", async () => {
    const t = makeCtx();
    const cleanup = await plugin.setup(t.ctx);
    await t.commands["stop-track"].execute({ sessionID: "s", prompt: "", delivery: "x" });
    await t.commands["resume-track"].execute({ sessionID: "s", prompt: "", delivery: "x" });
    await waitFor(2);
    assert.deepEqual(seen.map((s) => s.body.kind).sort(), ["pause", "resume"]);
    assert.equal(t.promptCalls(), 0);
    await cleanup();
  });
  it("rejects the command when the daemon cannot confirm the change", async () => {
    const t = makeCtx();
    const cleanup = await plugin.setup(t.ctx);
    status = 503;
    await assert.rejects(t.commands["stop-track"].execute({ sessionID: "s" }), /could not confirm/);
    status = 200;
    confirmControl = false;
    await assert.rejects(t.commands["resume-track"].execute({ sessionID: "s" }), /could not confirm/);
    delete process.env.TRACTION_TOKEN;
    await assert.rejects(t.commands["stop-track"].execute({ sessionID: "s" }), /could not confirm/);
    assert.equal(seen.length, 2);
    assert.equal(t.promptCalls(), 0);
    await cleanup();
  });

});

describe("V1 pause", () => {
  const toastTexts: string[] = [];
  const withToast = (impl?: () => unknown) => ({
    directory: "/p",
    client: { tui: { showToast: async (a: { body: { message: string } }) => { toastTexts.push(a.body.message); return impl?.(); } } },
  });
  beforeEach(() => void (toastTexts.length = 0));

  it("posts, toasts paused, and always throws", async () => {
    const h = await plugin.server(withToast());
    await assert.rejects(h["command.execute.before"]({ command: "stop-track", sessionID: "s", arguments: "" }, { parts: [] }));
    assert.equal(seen[0].body.kind, "pause");
    assert.deepEqual(toastTexts, ["Traction tracking paused for this session."]);
    await assert.rejects(h["command.execute.before"]({ command: "resume-track", sessionID: "s", arguments: "" }, { parts: [] }));
    assert.equal(seen[1].body.kind, "resume");
    assert.match(toastTexts[1], /resumed/);
  });

  it("503 (busy) toasts the busy text and still throws", async () => {
    status = 503;
    const h = await plugin.server(withToast());
    await assert.rejects(h["command.execute.before"]({ command: "stop-track", sessionID: "s" }, {}));
    assert.deepEqual(toastTexts, ["Traction could not confirm the tracking change. Try again."]);
  });

  it("server down still throws", async () => {
    // A port that was just released: nothing listens there.
    const tmp = http.createServer();
    await new Promise<void>((r) => tmp.listen(0, "127.0.0.1", r));
    process.env.TRACTION_PORT = String((tmp.address() as AddressInfo).port);
    await new Promise<void>((r) => tmp.close(() => r()));
    const h = await plugin.server(withToast());
    await assert.rejects(h["command.execute.before"]({ command: "stop-track", sessionID: "s" }, {}));
    assert.match(toastTexts[0], /could not confirm/);
  });

  it("throws when showToast is absent or throws", async () => {
    const none = await plugin.server({ directory: "/p" });
    await assert.rejects(none["command.execute.before"]({ command: "stop-track", sessionID: "s" }, {}));
    const noTui = await plugin.server({ directory: "/p", client: {} });
    await assert.rejects(noTui["command.execute.before"]({ command: "stop-track", sessionID: "s" }, {}));
    const bad = await plugin.server(withToast(() => { throw new Error("no tui"); }));
    await assert.rejects(bad["command.execute.before"]({ command: "resume-track", sessionID: "s" }, {}));
  });

  it("does not throw for other commands", async () => {
    const h = await plugin.server(withToast());
    await h["command.execute.before"]({ command: "other", sessionID: "s" }, {});
    await settle();
    assert.equal(seen.length, 0);
  });
});

describe("failure budget", () => {
  async function allNonPauseHooks() {
    const h = await plugin.server({ directory: "/p" });
    await h.event({ event: { type: "session.idle", properties: { sessionID: "s" } } });
    await h["chat.message"]({ sessionID: "s" }, { parts: [{ type: "text", text: "x" }] });
    await h["tool.execute.before"]({ tool: "t", sessionID: "s", callID: "c" }, {});
    await h["tool.execute.after"]({ tool: "t", sessionID: "s", callID: "c" }, {});
    await h["command.execute.before"]({ command: "other" }, {});
  }
  it("server stopped: hooks return promptly and never throw", async () => {
    const tmp = http.createServer();
    await new Promise<void>((r) => tmp.listen(0, "127.0.0.1", r));
    process.env.TRACTION_PORT = String((tmp.address() as AddressInfo).port);
    await new Promise<void>((r) => tmp.close(() => r()));
    await allNonPauseHooks();
  });
  it("server never answers: hooks return promptly and never throw", async () => {
    hang = true;
    await allNonPauseHooks();
    await waitFor(1);
  });
  it("hooks tolerate garbage input", async () => {
    const h = await plugin.server(undefined);
    await h.event(undefined as never);
    await h["chat.message"](null as never, null as never);
    await h["tool.execute.after"](undefined as never, undefined as never);
  });
});

describe("transport", () => {
  it("uses the fixed production timeout even with the old environment override", async (t) => {
    process.env.TRACTION_HOOK_TIMEOUT_MS = "9999999";
    try {
      hang = true;
      const timeouts: number[] = [];
      t.mock.method(AbortSignal, "timeout", (ms: number) => {
        timeouts.push(ms);
        return withTimeout(ms);
      });
      const hooks = await plugin.server();
      await assert.rejects(hooks["command.execute.before"]({ command: "stop-track", sessionID: "s" }, {}), /could not confirm/);
      assert.deepEqual(timeouts, [15]);
    } finally {
      delete process.env.TRACTION_HOOK_TIMEOUT_MS;
    }
  });

  it("a malformed TRACTION_PORT falls back to the default port, never another host", async () => {
    const h = await plugin.server({ directory: "/p" });
    for (const bad of ["1@evil.host", "0", "65536", "abc", "123456"]) {
      process.env.TRACTION_PORT = bad;
      await assert.rejects(h["command.execute.before"]({ command: "stop-track", sessionID: "s" }, {}));
    }
    assert.equal(seen.length, 0);
  });
});

describe("no token", () => {
  it("sends nothing", async () => {
    delete process.env.TRACTION_TOKEN;
    const h = await plugin.server({ directory: "/p" });
    await h.event({ event: { type: "session.idle", properties: { sessionID: "s" } } });
    await h["tool.execute.before"]({ tool: "t", sessionID: "s", callID: "c" }, {});
    await assert.rejects(h["command.execute.before"]({ command: "stop-track", sessionID: "s" }, {}));
    await settle();
    assert.equal(seen.length, 0);
  });
});
