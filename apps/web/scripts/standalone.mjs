import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { cp, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline/promises";

export async function withStandalone(run, axumPort) {
  const root = await mkdtemp(join(tmpdir(), "traction-web-"));
  let server;
  try {
    // Prove the bundle has no dependency on the checkout's node_modules or assets.
    await cp(".next/standalone", root, { recursive: true, verbatimSymlinks: true });
    // Next's generated entry point turns PORT=0 into 3000. Remove just that
    // fallback in the temporary copy so the OS assigns the port at listen().
    const entry = join(root, "apps/web/server.js");
    const source = await readFile(entry, "utf8");
    const fallback = "parseInt(process.env.PORT, 10) || 3000";
    assert.ok(source.includes(fallback), "Next.js port handling changed");
    await writeFile(entry, source.replace(fallback, "parseInt(process.env.PORT, 10)"));
    server = spawn(process.execPath, [entry], {
      cwd: root,
      env: {
        HOSTNAME: "127.0.0.1",
        PORT: "0",
        NEXT_TELEMETRY_DISABLED: "1",
        ...(axumPort && { TRACTION_AXUM_PORT: axumPort }),
      },
      stdio: ["ignore", "pipe", "inherit"],
    });

    const logs = createInterface({ input: server.stdout, signal: AbortSignal.timeout(30_000) });
    for await (const line of logs) {
      console.error(line);
      const match = line.match(/Local:\s+http:\/\/127\.0\.0\.1:(\d+)/);
      if (match) return await run(Number(match[1]));
    }
    throw new Error("Standalone server failed to start");
  } finally {
    if (server && server.exitCode === null && server.signalCode === null) {
      server.kill();
      await once(server, "exit");
    }
    await rm(root, { recursive: true, force: true });
  }
}
