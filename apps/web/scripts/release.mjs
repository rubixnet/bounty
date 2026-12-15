import { readFileSync } from "node:fs";

const manifest = readFileSync(new URL("../../../Cargo.toml", import.meta.url), "utf8");
const version = manifest.split("[workspace.package]")[1]?.match(/^version = "([\w.+-]+)"/m);
if (!version) throw new Error("Missing Cargo workspace version");
export const tag = `v${version[1]}`;
