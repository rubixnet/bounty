import { cp, readdir, rm } from "node:fs/promises";
import { join } from "node:path";
import { revision } from "./release.mjs";
import { writeWebNotices } from "../../../scripts/web-notices.mjs";

const standalone = ".next/standalone";
const server = `${standalone}/apps/web`;
await cp(".next/static", `${server}/.next/static`, { recursive: true });
await cp("public", `${server}/public`, { recursive: true });

// No application route needs native image optimization.
for (const name of ["sharp", "@img", "@emnapi"]) {
  await rm(join(standalone, "node_modules", name), { recursive: true, force: true });
}

for (const dir of [`${server}/.next/static`, `${server}/public`]) {
  for (const file of await readdir(dir, { recursive: true })) {
    if (/\.(woff2?|ttf|otf|eot)$/i.test(file)) {
      throw new Error(`Unreviewed font in the public package: ${file}`);
    }
  }
}
await writeWebNotices(standalone, server, revision);
