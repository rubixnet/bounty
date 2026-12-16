// Generate the mixed-load Frame corpus in an empty output directory.
// Every screen uses synthetic text. Most Frames use the daemon's default
// target height and quality. Every fifth Frame exercises larger capture settings.
import { chromium } from "playwright";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";

const [output] = process.argv.slice(2);
if (!output) throw new Error("usage: node scripts/load-frames.mjs OUTPUT_DIR");
await mkdir(output, { recursive: true });
const browser = await chromium.launch();
try {
  const page = await browser.newPage();
  for (let i = 0; i < 45; i++) {
    const frame = await page.evaluate((index) => {
      const canvas = document.createElement("canvas");
      const large = index % 5 === 0;
      canvas.width = large ? 1600 : 1280;
      canvas.height = large ? 900 : 720;
      const ctx = canvas.getContext("2d");
      const [w, h] = [canvas.width, canvas.height];
      const kind = index % 3;
      const light = kind === 2;
      const text = light ? "#26374c" : "#d6e0f4";
      const muted = light ? "#54657b" : "#a3b0c6";
      const accent = light ? "#0a5798" : "#9ad8f4";
      const rect = (x, y, width, height, color) => {
        ctx.fillStyle = color;
        ctx.fillRect(x, y, width, height);
      };
      const label = (value, x, y, color = text, size = 16) => {
        ctx.fillStyle = color;
        ctx.font = `${size}px monospace`;
        ctx.fillText(value, x, y);
      };
      const phrases = [
        "resolve the candidate location before reading the manifest",
        "compare the current snapshot with the previous observation",
        "update the result using the cached request metadata",
        "walk the linked project roots in insertion order",
        "check that the generated response has an expected status",
        "collect completed records and return the next cursor",
        "compute the elapsed time from the local monotonic clock",
      ];
      rect(0, 0, w, h, light ? "#fbfcff" : "#171e2a");
      rect(0, 0, w, 50, light ? "#e5ebf5" : "#243044");
      label(["Editor · fixture/src/lib.rs", "Terminal · fixture workspace", "Documentation · Fixture API"][kind], 28, 32);
      label(`sample branch / task-${String(index + 1).padStart(2, "0")}`, w - 360, 32, muted);
      if (kind !== 1) {
        rect(0, 50, 250, h - 50, light ? "#f0f3f9" : "#202a3a");
        label(kind === 0 ? "EXPLORER" : "CONTENTS", 20, 95, accent);
        for (let row = 0; row < 20; row++) {
          const group = ["project", "sources", "runtime", "tests", "examples"][row % 5];
          label(`${row % 4 ? "  " : ""}${group}/item_${index * 3 + row}`, 20, 131 + row * 25, muted, 14);
        }
      }
      const left = kind === 1 ? 30 : 280;
      for (let row = 0; row < Math.floor((h - 110) / 21); row++) {
        const y = 84 + row * 21;
        const n = index * 41 + row;
        const phrase = phrases[(n + Math.floor(row / 4)) % phrases.length];
        const lines = [
          [`pub fn sample_${n}(root: &Path) -> Result<Record> {`, `    // ${phrase}`,
            `    let item_${n} = resolve(root, "fixture-${index}/entry-${n}")?;`, "}", ""],
          [`test fixture::observations::case_${n} ... ok`, `[worker-${n % 5}] ${phrase}`,
            `    status=200  items=${n % 37}  elapsed=${n % 143}ms  revision=fixture`, "", ""],
          [`Section ${row + 1}  /  Operation ${n}`, `To proceed, ${phrase}.`,
            `Example: GET /fixture/v1/records/${n}?limit=${n % 19 + 1}`, "", ""],
        ][kind];
        if (kind === 0) label(String(n + 1).padStart(4), left, y, muted, 14);
        label(lines[(row + index) % 5], left + (kind === 0 ? 60 : 0), y, row % 5 === 0 ? accent : text);
      }
      rect(0, h - 25, w, 25, light ? "#d6e3f6" : "#293a57");
      label("Traction fixture workspace  •  UTF-8  •  Local", 18, h - 8, text, 13);
      return canvas.toDataURL("image/webp", large ? 0.5 : 0.15);
    }, i);
    const prefix = "data:image/webp;base64,";
    if (!frame.startsWith(prefix)) throw new Error("Chromium did not encode a WebP");
    await writeFile(join(output, `frame-${String(i).padStart(2, "0")}.webp`), Buffer.from(frame.slice(prefix.length), "base64"));
  }
} finally {
  await browser.close();
}
