import { cp } from "node:fs/promises";

const server = ".next/standalone/apps/web";
await cp(".next/static", `${server}/.next/static`, { recursive: true });
await cp("public", `${server}/public`, { recursive: true });
