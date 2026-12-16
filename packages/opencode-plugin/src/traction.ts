// traction-opencode-plugin: managed by traction-daemon install opencode
//
// One file, erasable TypeScript only, zero dependencies. The default export carries both entry points:
// OpenCode 1.x loads `server(input)`, OpenCode 2.x loads `setup(ctx)`. Both feed one forwarder that posts a small
// allowlisted payload to the local Traction daemon. Tool input/output/error text is never read into a payload.

// ---- Minimal ambient types for the OpenCode surfaces used (no OpenCode packages are installed) ----

type Obj = Record<string, unknown>;
type Kind =
  | "session_start"
  | "prompt"
  | "tool_pre"
  | "tool_post"
  | "tool_fail"
  | "permission"
  | "turn_end"
  | "turn_abort"
  | "stop_failure"
  | "session_end"
  | "pause"
  | "resume";

export interface Payload {
  major: 1 | 2;
  kind: Kind;
  session_id?: string;
  parent_session_id?: string;
  message_id?: string;
  call_id?: string;
  tool?: string;
  exit_code?: number;
  cwd?: string;
  model_id?: string;
  provider_id?: string;
  prompt?: string;
  ts: number;
  pid?: number;
}

type Fields = Omit<Payload, "major" | "ts" | "pid">;

export interface V1Input {
  directory?: string;
  worktree?: string;
  client?: { tui?: { showToast?: (arg: { body: { message: string; variant: string } }) => unknown } };
}
export interface V1Hooks {
  event: (arg: { event: { type?: string; properties?: Obj } }) => Promise<void>;
  "chat.message": (input: Obj, output: Obj) => Promise<void>;
  "tool.execute.before": (input: Obj, output: Obj) => Promise<void>;
  "tool.execute.after": (input: Obj, output: Obj) => Promise<void>;
  "command.execute.before": (input: Obj, output: Obj) => Promise<void>;
}

interface Disposable {
  dispose(): Promise<void>;
}
type HookFn = (name: string, cb: (arg: Obj) => unknown) => Promise<Disposable> | Disposable | void;
export interface V2Ctx {
  location?: { directory?: string };
  session: { hook: HookFn; prompt?: (...args: unknown[]) => unknown };
  tool: { hook: HookFn };
  permission: { hook: HookFn };
  event: { subscribe: () => AsyncIterable<Obj> };
  command: {
    transform: (
      fn: (editor: {
        add: (cmd: { name: string; description: string; execute: (inv: Obj) => Promise<void> }) => unknown;
      }) => unknown,
    ) => unknown;
  };
}
type Cleanup = () => Promise<void>;

// ---- Core forwarder (shared by both entry points) ----

const HTTP_TIMEOUT_MS = 15;
const PAUSE_UNCONFIRMED = "Traction could not confirm the tracking change. Try again.";

function portOf(): string {
  const raw = process.env.TRACTION_PORT;
  return raw && /^\d{1,5}$/.test(raw) && Number(raw) >= 1 && Number(raw) <= 65535 ? String(Number(raw)) : "41937";
}

const MAX_TRACKED = 1000;
function remember<T>(set: Set<T>, v: T): void {
  if (set.size >= MAX_TRACKED) set.clear();
  set.add(v);
}
function rememberDir(map: Map<string, string>, k: string, v: string): void {
  if (map.size >= MAX_TRACKED) map.clear();
  map.set(k, v);
}

function str(v: unknown): string | undefined {
  return typeof v === "string" && v.length > 0 ? v : undefined;
}
function obj(v: unknown): Obj {
  return typeof v === "object" && v !== null ? (v as Obj) : {};
}

function exitCodeOf(metadata: unknown): number | undefined {
  const m = obj(metadata);
  for (const k of ["exit_code", "exitCode", "exit"]) {
    const v = m[k];
    if (typeof v === "number" && Number.isInteger(v)) return v;
  }
  return undefined;
}

