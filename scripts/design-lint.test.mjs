import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const lint = fileURLToPath(new URL("./design-lint.mjs", import.meta.url));

function check(t, files) {
  const cwd = mkdtempSync(join(tmpdir(), "traction-design-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  for (const root of ["apps/web", "packages/ui"]) mkdirSync(join(cwd, root), { recursive: true });
  for (const [path, source] of Object.entries(files)) {
    const file = join(cwd, path);
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, source);
  }
  return spawnSync(process.execPath, [lint], { cwd, encoding: "utf8" });
}

function assertViolations(t, cases) {
  const files = Object.fromEntries(Object.entries(cases).map(([path, [, source]]) => [path, source]));
  const result = check(t, files);
  assert.equal(result.status, 1, result.stderr);
  const messages = result.stderr.split("\n");
  for (const [path, [rule]] of Object.entries(cases)) {
    assert.ok(
      messages.some((line) => line.startsWith(path + ":") && line.includes(`: ${rule} -`)),
      `Missing ${rule} in ${path}\n${result.stderr}`,
    );
  }
}

test("seam components, token references, ordinary utilities and SVG fragments pass", (t) => {
  const result = check(t, {
    "packages/ui/package.json": '{"dependencies":{"@hackclub/icons":"0.2.2"}}',
    "packages/ui/src/design-seam/index.tsx": 'export { default as Icon } from "@hackclub/icons"',
    "packages/ui/src/design-seam/theme.css":
      '@import "@hackclub/tokens/tailwind.css"; @theme { --spacing: var(--hc-space-1); --color-ink: #123; }',
    "apps/web/app/page.tsx": `
      import { Icon } from "@traction/ui";
      import "./icons.css";
      // Example of what to avoid: import "@hackclub/theme"; gap-[13px] #abc
      export default () => <a href="#abc" className="p-4 md:gap-2 text-ink gap-[var(--space-card)]"
        style={{ margin: 0, paddingInline: "var(--space-card)" }}><Icon /></a>;`,
    "apps/web/app/globals.css": `
      @import "@traction/ui/theme.css";
      /* margin: 12px; color: #123; */
      #abc { margin: 0 auto; padding: var(--space-card); @apply gap-4; }`,
    "apps/web/public/logo.svg": '<svg><path fill="url(#abc)" stroke="currentColor"/></svg>',
    "apps/web/.next/standalone/app.js": 'import "@hackclub/icons"',
    "packages/ui/node_modules/lib/x.css": "a { color: #def }",
    "crates/traction-server/assets/review/style.css": "a { padding: 7px }",
  });
  assert.equal(result.status, 0, result.stderr);
});

test("ordinary coordinates, iconv-lite and unrelated package subpaths pass", (t) => {
  const result = check(t, {
    "packages/ui/src/labels.ts": 'import { labels } from "data/icons"',
    "apps/web/scripts/coordinates.ts": `
      import iconv from "iconv-lite";
      const point = { left: 12, top: 8 };
      point.left = 16;
      point["top"] = 4;`,
  });
  assert.equal(result.status, 0, result.stderr);
});

test("the UI manifest cannot hide an out-of-seam Hack Club import behind an npm alias", (t) => {
  const result = check(t, {
    "packages/ui/package.json": '{"dependencies":{"hc-theme":"npm:@hackclub/theme@2.0.0"}}',
    "packages/ui/src/card.ts": 'import theme from "hc-theme"',
    "apps/web/app/page.tsx": 'export default () => null',
  });
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /packages\/ui\/package\.json:1: hackclub -/);
});

test("inline spacing checks result branches, including fallbacks and signed numbers", (t) => {
  assertViolations(t, {
    "apps/web/app/page.tsx": ["spacing", 'const el = <i style={{ padding: compact ? 8 : 16 }} />'],
    "packages/ui/src/gap.tsx": ["spacing", 'const el = <i style={{ gap: dense ? space[2] : (wide ? 0 : 6 as const) }} />'],
    "apps/web/app/offset.ts": ["spacing", 'const style = { marginTop: offset ?? (-3.5) }'],
    "apps/web/scripts/set.js": ["spacing", 'el.style.padding = compact && 12'],
    "apps/web/scripts/gap.js": ["spacing", 'el.style.setProperty("gap", token || 7)'],
    "apps/web/app/box.tsx": ["spacing", 'const box = { ["paddingBlock"]: 9 }; const el = <b style={dense ? box : undefined} />'],
    "packages/ui/src/card.tsx": ["spacing", 'const el = <b className="sm:[margin:0_13px]" />'],
    "packages/ui/src/scales.ts": ["spacing", 'export const spacing = [0, 6, 13] as const'],
    "apps/web/app/tokens.ts": ["spacing", 'export const tokens = { spacing: { card: "13px" } }'],
    "packages/ui/tailwind.config.js": ["spacing", 'export default {theme:{extend:{gap:{card:"13px"}}}}'],
  });
});

