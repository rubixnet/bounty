import { cp, mkdir, readFile, readdir, writeFile } from "node:fs/promises";
import { join } from "node:path";

async function collectNotices(root, deep = false) {
  const files = await readdir(root, { recursive: deep, withFileTypes: true });
  return files.filter((entry) => entry.isFile() && /^(licen[cs]e|copying|notice|copyright)([._-]|$)/i.test(entry.name));
}

export async function writeWebNotices(standalone, server, revision) {
  const legal = `${server}/public/legal`;
  await mkdir(legal, { recursive: true });
  await cp("../../LICENSE", `${legal}/LICENSE`);
  const notices = [await readFile("../../NOTICE", "utf8")];
  for (const name of ["hackclub-design", "hackclub-icons"]) {
    notices.push(`--- ${name} ---\n${await readFile(`../../docs/notices/${name}.txt`, "utf8")}`);
  }

  const dependencyRoot = "../../node_modules";
  const traced = join(standalone, "node_modules");
  const bundled = new Set(["lit", "lit-html", "lit-element", "@lit/reactive-element"]);
  for (const entry of await readdir(traced, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    if (entry.name.startsWith("@")) {
      for (const child of await readdir(join(traced, entry.name))) bundled.add(`${entry.name}/${child}`);
    } else {
      bundled.add(entry.name);
    }
  }

  const lock = JSON.parse(await readFile("../../package-lock.json", "utf8")).packages;
  const inventory = {};
  for (const name of ["@hackclub/components", "@hackclub/theme", "@hackclub/tokens", "@hackclub/icons"]) {
    const { version, integrity } = lock[`node_modules/${name}`];
    const expected = name === "@hackclub/icons" ? "0.2.2" : "2.0.0";
    if (version !== expected || !integrity) throw new Error(`Review the updated ${name} notice`);
    inventory[name] = { version, integrity, license: name === "@hackclub/icons" ? "BSD-3-Clause" : "MIT" };
  }
  for (const name of [...bundled].sort()) {
    const root = join(dependencyRoot, name);
    const { version, license } = JSON.parse(await readFile(join(root, "package.json"), "utf8"));
    if (!["MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "CC-BY-4.0", "CC0-1.0"].includes(license)) {
      throw new Error(`Review the packaged license for ${name}@${version}: ${license}`);
    }
    const files = await collectNotices(root, name === "next");
    // React's empty client boundary marker ships without its own license file.
    if (name === "client-only" && version === "0.0.1") {
      files.push(...await collectNotices(join(dependencyRoot, "react")));
    }
    if (!files.length) throw new Error(`Missing upstream notices for ${name}@${version}`);
    const locked = lock[`node_modules/${name}`];
    if (locked?.version !== version || !locked.integrity) throw new Error(`Missing lock entry for ${name}`);
    inventory[name] = { version, license, integrity: locked.integrity, notices: files.length };
    for (const file of files) {
      notices.push(`--- ${name}@${version} ${file.name} ---\n${await readFile(join(file.parentPath, file.name), "utf8")}`);
    }
  }
  const sources = JSON.parse(await readFile("../../docs/notices/web-sources.json", "utf8"));
  for (const [name, upstream] of Object.entries(sources)) {
    if (inventory[name]?.version !== upstream.version) throw new Error(`Review the source pin for ${name}`);
    inventory[name].source = upstream.source;
  }
  await writeFile(`${legal}/NOTICE`, notices.join("\n\n"));
  await writeFile(`${legal}/web-dependencies.json`, JSON.stringify({ revision, dependencies: inventory }, null, 2) + "\n");
}