/** Posts one allowlisted payload. Control requests require an explicit confirmation. Never rejects. */
async function forward(major: 1 | 2, fields: Fields): Promise<boolean> {
  try {
    const token = process.env.TRACTION_TOKEN;
    if (!token) return false;
    const port = portOf();
    const body: Payload = { major, ts: Date.now(), pid: process.pid, ...fields };
    // Drop undefined keys so the body only carries fields that are present.
    for (const k of Object.keys(body) as (keyof Payload)[]) if (body[k] === undefined) delete body[k];
    const res = await fetch(`http://127.0.0.1:${port}/v1/hooks/opencode`, {
      method: "POST",
      redirect: "error",
      headers: { "content-type": "application/json", authorization: `Bearer ${token}` },
      body: JSON.stringify(body),
      signal: AbortSignal.timeout(HTTP_TIMEOUT_MS),
    });
    if (res.ok && (fields.kind === "pause" || fields.kind === "resume")) {
      const answer = obj(await res.json());
      return answer[fields.kind === "pause" ? "paused" : "resumed"] === true;
    }
    await res.body?.cancel().catch(() => {});
    return res.ok;
  } catch {
    return false;
  }
}

function fire(major: 1 | 2, fields: Fields): void {
  void forward(major, fields);
}

// ---- V1 (OpenCode 1.x): server(input) -> hooks ----

async function server(input?: V1Input): Promise<V1Hooks> {
  const baseDir = str(input?.directory) ?? str(input?.worktree);
  const dirs = new Map<string, string>();
  const failedCalls = new Map<string, Set<string>>();
  const failedTotal = () => failedCalls.size;
  const cwdOf = (sid?: string) => (sid && dirs.get(sid)) || baseDir;

  const safe =
    <A extends unknown[]>(fn: (...a: A) => unknown) =>
    async (...a: A): Promise<void> => {
      try {
        await fn(...a);
      } catch {
        /* never break the host */
      }
    };

  const pause = async (kind: "pause" | "resume", sid: string | undefined) => {
    const ok = sid !== undefined && await forward(1, { kind, session_id: sid, cwd: cwdOf(sid) });
    try {
      const message = ok
        ? kind === "pause"
          ? "Traction tracking paused for this session."
          : "Traction tracking resumed for this session."
        : PAUSE_UNCONFIRMED;
      await input?.client?.tui?.showToast?.({ body: { message, variant: ok ? "success" : "warning" } });
    } catch {
      /* headless run: no TUI */
    }
    throw new Error(ok ? (kind === "pause" ? "Traction: tracking paused" : "Traction: tracking resumed") : PAUSE_UNCONFIRMED);
  };

  return {
    event: safe(({ event }: { event: { type?: string; properties?: Obj } }) => {
      const p = obj(event?.properties);
      switch (event?.type) {
        case "session.created": {
          const info = obj(p.info);
          const id = str(info.id);
          const dir = str(info.directory);
          if (id && dir) rememberDir(dirs, id, dir);
          fire(1, {
            kind: "session_start",
            session_id: id,
            parent_session_id: str(info.parentID),
            cwd: dir ?? baseDir,
          });
          break;
        }
        case "session.idle": {
          const sid = str(p.sessionID);
          fire(1, { kind: "turn_end", session_id: sid, cwd: cwdOf(sid) });
          if (sid) failedCalls.delete(sid);
          break;
        }
        case "session.error": {
          const sid = str(p.sessionID);
          const aborted = str(obj(p.error).name) === "MessageAbortedError";
          fire(1, { kind: aborted ? "turn_abort" : "stop_failure", session_id: sid, cwd: cwdOf(sid) });
          break;
        }
        case "session.deleted": {
          const id = str(obj(p.info).id);
          fire(1, { kind: "session_end", session_id: id, cwd: cwdOf(id) });
          if (id) {
            dirs.delete(id);
            failedCalls.delete(id);
          }
          break;
        }
        case "message.part.updated": {
          const part = obj(p.part);
          if (part.type !== "tool" || obj(part.state).status !== "error") break;
          const callId = str(part.callID);
          const sid = str(part.sessionID);
          if (callId) {
            if (failedTotal() >= MAX_TRACKED) failedCalls.clear();
            let set = failedCalls.get(sid ?? "");
            if (!set) failedCalls.set(sid ?? "", (set = new Set()));
            if (set.has(callId)) break;
            remember(set, callId);
          }
          fire(1, {
            kind: "tool_fail",
            session_id: sid,
            message_id: str(part.messageID),
            call_id: callId,
            tool: str(part.tool),
            cwd: cwdOf(sid),
          });
          break;
        }
      }
    }),
    "chat.message": safe((i: Obj, o: Obj) => {
      const sid = str(i.sessionID);
      const parts = Array.isArray(o.parts) ? o.parts : [];
      const text = parts
        .map(obj)
        .filter((x) => x.type === "text" && typeof x.text === "string" && x.synthetic !== true)
        .map((x) => x.text as string)
        .join("\n");
      const model = obj(i.model);
      fire(1, {
        kind: "prompt",
        session_id: sid,
        message_id: str(i.messageID) ?? str(obj(o.message).id),
        cwd: cwdOf(sid),
        model_id: str(model.modelID),
        provider_id: str(model.providerID),
        prompt: text,
      });
    }),
    "tool.execute.before": safe((i: Obj) => {
      const sid = str(i.sessionID);
      fire(1, { kind: "tool_pre", session_id: sid, call_id: str(i.callID), tool: str(i.tool), cwd: cwdOf(sid) });
    }),
    "tool.execute.after": safe((i: Obj, o: Obj) => {
      const sid = str(i.sessionID);
      fire(1, {
        kind: "tool_post",
        session_id: sid,
        call_id: str(i.callID),
        tool: str(i.tool),
        exit_code: exitCodeOf(obj(o).metadata),
        cwd: cwdOf(sid),
      });
    }),
    // Not wrapped in `safe`: for the two Traction commands this always throws, aborting the command before the model.
    "command.execute.before": async (i: Obj) => {
      const cmd = str(i?.command);
      if (cmd === "stop-track") await pause("pause", str(i.sessionID));
      else if (cmd === "resume-track") await pause("resume", str(i.sessionID));
    },
  };
}