test("spacing tokens, zero, comparisons and token indices are allowed in branches", (t) => {
  const result = check(t, {
    "apps/web/app/page.tsx": `
      const el = <i style={{ padding: width > 480 ? space[4] : space[2],
        margin: compact ? 0 : "var(--spacing)", gap: override ?? theme.spacing(3) }} />;
      el.style.marginLeft = compact && space[1];`,
  });
  assert.equal(result.status, 0, result.stderr);
});

test("shorthand style properties use the local spacing value", (t) => {
  assertViolations(t, {
    "apps/web/app/page.tsx": ["spacing", 'const padding = 13; const el = <div style={{ padding }} />'],
    "packages/ui/src/card.tsx": ["spacing", `
      function Card() {
        const gap = "13px";
        return <div style={{ gap }} />;
      }`],
  });
  const result = check(t, {
    "apps/web/app/page.tsx": `
      const padding = 13;
      function Page() {
        const padding = "var(--spacing)";
        return <div style={{ padding }} />;
      }`,
  });
  assert.equal(result.status, 0, result.stderr);
});

test("explicit style properties check local spacing constants", (t) => {
  assertViolations(t, {
    "apps/web/app/page.tsx": ["spacing", 'const gutter = 13; const el = <div style={{ padding: gutter }} />'],
    "packages/ui/src/card.tsx": ["spacing", `
      const gutter = "13px";
      const alias = gutter;
      const el = <div style={{ padding: dense ? alias : "var(--spacing)" }} />;`],
  });
  const result = check(t, {
    "apps/web/app/page.tsx": `
      const gutter = 13;
      function Page() {
        const gutter = "var(--spacing)";
        return <div style={{ padding: gutter }} />;
      }`,
  });
  assert.equal(result.status, 0, result.stderr);
});

test("Tailwind space overrides cannot add spacing utilities outside the seam", (t) => {
  assertViolations(t, {
    "apps/web/tailwind.config.ts": ["spacing", 'export default {theme:{extend:{space:{card:"13px"}}}}'],
    "packages/ui/tailwind.config.cjs": ["spacing", 'module.exports = {theme:{space:{card:"13px"}}}'],
  });
  const result = check(t, {
    "apps/web/app/data.ts": 'export const space = { right: 12, left: 8 }',
  });
  assert.equal(result.status, 0, result.stderr);
});

test("static assets and scoped icon packages are identified by package name", (t) => {
  assertViolations(t, {
    "apps/web/app/page.tsx": ["icon", 'import { Camera } from "iconoir-react"'],
    "apps/web/app/icon.ts": ["icon", 'import camera from "lucide-static/icons/camera.svg"'],
    "packages/ui/src/icon.tsx": ["icon", 'export { Add } from "@carbon/icons-react"'],
    "apps/web/package.json": ["icon", '{"dependencies":{"glyphs":"npm:@carbon/icons@11"}}'],
    "apps/web/app/icons.css": ["icon", '@import "https://cdn.example/npm/lucide-static@1/font/lucide.css";'],
    "apps/web/scripts/icon.js": ["icon", 'require("@lucide/lab")'],
    "packages/ui/src/brand.ts": ["icon", 'import { Mark } from "@vendor/brand-icons/react"'],
    "apps/web/scripts/arrows.cjs": ["icon", 'module.require("@phosphor-icons/web")'],
    "apps/web/app/boxicons.ts": ["icon", 'import "boxicons"'],
    "packages/ui/src/icon.css": ["icon", '@import "boxicons/css/boxicons.min.css";'],
  });
  const result = check(t, {
    "apps/web/app/page.tsx": 'import Button from "@carbon/react"; import local from "./lucide-static";',
    "packages/ui/src/icons.ts": 'export * from "@example/ui/icons-react"',
  });
  assert.equal(result.status, 0, result.stderr);
});

