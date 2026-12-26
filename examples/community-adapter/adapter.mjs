// Run with no arguments to preview one synthetic observation. No daemon needed.
import { execFile } from "node:child_process";
import { randomUUID } from "node:crypto";

// Allocate once when the host opens a session. Keep it across turns and Project changes.
const sessionId = `org.example.local-assistant:${randomUUID()}`;

function toolFinished(exitCode, cwd) {
  const event = {
    schema_version: 1,
    event_id: randomUUID(),
    timestamp_ms: Date.now(),
    harness_id: "community",
    session_id: sessionId,
    event_type: "TOOL_POST",
    cwd, // JSON omits this in the preview. Never infer it from process.cwd().
    network_class: "local_model",
    attribution_source: "community_adapter",
    metrics_only: { tool_name: "check", exit_code: exitCode },
  };
  const body = Buffer.from(JSON.stringify(event));
  if (body.length > 16 * 1024) throw new Error("body_too_large");
  return { id: event.event_id, body };
}

// The CLI validates stdin and handles the local credential. Keep child output private.
function ingest({ cli, flags, options }, body) {
  return new Promise((resolve, reject) => {
    const child = execFile(cli, ["ingest", ...flags], {
      ...options, shell: false, timeout: 3000, killSignal: "SIGKILL", maxBuffer: 4096,
    }, (error, stdout) => {
      if (!error && stdout.trim() === "accepted") resolve();
      else reject(new Error("ingest_failed"));
    });
    child.stdin.on("error", reject);
    child.stdin.end(body);
  });
}

const args = process.argv.slice(2);
if (args.length === 0) {
  console.log(toolFinished(0).body.toString());
} else if (args.length === 2 && args[0] === "--fixture" && ["source", "installed"].includes(args[1])) {
  try {
    const { withFixture } = await import("./fixture.mjs");
    await withFixture(args[1], async (fixture) => {
      const { id, body } = toolFinished(0, fixture.project);
      await ingest(fixture, body);
      await ingest(fixture, body); // Simulate a lost reply without rebuilding the event.
      return id;
    });
    console.log("Two requests accepted. One event stored in the disposable daemon.");
  } catch {
    console.error("Fixture failed. Check the CLI build, ingest support and Node version.");
    process.exitCode = 1;
  }
} else {
  console.error("Usage: node examples/community-adapter/adapter.mjs [--fixture source|installed]");
  process.exitCode = 1;
}