// ---- V2 (OpenCode 2.x): setup(ctx) -> cleanup ----

async function setup(ctx: V2Ctx): Promise<Cleanup> {
  const baseDir = str(ctx?.location?.directory);
  const dirs = new Map<string, string>();
  const started = new Set<string>();
  const cwdOf = (sid?: string) => (sid && dirs.get(sid)) || baseDir;
  const disposables: Disposable[] = [];
  let stopped = false;
  let iterator: AsyncIterator<Obj> | undefined;

  const hook = async (target: { hook: HookFn }, name: string, cb: (arg: Obj) => void) => {
    try {
      const d = await target.hook(name, (arg: Obj) => {
        try {
          cb(obj(arg));
        } catch {
          /* never break the host */
        }
      });
      if (d && typeof d === "object") disposables.push(d);
    } catch {
      /* hook unavailable on this build */
    }
  };

  const handleEvent = (ev: Obj) => {
    const p = obj(ev.properties ?? ev.data);
    switch (ev.type) {
      case "session.created": {
        const info = obj(p.info);
        const id = str(info.id) ?? str(p.sessionID);
        const dir = str(info.directory);
        if (id && dir) rememberDir(dirs, id, dir);
        if (id) remember(started, id);
        fire(2, { kind: "session_start", session_id: id, parent_session_id: str(info.parentID), cwd: dir ?? baseDir });
        break;
      }
      case "session.execution.succeeded":
      case "session.execution.interrupted":
      case "session.execution.failed": {
        const sid = str(p.sessionID);
        const kind =
          ev.type === "session.execution.succeeded" ? "turn_end" : ev.type === "session.execution.interrupted" ? "turn_abort" : "stop_failure";
        fire(2, { kind, session_id: sid, cwd: cwdOf(sid) });
        break;
      }
      case "session.deleted": {
        const id = str(obj(p.info).id) ?? str(p.sessionID);
        fire(2, { kind: "session_end", session_id: id, cwd: cwdOf(id) });
        if (id) dirs.delete(id);
        break;
      }
    }
  };

  void (async () => {
    try {
      iterator = ctx.event.subscribe()[Symbol.asyncIterator]();
      while (!stopped) {
        const r = await iterator.next();
        if (r.done || stopped) break;
        try {
          handleEvent(obj(r.value));
        } catch {
          /* keep consuming */
        }
      }
    } catch {
      /* stream ended */
    }
  })();

  await hook(ctx.session, "prompt", (a) => {
    const sid = str(a.sessionID);
    const text = str(obj(a.prompt).text);
    const model = obj(obj(a.metadata).model);
    // OpenCode 2.4.3 emits no `session.created` event to plugins (captured fixtures), so the first prompt of a
    // session this process has not seen announces it. The daemon keys SESSION_START by session id, so a repeat
    // after a restart is harmless.
    if (sid && !started.has(sid)) {
      remember(started, sid);
      fire(2, { kind: "session_start", session_id: sid, cwd: cwdOf(sid) });
    }
    fire(2, {
      kind: "prompt",
      session_id: sid,
      message_id: str(a.messageID),
      cwd: cwdOf(sid),
      model_id: str(model.modelID ?? model.id),
      provider_id: str(model.providerID),
      prompt: text ?? "",
    });
  });
  await hook(ctx.tool, "execute.before", (a) => {
    const sid = str(a.sessionID);
    fire(2, { kind: "tool_pre", session_id: sid, message_id: str(a.messageID), call_id: str(a.id), tool: str(a.tool), cwd: cwdOf(sid) });
  });
  await hook(ctx.tool, "execute.after", (a) => {
    const sid = str(a.sessionID);
    const failed = a.status === "error";
    fire(2, {
      kind: failed ? "tool_fail" : "tool_post",
      session_id: sid,
      message_id: str(a.messageID),
      call_id: str(a.id),
      tool: str(a.tool),
      exit_code: failed ? undefined : exitCodeOf(obj(a.result).metadata),
      cwd: cwdOf(sid),
    });
  });
  await hook(ctx.permission, "evaluate", (a) => {
    if (a.effect !== "ask") return;
    const sid = str(a.sessionID);
    fire(2, { kind: "permission", session_id: sid, cwd: cwdOf(sid) });
  });

  try {
    await ctx.command.transform((editor) => {
      for (const [name, kind] of [["stop-track", "pause"], ["resume-track", "resume"]] as const) {
        editor.add({
          name,
          description: kind === "pause" ? "Pause Traction tracking for this session" : "Resume Traction tracking for this session",
          // Only forwards; never calls ctx.session.prompt, so no model call happens. Async: OpenCode 2.4.3 chains
          // `.then` on the returned value and answers HTTP 500 for a command that returns undefined.
          execute: async (inv: Obj) => {
            const sid = str(obj(inv).sessionID);
            if (!sid || !await forward(2, { kind, session_id: sid, cwd: cwdOf(sid) })) {
              throw new Error(PAUSE_UNCONFIRMED);
            }
          },
        });
      }
    });
  } catch {
    /* commands unavailable */
  }

  return async () => {
    stopped = true;
    // Not awaited: a pending next() on a quiet stream would make return() wait for the next event.
    try {
      void Promise.resolve(iterator?.return?.()).catch(() => {});
    } catch {
      /* ignore */
    }
    for (const d of disposables.splice(0)) {
      try {
        await d.dispose();
      } catch {
        /* ignore */
      }
    }
  };
}

export default { id: "traction", server, setup };