test("first-party dotfiles and preprocessor stylesheets are scanned", (t) => {
  assertViolations(t, {
    "apps/web/app/.environment.ts": ["hackclub", 'import "@hackclub/theme"'],
    "apps/web/app/card.module.scss": ["spacing", ".card { padding: 13px; }"],
    "apps/web/app/card.module.sass": ["spacing", ".card\n  padding: 13px"],
    "packages/ui/src/card.less": ["spacing", ".card { padding: 13px; }"],
  });
});

test("issue numbers in prose are not inline colors", (t) => {
  const result = check(t, {
    "apps/web/app/page.tsx": `
      const label = "Review issue #123";
      const el = <button aria-label={label} title="Review issue #123" />;`,
    "packages/ui/src/template.tsx": `
      const label = \`Open \${listName} issue #123\`;
      const el = <button aria-label={label} title={\`Review issue #123\`} />;`,
  });
  assert.equal(result.status, 0, result.stderr);
  assertViolations(t, {
    "apps/web/app/page.tsx": ["color", 'const el = <div aria-label="Review issue #123" style={{ color: "#123" }} />'],
    "packages/ui/src/mixed.tsx": ["color", `
      const label = "#123";
      const el = <div aria-label={label} style={{ color: label }} />;`],
    "apps/web/app/scoped.tsx": ["color", `
      const label = "#123";
      function Page() {
        const label = "Review issue #123";
        return <div aria-label={label} />;
      }
      const style = { color: label };`],
  });
});

test("web app manifests reject literal theme and background colors but allow URL fragments", (t) => {
  assertViolations(t, {
    "apps/web/app/manifest.webmanifest": ["color", '{"theme_color":"#AbC"}'],
    "apps/web/public/site.webmanifest": ["color", '{"background_color":"#01234567"}'],
    "apps/web/app/manifest.json": ["color", '{"theme_color":"#010203"}'],
    "apps/web/app/manifest.ts": ["color", 'export default () => ({ background_color: "#abc" })'],
  });
  const result = check(t, {
    "apps/web/app/manifest.webmanifest": '{"start_url":"/#abc","shortcuts":[{"url":"#123"}]}',
  });
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /1 files, 0 violations/);
});

test("script fragments in link destinations pass while the same strings in styles fail", (t) => {
  const result = check(t, {
    "apps/web/app/page.tsx": `
      const destinations = [{ href: "#abc" }, { href: "/docs#123456" }];
      const section = "#fffa";
      const el = <a href={active ? section : "#abcd"} />;
      const use = <use xlinkHref={"#abc"} />;`,
    "apps/web/scripts/links.js": `
      const href = "#abc";
      link.href = "#abc";
      link.setAttribute("href", "#abc");
      location.hash = "#abc";
      document.querySelector("#abc").scrollIntoView();`,
  });
  assert.equal(result.status, 0, result.stderr);
  assertViolations(t, {
    "apps/web/app/page.tsx": ["color", 'const el = <a href={"#abc"} style={{ color: on ? "#abc" : ink }} />'],
    "apps/web/scripts/link.js": ["color", 'link.style.color = "#abc"'],
    "packages/ui/src/paint.ts": ["color", 'const accent = "#abc"; export const style = { color: accent }'],
    "apps/web/app/mixed.tsx": ["color", 'const color = "#abc"; const el = <a href={color} style={{ color }} />'],
    "apps/web/scripts/stroke.js": ["color", 'path.setAttribute("stroke", "#abc")'],
  });
});

