import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";

const manifest = readFileSync(new URL("../../../Cargo.toml", import.meta.url), "utf8");
const version = manifest.split("[workspace.package]")[1]?.match(/^version = "([\w.+-]+)"/m);
if (!version) throw new Error("Missing Cargo workspace version");
export const tag = `v${version[1]}`;

const revisionFile = new URL("../../../SOURCE-REVISION", import.meta.url);
export const revision = existsSync(revisionFile)
  ? readFileSync(revisionFile, "ascii").trim()
  : execFileSync("git", ["rev-parse", "HEAD"], { encoding: "ascii" }).trim();
if (!/^[a-f0-9]{40}$/.test(revision)) throw new Error("Invalid source revision");
const sourceArchive = `traction-source-${revision}.tar.gz`;
export const sourceUrl = process.env.TRACTION_CORRESPONDING_SOURCE_URL ??
  `https://github.com/rubixnet/bounty/releases/download/${tag}/${sourceArchive}`;
const offer = new URL(sourceUrl);
if (offer.protocol !== "https:" || offer.username || offer.password ||
    !offer.pathname.endsWith(`/${sourceArchive}`) || offer.search || offer.hash) {
  throw new Error("The corresponding-source URL must identify the exact HTTPS archive");
}
