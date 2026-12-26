// Disposable VM only. Never connect the example to an existing daemon.
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";

const windows = process.platform === "win32";
const exe = windows ? ".exe" : "";

// A 202 precedes the writer's commit. Poll the fixture's database read-only.
async function checkStored(data, id) {
  const db = new DatabaseSync(join(data, "traction.db"), { readOnly: true });
  try {
    const query = db.prepare(`SELECT event_id, project_id FROM traction_event
      WHERE harness_id = 'community' AND attribution_source = 'community_adapter'`);
    for (let attempt = 0; attempt < 80; attempt++) {
      const rows = query.all();
      if (rows.length === 1 && rows[0].event_id === id && rows[0].project_id) return;
      await sleep(100);
    }
    throw new Error("expected_one_routed_event");
  } finally {
    db.close();
  }
}

export async function withFixture(mode, run) {
  const cli = mode === "source"
    ? fileURLToPath(new URL(`../../target/debug/traction-daemon${exe}`, import.meta.url))
    : `traction${exe}`;
  const root = mkdtempSync(resolve(tmpdir(), "traction demo "));
  try {
    const home = join(root, "home");
    const project = join(home, "project");
    mkdirSync(project, { recursive: true });
    const data = join(root, "data");
    const paths = ["--data-dir", data];
    if (!windows) paths.push("--socket-path", join(root, "bus.sock"));
    const options = {
      cwd: root,
      windowsHide: true,
      env: {
        PATH: process.env.PATH, SystemRoot: process.env.SystemRoot,
        HOME: home, USERPROFILE: home, XDG_RUNTIME_DIR: root,
        XDG_CONFIG_HOME: join(home, "config"), XDG_DATA_HOME: join(home, "share"),
        CLAUDE_CONFIG_DIR: join(home, ".claude"), CODEX_HOME: join(home, ".codex"),
        TRACTION_CODEX_EXTRA_HOMES: "", OPENCODE_DB: ":memory:",
      },
    };
    const daemon = spawn(cli, [...paths, "--port", "0"], {
      ...options, stdio: ["ignore", "ignore", "pipe"],
    });
    const closed = new Promise((resolve) => daemon.once("close", resolve));
    // Failed launches emit error and close, but never exit or a listening line.
    const lines = createInterface({ input: daemon.stderr });
    daemon.on("error", () => lines.close());
    const deadline = setTimeout(() => daemon.kill("SIGKILL"), 15000);
    const stop = () => daemon.kill();
    process.once("SIGINT", stop);
    process.once("SIGTERM", stop);
    try {
      for await (const line of lines) {
        const match = /^traction-daemon: listening on 127\.0\.0\.1:(\d+)$/.exec(line);
        if (!match) continue;
        const flags = [...paths, "--port", match[1]];
        const id = await run({ cli, flags, options, project });
        return await checkStored(data, id);
      }
      throw new Error("fixture_unavailable");
    } finally {
      stop();
      await closed;
      clearTimeout(deadline);
      process.off("SIGINT", stop);
      process.off("SIGTERM", stop);
    }
  } finally {
    rmSync(root, { recursive: true, force: true, maxRetries: 3 });
  }
}