test("CI fails and locates each violation across both source trees", (t) => {
  assertViolations(t, {
    "apps/web/app/(public)/u/[handle]/page.tsx": ["hackclub", `
      import {
        Badge
      } from "@hackclub/theme";
      export default () => <Badge />;`],
    "packages/ui/src/design-seam-extra/index.ts": ["hackclub", 'export * from "@hackclub/tokens"'],
    "apps/web/design-seam/import.cts": ["hackclub", 'import t = require("@hackclub/tokens")'],
    "apps/web/scripts/generate.mjs": ["hackclub", 'await import(/* lazy */ "@hackclub/theme/base")'],
    "packages/ui/src/load.mts": ["hackclub", 'import(`@hackclub/${theme}`)'],
    "packages/ui/src/base.css": ["hackclub", '@import url("@hackclub/theme/base.css");'],
    "apps/web/app/icon.jsx": ["icon", 'import { Arrow } from "lucide-react"'],
    "apps/web/app/feather.tsx": ["icon", 'import { Camera } from "react-feather"'],
    "packages/ui/src/camera.ts": ["icon", 'export { default } from "react-feather/dist/icons/camera"'],
    "packages/ui/icons.ts": ["icon", 'export * from "@heroicons/react/24/solid"'],
    "apps/web/public/widget.cjs": ["icon", 'require("react-icons/fa")'],
    "apps/web/app/icons.css": ["icon", '@import "@fortawesome/fontawesome-free/css/all.css";'],
    "apps/web/package.json": ["icon", '{"dependencies":{"glyphs":"npm:lucide-react@latest"}}'],
    "packages/ui/src/lazy.ts": ["icon", 'const glyph = await import("@tabler/icons-react")'],
    "apps/web/public/widget.svg": ["icon", '<svg><use href="https://cdn.example/heroicons/x"/></svg>'],
    "apps/web/app/card.tsx": ["color", 'const el = <i style={{ color: "#AbCd" }} />'],
    "apps/web/public/badge.svg": ["color", '<svg><path stroke="#AB12ef99"/></svg>'],
    "apps/web/app/theme.css": ["color", ".card { background: linear-gradient(#ABC, transparent) }"],
    "apps/web/app/button.tsx": ["color", 'const el = <button className="hover:bg-[#ac12EF]" />'],
    "apps/web/app/paint.ts": ["color", 'const fill = "rgb(1 2 3)"'],
    "packages/ui/src/card.ts": ["color", 'const svg = `<rect fill="#abc" />`'],
    "packages/ui/src/banner.tsx": ["spacing", 'const el = <i style={{ marginTop: 13 }} />'],
    "apps/web/app/position.tsx": ["spacing", 'const el = <i style={{ left: 12, top: 8 }} />'],
    "apps/web/app/position.ts": ["spacing", 'const point: React.CSSProperties = { left: 12, top: 8 }'],
    "apps/web/app/offset.tsx": ["spacing", 'const offset = { left: 12 }; const el = <i style={offset} />'],
    "apps/web/app/viewport.css": ["spacing", ".card { padding: 2vi }"],
    "apps/web/app/viewport.tsx": ["spacing", 'const el = <i className="p-[2vi]" />'],
    "packages/ui/src/container.css": ["spacing", ".card { gap: 1cqmin }"],
    "packages/ui/src/label.tsx": ["spacing", 'const el = <i className="mt-[1rcap]" />'],
    "apps/web/app/grid.tsx": ["spacing", 'const el = <i style={{ gap: "0 1.25rem" }} />'],
    "apps/web/scripts/badge.js": ["spacing", 'const svg = \'<svg style="padding:5px"/>\''],
    "apps/web/app/link.ts": ["spacing", 'const cls = `md:hover:-mt-[13px]`'],
    "apps/web/app/attrs.ts": ["spacing", 'const cls = "block md:[padding:12px]"'],
    "apps/web/public/app.js": ["spacing", 'el.style.paddingBlockStart = "2em"'],
    "apps/web/public/script.js": ["spacing", 'el.style.setProperty("margin", "7px")'],
    "packages/ui/src/styles.ts": ["spacing", 'el.style["rowGap"] = "1.5rem"'],
    "packages/ui/src/grid.css": ["spacing", ".grid { @apply gap-x-[1.25rem]; }"],
    "apps/web/app/scale.css": ["spacing", "@theme { --spacing-gutter: 17px; }"],
    "apps/web/app/reset.css": ["spacing", "@theme { --spacing-*: initial; }"],
    "packages/ui/src/list.module.css": ["spacing", ".row { padding-inline: 0 7px }"],
    "apps/web/tailwind.config.ts": ["spacing", 'export default {theme:{extend:{spacing:{card:"13px"}}}}'],
    "packages/ui/tailwind.config.cjs": ["spacing", 'module.exports = {theme:{"spacing": {}}}'],
  });
});
