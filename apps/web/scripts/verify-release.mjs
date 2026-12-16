import { execFileSync } from "node:child_process";
import { withStandalone } from "./standalone.mjs";

const html = await withStandalone(async (port) => {
  const page = await fetch(`http://127.0.0.1:${port}/`, {
    redirect: "error",
    signal: AbortSignal.timeout(30_000),
  });
  if (page.status !== 200) throw new Error(`Landing page returned HTTP ${page.status}`);
  return page.text();
});

execFileSync("python3", ["../../scripts/verify_landing.py", ...process.argv.slice(2)], {
  input: html,
  stdio: ["pipe", "inherit", "inherit"],
});
