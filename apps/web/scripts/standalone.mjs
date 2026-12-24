import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { cp, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";

class DeadlineExceededError extends Error {}

export async function within(ms, operation, run) {
  let timer;
  try {
    return await Promise.race([
      new Promise((_, reject) => {
        timer = setTimeout(() => {
          reject(new DeadlineExceededError(`${operation} timed out after ${ms} ms`));
        }, ms);
      }),
      Promise.resolve().then(run),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

export async function withStandalone(run, axumPort) {
  const root = await mkdtemp(join(tmpdir(), "traction-web-"));
  try {
    // Prove the bundle has no dependency on the checkout's node_modules or assets.
    await cp(".next/standalone", root, { recursive: true, verbatimSymlinks: true });
    // Next's generated entry point turns PORT=0 into 3000. Remove just that
    // fallback in the temporary copy so the OS assigns the port at listen().
    const entry = join(root, "apps/web/server.js");
    const source = await readFile(entry, "utf8");
    const fallback = "parseInt(process.env.PORT, 10) || 3000";
    assert.ok(source.includes(fallback), "Next.js port handling changed");
    // The IPC channel also closes when the test runner is killed, so Next
    // cannot outlive its owner even when the runner's finally block is skipped.
    await writeFile(entry,
      'process.once("disconnect", () => process.exit(1));\n' +
      source.replace(fallback, "parseInt(process.env.PORT, 10)"),
    );
    const server = spawn(process.execPath, [entry], {
      cwd: root,
      env: {
        HOSTNAME: "127.0.0.1",
        PORT: "0",
        NEXT_TELEMETRY_DISABLED: "1",
        ...(axumPort && { TRACTION_AXUM_PORT: axumPort }),
      },
      stdio: ["ignore", "pipe", "inherit", "ipc"],
    });

    // Subscribe before the child can exit and keep draining stdout during the
    // test and shutdown. Only the calling script owns the fixture stdout pipe.
    const exited = new Promise((resolve, reject) => {
      server.once("exit", (code, signal) => resolve(signal ?? code));
      server.on("error", reject);
    });
    const logs = createInterface({ input: server.stdout });
    const boundPort = new Promise((resolve) => {
      logs.on("line", (line) => {
        console.error(line);
        const match = line.match(/Local:\s+http:\/\/127\.0\.0\.1:(\d+)/);
        if (match) resolve(Number(match[1]));
      });
    });
    const forceStop = () => server.kill("SIGKILL");
    process.once("exit", forceStop);
    try {
      const stopped = exited.then((status) => {
        throw new Error(`Standalone Next.js (pid ${server.pid}) exited early (${status})`);
      });
      const port = await within(30_000, "Waiting for standalone Next.js to bind", () =>
        Promise.race([boundPort, stopped]),
      );
      return await run(port, server.pid);
    } finally {
      try {
        if (server.pid && server.exitCode === null && server.signalCode === null) {
          server.kill("SIGTERM");
          try {
            await within(5_000, `Stopping standalone Next.js (pid ${server.pid})`, () => exited);
          } catch (error) {
            if (!(error instanceof DeadlineExceededError)) throw error;
            console.error(`[standalone] ${error.message}. Sending SIGKILL.`);
            forceStop();
            await within(5_000, `Reaping standalone Next.js (pid ${server.pid})`, () => exited);
          }
        }
      } finally {
        logs.close();
        server.stdout.destroy();
        process.removeListener("exit", forceStop);
      }
    }
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}
