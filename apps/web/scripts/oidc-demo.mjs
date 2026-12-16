import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline/promises";

export async function withOidcDemo(binary, axumPort, webPort, run, invalidToken) {
  const args = ["--port", String(axumPort), "--web-port", String(webPort)];
  if (invalidToken) args.push("--invalid-token", invalidToken);
  assert.ok(process.env.TRACTION_DEMO_DATABASE_URL, "a disposable demo database is required");
  const server = spawn(binary, args, { stdio: ["ignore", "pipe", "inherit"] });
  try {
    await once(server, "spawn");
    const output = createInterface({ input: server.stdout, signal: AbortSignal.timeout(45_000) });
    for await (const origin of output) {
      assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
      return await run(origin);
    }
    throw new Error("The local OIDC demo did not start");
  } finally {
    if (server.pid && server.exitCode === null && server.signalCode === null) {
      server.kill();
      await once(server, "exit");
    }
  }
}
