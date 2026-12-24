import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { lstat, mkdir, mkdtemp, readdir } from "node:fs/promises";
import { get } from "node:http";
import { arch, cpus, platform, release, tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { pathToFileURL } from "node:url";
import { gzipSync } from "node:zlib";
import { chromium } from "playwright";
import { withStandalone } from "./standalone.mjs";

const baseline = process.argv.includes("--baseline");
const main = process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url;
const evidence = main ? process.env.TRACTION_WORKBENCH_EVIDENCE ??
  await mkdtemp(join(tmpdir(), "traction-workbench-")) : process.env.TRACTION_WORKBENCH_EVIDENCE;
if (evidence) await mkdir(evidence, { recursive: true });

async function bytes(path) {
  const stat = await lstat(path);
  if (!stat.isDirectory()) return stat.size;
  let size = 0;
  for (const entry of await readdir(path)) size += await bytes(join(path, entry));
  return size;
}

function response(url, encoding) {
  return new Promise((resolve, reject) => {
    get(url, { headers: { "Accept-Encoding": encoding, "Cache-Control": "no-cache" },
      timeout: 5_000 }, (res) => {
      const chunks = [];
      res.on("data", (chunk) => chunks.push(chunk));
      res.on("error", reject);
      res.on("end", () => resolve({
        body: Buffer.concat(chunks), status: res.statusCode, encoding: res.headers["content-encoding"],
      }));
    }).on("error", reject).on("timeout", function () { this.destroy(new Error("Request timed out")); });
  });
}

function processTree(root) {
  const rows = execFileSync("ps", ["-A", "-o", "pid=,ppid=,time=,comm="], { encoding: "utf8" })
    .trim().split("\n").map((row) => {
      const [pid, parent, time, ...command] = row.trim().split(/\s+/);
      const seconds = time.split(/[:-]/).reduce((total, part) => total * 60 + Number(part), 0);
      return { pid: +pid, parent: +parent, seconds, command: command.join(" ") };
    });
  const tree = [];
  function visit(pid) {
    const process = rows.find((row) => row.pid === pid);
    assert.ok(process, "Standalone process disappeared");
    tree.push(process);
    rows.filter((row) => row.parent === pid).forEach((row) => visit(row.pid));
  }
  visit(root);
  return tree;
}

async function serverCpu(origin, pid) {
  const phases = {};
  for (const [name, seconds, requests] of [["warm", 10, 10], ["idle", 60, 0], ["replay", 60, 60]]) {
    const before = processTree(pid);
    const start = performance.now();
    let failures = 0;
    for (let i = 0; i < requests; i++) {
      await sleep(Math.max(0, i * 1000 - (performance.now() - start)));
      try {
        if ((await response(origin + "/", "gzip")).status !== 200) failures++;
      } catch {
        failures++;
      }
    }
    await sleep(Math.max(0, seconds * 1000 - (performance.now() - start)));
    const after = processTree(pid);
    const elapsed = (performance.now() - start) / 1000;
    assert.ok(before.every((row) => after.some(({ pid }) => pid === row.pid)), "Server worker exited");
    const cpu = after.reduce((total, row) =>
      total + row.seconds - (before.find(({ pid }) => pid === row.pid)?.seconds ?? 0), 0);
    const result = { elapsed, cpu, cores: cpu / elapsed, requests, failures, tree: after };
    phases[name] = result;
    console.log("Server CPU", name, JSON.stringify(result));
    assert.equal(failures, 0);
    if (name !== "warm") assert.ok(result.cores < 0.20, "Server CPU exceeded budget");
  }
  return phases;
}

function observe(page, expectedCancellation = () => false) {
  const requests = [];
  const errors = [];
  page.on("response", (res) => {
    if (!res.ok()) errors.push(`HTTP ${res.status()} ${res.url()}`);
  });
  page.on("request", (req) => requests.push({ url: req.url(), kind: req.resourceType() }));
  page.on("requestfailed", (req) => {
    if (!expectedCancellation(req)) errors.push(`Failed ${req.url()} ${req.failure()?.errorText}`);
  });
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (msg) => {
    if (["error", "warning"].includes(msg.type())) errors.push(msg.text());
  });
  return { requests, errors };
}

async function resources(origin, browser) {
  console.log("Host", JSON.stringify({ platform: platform(), release: release(), arch: arch(),
    cpu: cpus()[0].model, logicalCpus: cpus().length, standaloneBytes: await bytes(".next/standalone") }));
  for (const route of ["/", "/comparison"]) {
    const page = await browser.newPage();
    const { requests, errors } = observe(page);
    await page.goto(origin + route, { waitUntil: "networkidle" });
    const totals = {};
    const unique = new Map(requests.map(({ url, kind }) => [url, kind]));
    for (const [url, kind] of unique) {
      assert.equal(new URL(url).origin, origin);
      assert.ok(["document", "stylesheet", "script"].includes(kind), `Unexpected ${kind}: ${url}`);
      const raw = await response(url, "identity");
      const wire = await response(url, "gzip");
      const tally = totals[kind] ??= { count: 0, raw: 0, gzip: 0, wire: 0, gzipResponses: 0 };
      assert.equal(raw.status, 200);
      assert.equal(wire.status, 200);
      tally.count++;
      tally.raw += raw.body.length;
      tally.gzip += gzipSync(raw.body).length;
      tally.wire += wire.body.length;
      tally.gzipResponses += Number(wire.encoding === "gzip");
    }
    console.log("Transfer", route, JSON.stringify(totals));
    if (route === "/") {
      const cdp = await page.context().newCDPSession(page);
      await cdp.send("Performance.enable");
      const taskTime = async () => (await cdp.send("Performance.getMetrics")).metrics
        .find(({ name }) => name === "TaskDuration").value;
      const start = performance.now();
      const before = await taskTime();
      const count = requests.length;
      await sleep(60_000);
      const result = { elapsed: (performance.now() - start) / 1000, taskSeconds: await taskTime() - before,
        additionalRequests: requests.length - count,
        animations: await page.evaluate(() => document.getAnimations().filter((a) => a.playState === "running").length),
      };
      console.log("Browser idle", JSON.stringify(result));
      assert.equal(result.additionalRequests, 0);
      assert.equal(result.animations, 0);
    }
    console.log("Network and console errors", route, JSON.stringify(errors));
    assert.deepEqual(errors, []);
    await page.context().close();
  }
}

async function capture(origin, browser, prefix) {
  for (const javaScriptEnabled of [true, false]) {
    for (const route of ["/", "/comparison"]) {
      for (const width of [360, 1366]) {
        const page = await browser.newPage({ javaScriptEnabled, viewport: { width, height: width === 360 ? 800 : 768 } });
        await page.goto(origin + route, { waitUntil: "networkidle" });
        if (javaScriptEnabled && route === "/") await page.getByRole("button", { name: /Copy/ }).waitFor();
        await page.screenshot({ path: join(evidence,
          `${prefix}-${route === "/" ? "landing" : "comparison"}-${width}-${javaScriptEnabled ? "js" : "nojs"}.png`),
          fullPage: true });
        await page.context().close();
      }
    }
  }
}

const palettes = [
  ["carbon", "Carbon"], ["paper", "Paper"], ["phosphor", "Phosphor"], ["blueprint", "Blueprint"],
];
const skins = [
  ["desk-bot", "Desk Bot"], ["terminal-cat", "Terminal Cat"], ["crt-ghost", "CRT Ghost"], ["minimal-led", "Minimal LED"],
];
const widths = [320, 360, 375, 768, 1024, 1366, 1440];
const installerChoices = ["macos", "linux", "windows", "homebrew"];
const themeKey = "traction.workbench.theme.v1";
const pipKey = "traction.workbench.pip.v1";
const trigger = (page) => page.locator("#workbench-trigger");
const note = (page) => page.locator("#pip-note");
const pip = (page) => page.locator(".pip");
const group = (page, name) => page.getByRole("radiogroup", { name });
const themeGroup = (page) => group(page, "Workbench Theme");
const skinGroup = (page) => group(page, "Pip skin");
const radio = (group, name) => group.getByRole("radio", { name, exact: true });
const focused = (locator) => locator.evaluate((el) => el === document.activeElement);

async function load(page, url) {
  await page.goto(url);
  await trigger(page).waitFor();
  await page.evaluate(() => document.fonts.ready);
}

async function fits(page, width) {
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),
    `Document overflow at ${width}px on ${page.url()}`);
}

async function landingCount(page, js) {
  assert.equal(await page.getByRole("button").count(), js ? 1 : 0);
  assert.equal(await page.locator("input:checked").count(), 1);
  assert.equal(await page.locator("input").count(), js ? 5 : 4);
  assert.equal(await page.locator("select, textarea, summary, [role=button]").count(), 0);
  assert.equal(await page.locator("fieldset code:visible").count(), 1);
}

async function installerBounds(page, js) {
  const results = {};
  for (const id of installerChoices) {
    const label = page.locator(`label[for="${id}"]`);
    await label.click();
    assert.equal(await page.locator("input:checked").getAttribute("id"), id);
    await landingCount(page, js);
    if (js && page.viewportSize().width === 1366) {
      const bottom = (locator) => locator.evaluate((el) => el.getBoundingClientRect().bottom + scrollY);
      results[id] = [await bottom(page.locator("fieldset code:visible")), await bottom(page.getByRole("button"))];
      assert.ok(results[id].every((y) => y <= 768), `${id} command/Copy bottom: ${results[id]}`);
    }
  }
  return results;
}

async function colors(page) {
  return page.evaluate(() => {
    const context = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
    const rgba = (value) => {
      context.clearRect(0, 0, 1, 1);
      context.fillStyle = value;
      context.fillRect(0, 0, 1, 1);
      return [...context.getImageData(0, 0, 1, 1).data];
    };
    function blend(over, under) {
      const a = over[3] / 255;
      const b = under[3] / 255;
      const alpha = a + b * (1 - a);
      return [...over.slice(0, 3).map((value, i) =>
        alpha ? (value * a + under[i] * b * (1 - a)) / alpha : 0), alpha * 255];
    }
    const luminance = (color) => color.slice(0, 3).map((channel) => {
      const n = channel / 255;
      return n <= .04045 ? n / 12.92 : ((n + .055) / 1.055) ** 2.4;
    }).reduce((sum, channel, i) => sum + channel * [.2126, .7152, .0722][i], 0);
    function background(node, initial) {
      let color = initial ?? [0, 0, 0, 0];
      for (let el = node; el && color[3] < 255; el = el.parentElement ?? el.getRootNode().host) {
        color = blend(color, rgba(getComputedStyle(el).backgroundColor));
      }
      if (color[3] < 255) {
        color = blend(color, rgba(getComputedStyle(document.documentElement).getPropertyValue("--ui-canvas")));
      }
      return color;
    }
    const results = [];
    function measure(name, fg, bg, minimum, data = {}) {
      const a = luminance(blend(rgba(fg), bg));
      const b = luminance(bg);
      results.push({ name, ratio: (Math.max(a, b) + .05) / (Math.min(a, b) + .05), minimum, ...data });
    }
    const visible = (el) => el.getClientRects().length && getComputedStyle(el).visibility === "visible";
    for (const el of document.querySelectorAll("main *, header *, footer *, #workbench-settings *")) {
      if (!visible(el) || el.closest("svg") || el.matches(".sr-only")) continue;
      const name = Array.from(el.childNodes).filter((node) => node.nodeType === Node.TEXT_NODE)
        .map((node) => node.textContent).join("").trim();
      if (!name) continue;
      const style = getComputedStyle(el);
      const big = parseFloat(style.fontSize) >= 24 ||
        (parseFloat(style.fontSize) >= 18.67 && Number(style.fontWeight) >= 700);
      const isChip = el.matches(".comparison-page code, .studio-markdown, .workbench-chip");
      if (isChip && (rgba(style.backgroundColor)[3] !== 255 || style.borderTopWidth === "0px" ||
          style.boxShadow === "none" || style.whiteSpace !== "normal")) {
        throw new Error(`Missing recessed chip treatment for ${name}`);
      }
      const minimum = isChip ? 7 : big ? 3 : 4.5;
      measure(name, style.webkitTextFillColor || style.color, background(el), minimum,
        { kind: isChip ? "chip" : big ? "large" : "text", fg: style.color, bg: style.backgroundColor });
      if (el.matches("[role=radio], label, .pip a")) {
        const surrounding = background(el.parentElement);
        if (style.outlineStyle !== "none") measure(name + " focus", style.outlineColor, surrounding, 3, { kind: "focus" });
      }
    }
    for (const el of document.querySelectorAll('.workbench-well :is(.fill-ink,.fill-cobalt,.fill-agent,.fill-verified,.fill-signal,.stroke-ink,pattern path), .session-axis .fill-signal, .frame-art .stroke-verified, .pip svg path, section[aria-labelledby="cost-proof"] .fill-verified')) {
      const style = getComputedStyle(el);
      const fg = el.matches(".stroke-ink, .stroke-verified, pattern path, .pip path") ? style.stroke : style.fill;
      measure(el.getAttribute("class") || "Pip stroke", fg, background(el), 3, { kind: "graphic" });
    }
    const control = Array.from(document.querySelectorAll("hc-button")).find(visible)?.shadowRoot?.querySelector("[part=control]");
    if (control) {
      const style = getComputedStyle(control);
      measure("Copy command", style.color, background(control), 4.5, { kind: "text" });
      if (control.matches(":focus-visible")) {
        measure("Copy focus", style.outlineColor, background(control.getRootNode().host), 3, { kind: "focus" });
      }
    }
    const active = document.activeElement;
    const focusBox = active?.matches("[type=range]") ? active.parentElement : active;
    if (focusBox?.matches(":focus-visible, :has(:focus-visible)")) {
      const style = getComputedStyle(focusBox);
      if (style.outlineStyle !== "none") {
        measure("Focused control", style.outlineColor, background(focusBox.parentElement), 3, { kind: "focus" });
      }
    }
    return results;
  });
}

function assertContrast(results, theme, route) {
  const failing = [...new Map(results.filter(({ ratio, minimum }) => ratio < minimum)
    .map((sample) => [JSON.stringify(sample), sample])).values()];
  assert.deepEqual(failing, [], `${theme} ${route} contrast`);
}

async function themeMatrix(browser, origin) {
  const chipNames = ["VmRSS", "RssAnon", "phys_footprint", "resident_size", "WorkingSetSize", "PrivateUsage",
    "7195279", "traction-budget --tray", "--tray", "budget-report.json"];
  for (const route of ["/", "/comparison"]) {
    const page = await browser.newPage({ colorScheme: "dark", viewport: { width: 1366, height: 768 } });
    const { errors } = observe(page);
    await load(page, origin + route);
    assert.equal(await page.locator("#workbench-settings").isVisible(), false);
    if (route === "/") await page.getByRole("button", { name: "Copy command" }).waitFor();
    for (const [key, name] of palettes) {
      await trigger(page).press("Enter");
      await radio(themeGroup(page), name).click();
      assert.equal(await page.locator("html").getAttribute("data-theme"), key);
      assert.equal(await page.locator("html").evaluate((el) => getComputedStyle(el).colorScheme), key === "paper" ? "light" : "dark");
      await radio(themeGroup(page), name).press("Tab");
      assert.ok(await focused(radio(skinGroup(page), "Desk Bot")));
      const samples = await colors(page);
      assert.ok(samples.some(({ kind }) => kind === "focus"));
      await page.keyboard.press("Escape");
      assert.ok(await focused(trigger(page)));
      assert.equal(await trigger(page).getAttribute("aria-expanded"), "false");
      await trigger(page).hover();
      samples.push(...await colors(page));
      if (route === "/") {
        const bottoms = await installerBounds(page, true);
        console.log("Installer bottom (command, Copy)", key, JSON.stringify(bottoms));
        await page.locator('label[for="windows"]').hover();
        samples.push(...await colors(page));
        await page.getByRole("button").hover();
        samples.push(...await colors(page));
      } else {
        const names = await page.locator(".comparison-page code").allTextContents();
        for (const chip of chipNames) assert.ok(names.includes(chip), chip);
        assert.equal(await page.getByRole("cell", { name: "Unavailable", exact: true }).count(), 18);
        await page.locator(".comparison-page article a").first().hover();
        samples.push(...await colors(page));
      }
      assertContrast(samples, key, route);
      console.log("Contrast", route, key, JSON.stringify(Object.fromEntries(
        [...new Set(samples.map(({ kind }) => kind))].map((kind) => [kind,
          Number(Math.min(...samples.filter((sample) => sample.kind === kind).map(({ ratio }) => ratio)).toFixed(3))]),
      )));
      for (const width of widths) {
        await page.setViewportSize({ width, height: width <= 375 ? 800 : 768 });
        await fits(page, width);
        if (width === 360 || width === 1366) {
          await page.screenshot({ path: join(evidence, `after-${route === "/" ? "landing" : "comparison"}-${key}-${width}.png`),
            fullPage: true });
        }
      }
      await page.setViewportSize({ width: 1366, height: 768 });
      await page.reload();
      await trigger(page).waitFor();
      assert.equal(await page.locator("html").getAttribute("data-theme"), key);
      assert.match(await trigger(page).innerText(), new RegExp(name));
      if (route === "/") await page.getByRole("button", { name: "Copy command" }).waitFor();
    }
    assert.deepEqual(errors, []);
    await page.context().close();
  }
}

async function preferencesAndPip(browser, origin) {
  const context = await browser.newContext({ viewport: { width: 1366, height: 768 } });
  const page = await context.newPage();
  const { errors } = observe(page);
  await load(page, origin);
  await page.getByRole("button", { name: "Copy command" }).waitFor();
  assert.equal(await page.locator("html").getAttribute("data-theme"), "carbon");
  assert.equal(await pip(page).getAttribute("data-pip"), "desk-bot");
  assert.equal(await trigger(page).getAttribute("href"), "#workbench-settings");
  assert.equal(await page.locator("#workbench-settings").count(), 1);
  await trigger(page).press("Space");
  await landingCount(page, true);
  const carbon = radio(themeGroup(page), "Carbon");
  assert.ok(await focused(carbon));
  for (const [key, name] of [["ArrowUp", "Blueprint"], ["ArrowRight", "Carbon"], ["ArrowDown", "Paper"],
    ["End", "Blueprint"], ["Home", "Carbon"], ["ArrowLeft", "Blueprint"], ["Enter", "Blueprint"],
    ["Space", "Blueprint"]]) {
    await page.keyboard.press(key);
    assert.ok(await focused(radio(themeGroup(page), name)), key);
    assert.equal(await radio(themeGroup(page), name).getAttribute("aria-checked"), "true");
    assert.deepEqual(await themeGroup(page).locator('[tabindex="0"]').allTextContents(), [name]);
  }
  await page.screenshot({ path: join(evidence, "after-keyboard-blueprint.png") });
  await page.keyboard.press("Tab");
  assert.ok(await focused(radio(skinGroup(page), "Desk Bot")));
  for (const [key, name] of [["ArrowLeft", "Minimal LED"], ["ArrowUp", "CRT Ghost"], ["Home", "Desk Bot"],
    ["ArrowDown", "Terminal Cat"], ["End", "Minimal LED"], ["ArrowRight", "Desk Bot"], ["Space", "Desk Bot"],
    ["Enter", "Desk Bot"]]) {
    await page.keyboard.press(key);
    assert.ok(await focused(radio(skinGroup(page), name)), key);
    assert.deepEqual(await skinGroup(page).locator('[tabindex="0"]').allTextContents(), [name]);
  }
  await page.keyboard.press("Tab");
  const back = page.getByRole("link", { name: "Back to workbench" });
  assert.ok(await focused(back));
  await page.keyboard.press("Tab");
  assert.equal(await focused(trigger(page)), false);
  await back.press("Enter");
  assert.ok(await focused(trigger(page)));

  const scenario = (name) => radio(group(page, "Sample scenario"), name);
  const full = page.getByRole("link", { name: "Full hour" });
  const poke = page.getByRole("link", { name: "Poke Pip" });
  assert.equal(await poke.getAttribute("href"), "#pip-note");
  const silhouettes = new Set();
  for (const [skin, name] of skins) {
    await trigger(page).press("Enter");
    await radio(skinGroup(page), name).click();
    assert.equal(await pip(page).getAttribute("data-pip"), skin);
    assert.ok(await focused(radio(skinGroup(page), name)));
    await page.keyboard.press("Escape");
    assert.ok(await focused(trigger(page)));
    silhouettes.add(await pip(page).locator("svg g path").first().getAttribute("d"));
    const eyes = new Set();
    for (const [mood, label, activate] of [
      ["coding", "Coding", () => scenario("Code by hand").press("Enter")],
      ["ai_paired", "AI paired", () => scenario("Pair with AI").press("Space")],
      ["idle_autonomous", "Autonomous", () => scenario("Walk away (AI loop)").press("Enter")],
      ["spoof_alert", "Review pin", () => scenario("Run Mouse Jiggler").press("Enter")],
      ["offline", "Offline", () => page.context().setOffline(true)],
    ]) {
      await activate();
      await page.waitForFunction((mood) => document.querySelector(".pip")?.dataset.mood === mood, mood);
      assert.equal(await note(page).textContent(), label);
      eyes.add(await pip(page).locator("svg g path").nth(1).getAttribute("d"));
      await poke.press("Space");
      const first = await note(page).textContent();
      assert.ok(first.startsWith(label + " · "));
      assert.ok(await focused(poke));
      const motion = await pip(page).locator("svg g").evaluate((g) => {
        const { animationName, animationDuration, animationIterationCount } = getComputedStyle(g);
        return { animationName, animationDuration, animationIterationCount };
      });
      if (mood === "offline") assert.equal(motion.animationName, "none");
      else {
        assert.equal(motion.animationName, "pip");
        assert.equal(motion.animationIterationCount, "1");
        assert.ok(1000 * parseFloat(motion.animationDuration) <= 320);
      }
      await poke.press("Enter");
      assert.notEqual(await note(page).textContent(), first);
      await poke.press("Space");
      assert.equal(await note(page).textContent(), first);
    }
    assert.equal(eyes.size, 5);
    await page.context().setOffline(false);
    await page.waitForFunction(() => document.querySelector(".pip")?.dataset.mood === "spoof_alert");
    assert.equal(await note(page).textContent(), "Review pin");
    await full.press("Enter");
  }
  assert.equal(silhouettes.size, 4);
  await page.getByRole("link", { name: "Compare trackers" }).click();
  await trigger(page).waitFor();
  assert.match(await trigger(page).innerText(), /Blueprint.*Minimal LED/s);
  await page.getByRole("link", { name: "Traction home" }).click();
  await trigger(page).waitFor();
  assert.equal(await pip(page).getAttribute("data-pip"), "minimal-led");

  const other = await context.newPage();
  await load(other, origin + "/comparison");
  await trigger(other).press("Enter");
  await radio(themeGroup(other), "Paper").click();
  await radio(skinGroup(other), "Terminal Cat").click();
  await page.waitForFunction(() => document.documentElement.dataset.theme === "paper" &&
    document.querySelector(".pip")?.dataset.pip === "terminal-cat");
  assert.deepEqual(await other.evaluate(() => Object.keys(localStorage).sort()), [pipKey, themeKey].sort());
  await other.evaluate((key) => localStorage.removeItem(key), pipKey);
  await page.waitForFunction(() => document.querySelector(".pip")?.dataset.pip === "desk-bot");
  await other.evaluate(() => localStorage.clear());
  await page.waitForFunction(() => document.documentElement.dataset.theme === "carbon");
  await other.close();

  await page.emulateMedia({ reducedMotion: "reduce" });
  await full.press("Enter");
  await poke.press("Enter");
  assert.equal(await pip(page).locator("svg g").evaluate((g) => getComputedStyle(g).animationName), "none");
  await page.locator("#review-sample").screenshot({ path: join(evidence, "after-reduced-motion.png") });
  await page.emulateMedia({ forcedColors: "active" });
  await trigger(page).press("Enter");
  assert.equal(await carbon.evaluate((el) => getComputedStyle(el).textDecorationLine), "underline");
  assert.ok(await focused(carbon));
  await page.screenshot({ path: join(evidence, "after-forced-colors.png") });
  await page.keyboard.press("Escape");
  assert.deepEqual(errors, []);
  await page.context().close();
}

async function degraded(browser, origin) {
  for (const mode of ["denied", "invalid"]) {
    const page = await browser.newPage();
    const { errors } = observe(page);
    await page.addInitScript(({ mode, themeKey, pipKey }) => {
      if (mode === "denied") {
        for (const method of ["getItem", "setItem"]) {
          Storage.prototype[method] = () => { throw new DOMException("Fixture", "SecurityError"); };
        }
        Object.defineProperty(navigator, "clipboard", { value: {
          writeText: async () => { throw new DOMException("Fixture", "NotAllowedError"); },
        } });
      } else {
        localStorage.setItem(themeKey, "constructor");
        localStorage.setItem(pipKey, "unknown");
      }
    }, { mode, themeKey, pipKey });
    await load(page, origin);
    assert.match(await trigger(page).innerText(), /Carbon.*Desk Bot/s);
    await trigger(page).press("Space");
    await radio(themeGroup(page), "Phosphor").click();
    await radio(skinGroup(page), "CRT Ghost").click();
    await page.keyboard.press("Escape");
    assert.match(await trigger(page).innerText(), /Phosphor.*CRT Ghost/s);
    if (mode === "denied") {
      await page.getByRole("button", { name: "Copy command" }).click();
      await page.getByRole("status").filter({ hasText: "Select and copy the command manually." }).waitFor();
      await landingCount(page, true);
      await page.getByRole("link", { name: "Copy Markdown" }).press("Space");
      const snippet = page.locator("#studio-markdown");
      assert.ok(await focused(snippet));
      assert.equal(await page.evaluate(() => getSelection().toString()), await snippet.textContent());
      await page.getByText("Markdown selected for copying").waitFor();
    }
    await page.reload();
    await trigger(page).waitFor();
    assert.match(await trigger(page).innerText(), /Carbon.*Desk Bot/s);
    assert.deepEqual(errors, []);
    await page.context().close();
  }
  const page = await browser.newPage({ javaScriptEnabled: false });
  for (const route of ["/", "/comparison"]) {
    await page.goto(origin + route);
    assert.equal(await trigger(page).isVisible(), false);
    assert.equal(await page.locator("html").evaluate((el) => getComputedStyle(el).colorScheme), "dark");
    for (const width of widths) {
      await page.setViewportSize({ width, height: width <= 375 ? 800 : 768 });
      await fits(page, width);
      if (width === 360 && route === "/") {
        await installerBounds(page, false);
        assert.equal(await pip(page).getAttribute("data-pip"), "desk-bot");
        assert.equal(await page.getByRole("slider").count(), 0);
        await page.locator("#sample-pin").click();
        assert.equal(new URL(page.url()).hash, "#sample-finding");
        assert.ok(await page.locator("#sample-finding").isVisible());
        const record = page.locator("#privacy-local-record code");
        assert.equal(await record.isVisible(), false);
        await page.getByRole("link", { name: "View sample record", exact: true }).click();
        assert.ok(await record.isVisible());
      }
    }
    if (route === "/comparison") {
      assert.equal(await page.getByRole("cell", { name: "Unavailable", exact: true }).count(), 18);
      for (const id of ["anti-spoof", "cost-proof"]) await page.locator(`h2#${id}`).waitFor();
      assertContrast(await colors(page), "carbon (no JS)", route);
    }
  }
  await page.goto(origin + "/sign-in");
  await page.getByRole("heading", { name: "Sign in to Traction" }).waitFor();
  assertContrast(await colors(page), "carbon (no JS)", "/sign-in");
  await page.context().close();

  const touch = await browser.newPage({ hasTouch: true, isMobile: true, viewport: { width: 360, height: 800 } });
  await load(touch, origin);
  await trigger(touch).tap();
  await radio(themeGroup(touch), "Blueprint").tap();
  await touch.getByRole("link", { name: "Back to workbench" }).tap();
  await fits(touch, 360);
  await landingCount(touch, true);
  await touch.context().close();

  const zoom = await browser.newPage({ viewport: { width: 683, height: 384 }, deviceScaleFactor: 2 });
  for (const route of ["/", "/comparison"]) {
    await load(zoom, origin + route);
    await trigger(zoom).press("Enter");
    await fits(zoom, 683);
    if (route === "/") {
      await zoom.keyboard.press("Escape");
      await zoom.locator('label[for="windows"]').click();
      await fits(zoom, 683);
      await zoom.screenshot({ path: join(evidence, "landing-effective-200-percent.png"), fullPage: true });
    }
  }
  await zoom.context().close();
}

const tab = (page, name) => page.getByRole("tab", { name, exact: true });
const panel = (page, name) => page.getByRole("tabpanel", { name, exact: true });
const checked = (locator) => locator.getAttribute("aria-checked");

async function sessionScenarios(page) {
  const scenarios = group(page, "Sample scenario");
  const slider = page.getByRole("slider", { name: "Inspect minute" });
  const pin = page.locator("#sample-pin");
  const pairedFiles = [
    2, 5, 3, 7, 2, 1, 4, 2, 6, 3, 8, 2, ...Array(30).fill(0),
    3, 5, 7, 2, 6, 4, 8, 2, 3, 6, 4, 5, 1, 4, 7, 3, 5, 2,
  ];
  const modes = [
    ["Code by hand", "Home", ["50m", "0s", "0s"], 9, "No sample finding", (i) => {
      const human = i < 25 || (i >= 30 && i < 55);
      return [human ? 60 : 0, 0, 0, human ? [2, 5, 1, 4, 0, 3, 7, 2][(i < 25 ? i : i - 5) % 8] : 0];
    }],
    ["Pair with AI", "ArrowRight", ["30m", "42m", "28m 30s"], 9, "Rank #1 · Activity without file changes",
      (i) => [i < 12 || i >= 42 ? 60 : 0, i >= 6 && i < 48 ? 60 : 0, i === 13 ? 30 : i >= 14 && i < 42 ? 60 : 0, pairedFiles[i]]],
    ["Run Mouse Jiggler", "ArrowDown", ["20m", "0s", "0s"], 10, "Simulated input, no file changes", (i) => {
      const human = i < 10 || i >= 50;
      return [human ? 60 : 0, 0, 0, human ? [3, 0, 2, 4][(i < 10 ? i : i - 40) % 4] : 0];
    }],
    ["Walk away (AI loop)", "End", ["12m", "54m", "46m 30s"], 14, "Agent continued after presence lapsed",
      (i) => [i < 12 ? 60 : 0, i >= 6 ? 60 : 0, i === 13 ? 30 : i > 13 ? 60 : 0, i < 12 ? pairedFiles[i] : i % 5 === 0 ? 2 : 0]],
  ];
  assert.equal(await checked(radio(scenarios, "Pair with AI")), "true");
  assert.equal(await slider.inputValue(), "9");
  for (const [name, key, totals, minute, finding, slots] of modes) {
    await scenarios.locator('[tabindex="0"]').press(key);
    assert.ok(await focused(radio(scenarios, name)));
    assert.equal(await checked(radio(scenarios, name)), "true");
    assert.equal(await slider.inputValue(), String(minute));
    assert.deepEqual(await page.locator(".session-labels strong").allTextContents(), totals);
    assert.ok((await pin.textContent()).includes(finding));
    assert.equal(await page.locator("#sample-finding").isVisible(), false);
    await slider.press("Home");
    for (let i = 0; i < 60; i++) {
      const [human, agent, unverified, files] = slots(i);
      const read = `14:${String(i).padStart(2, "0")} UTC, ${human}s human, ${agent}s agent, ${unverified}s unverified, ${files} file mutations`;
      assert.equal(await slider.getAttribute("aria-valuetext"), read, `${name} minute ${i}`);
      if (i < 59) await slider.press("ArrowRight");
    }
    await landingCount(page, true);
  }
  await radio(scenarios, "Walk away (AI loop)").press("ArrowLeft");
  await radio(scenarios, "Run Mouse Jiggler").press("ArrowUp");
  assert.equal(await slider.inputValue(), "9");
  assert.equal(await pin.getAttribute("aria-current"), "false");
  await pin.press("Enter");
  assert.ok(await focused(slider));
  assert.equal(await slider.inputValue(), "12");
  await slider.press("ArrowRight");
  assert.match(await slider.getAttribute("aria-valuetext"), /14:13 UTC, 0s human, 60s agent, 30s unverified, 0 file mutations/);
  await page.getByRole("link", { name: "Full hour" }).press("Space");
  assert.equal(await slider.inputValue(), "9");
  assert.equal(await pin.getAttribute("aria-current"), "false");
  assert.equal(await page.locator("#sample-finding").isVisible(), false);
}

async function frameStrip(page) {
  const mask = (number) => page.getByRole("switch", { name: `Mask Frame 0${number}`, exact: true });
  const redact = page.getByRole("switch", { name: "Redact sample Frame", exact: true });
  const submit = panel(page, "Before you submit");
  const record = async () => {
    const value = await submit.locator("code").textContent();
    const json = JSON.parse(value);
    assert.equal(JSON.stringify(json), value);
    assert.match(json.record.frame_hash, /^[a-f0-9]{64}$/);
    return json;
  };
  const hashes = new Set();
  for (let i = 1; i <= 6; i++) {
    await mask(i).press(i % 2 ? "Space" : "Enter");
    assert.ok(await focused(mask(i)));
    assert.equal(await checked(mask(i)), "true");
    assert.notEqual(await mask(i).locator(".frame-art").evaluate(el => getComputedStyle(el).backgroundImage), "none");
    assert.equal(await checked(redact), "true");
    await page.getByRole("status").filter({ hasText: `${i} of 6 masked` }).waitFor();
    await submit.getByText("100% redacted", { exact: true }).waitFor();
    const after = await record();
    assert.equal(after.reason, "user");
    assert.equal(after.redacted, true);
    hashes.add(after.record.frame_hash);
    await redact.press("Enter");
    assert.equal(await checked(mask(i)), "false");
    await submit.getByText("0% redacted", { exact: true }).waitFor();
    assert.deepEqual(await record(), { ...after, reason: null, redacted: false });
    await redact.press("Space");
    assert.deepEqual(await record(), after);
    await tab(page, "Before you submit").press("End");
    await tab(page, "What gets synced").press("ArrowLeft");
    assert.equal(await checked(redact), "true");
    await landingCount(page, true);
  }
  assert.equal(hashes.size, 6);
  await page.getByRole("link", { name: "View sample record", exact: true }).press("Space");
  assert.ok(await submit.locator("code").isVisible());
  for (let i = 1; i <= 6; i++) await mask(i).click();
  await page.getByRole("status").filter({ hasText: "0 of 6 masked" }).waitFor();
}

async function studio(page) {
  const style = ["GitHub README SVG Card", "Build Story", "Craft Breakdown", "Compact Badge"];
  const variants = ["", "story", "craft", "compact"];
  const publicSwitch = page.getByRole("switch", { name: "Public profile" });
  const rootTheme = await page.locator("html").getAttribute("data-theme");
  for (const [theme, name] of palettes) {
    await radio(group(page, "Card Theme"), name).click();
    assert.equal(await page.locator("html").getAttribute("data-theme"), rootTheme);
    for (let i = 0; i < style.length; i++) {
      const name = style[i];
      await tab(page, name).press("Enter");
      const active = panel(page, name);
      assert.equal(await active.locator(".studio-art").getAttribute("data-theme"), theme);
      const markdown = active.locator("code");
      const copy = active.getByRole("link", { name: "Copy Markdown" });
      assert.equal(await copy.getAttribute("href"), "#studio-markdown");
      if (i === 0) {
        assert.equal(await active.getByRole("img").count(), 2);
        assert.match(await markdown.textContent(), /badge\.svg\)\]/);
      } else {
        const download = active.getByRole("link", { name: "Download sample SVG" });
        const filename = `traction-${theme}-${variants[i]}.svg`;
        assert.equal(await download.getAttribute("download"), filename);
        assert.equal(await download.getAttribute("href"), await active.getByRole("img").getAttribute("src"));
        assert.equal(await markdown.textContent(), `![Traction sample](./${filename})`);
        const xml = decodeURIComponent((await download.getAttribute("href")).split(",")[1]);
        assert.match(xml, /<title id="sample-title">/);
        const [file] = await Promise.all([page.waitForEvent("download"), download.press("Enter")]);
        assert.equal(file.suggestedFilename(), filename);
        assert.equal(await file.failure(), null);
        await file.delete();
      }
      await copy.press(i % 2 === 0 ? "Space" : "Enter");
      await active.getByRole("status").filter({ hasText: "Markdown copied" }).waitFor();
      assert.equal(await page.evaluate(() => navigator.clipboard.readText()), await markdown.textContent());
      await publicSwitch.press("Space");
      assert.equal(await active.locator("img, svg, code, time, a").count(), 0);
      assert.equal(await page.locator('img[src^="data:image/svg+xml"]').count(), 0);
      assert.equal((await active.textContent()).trim(), "Profile not foundPublic profile and embeds unavailable.");
      await tab(page, name).press("Enter");
      assert.equal(await checked(publicSwitch), "false");
      await landingCount(page, true);
      await publicSwitch.press("Enter");
      assert.equal(await active.getByText("Markdown copied").count(), 0);
      if (i === 2) await active.getByText(/Owner preview/).waitFor();
    }
    await page.locator(".studio-layout").screenshot({ path: join(evidence, `studio-compact-${theme}.png`) });
  }
  await publicSwitch.press("Space");
  await radio(group(page, "Card Theme"), "Paper").press("Enter");
  await tab(page, "Craft Breakdown").press("Enter");
  const craft = panel(page, "Craft Breakdown");
  assert.equal(await checked(publicSwitch), "false");
  assert.equal(await craft.locator("img, svg, code, time, a").count(), 0);
  await publicSwitch.press("Space");
  await craft.getByText(/Owner preview/).waitFor();
  assert.deepEqual(await page.evaluate(() => Object.keys(localStorage)), []);
  await tab(page, "Build Story").press("ArrowLeft");
  assert.ok(await focused(tab(page, style[0])));
}

async function playableLanding(browser, origin) {
  const page = await browser.newPage({
    viewport: { width: 1366, height: 768 }, permissions: ["clipboard-read", "clipboard-write"],
  });
  const { requests, errors } = observe(page);
  await load(page, origin);
  for (const [name, href] of [
    ["How it works", "#how-it-works"], ["Privacy", "#privacy"], ["What counts", "#what-counts"],
    ["Timeline evidence", "#review-sample"], ["Anomaly pins", "#sample-pin"],
    ["Submission integrity", "/comparison#anti-spoof"], ["Hosting cost", "/comparison#cost-proof"],
  ]) {
    assert.equal(await page.getByRole("link", { name, exact: true }).getAttribute("href"), href);
    if (href.startsWith("#")) assert.equal(await page.locator(href).count(), 1);
  }
  await sessionScenarios(page);
  await frameStrip(page);
  await studio(page);
  await sharingNote(page);
  assert.deepEqual(errors, []);
  assert.ok(requests.every(({ url }) => new URL(url).origin === origin));
  await page.context().close();
}

async function sharingNote(page) {
  const note = page.getByText("This studio previews fictional data. Anyone with the link can see a published profile, and the program’s authorized reviewers receive bundles you submit for review.", { exact: true });
  assert.ok(await note.isVisible());
}

async function comparisonEvidence(browser, origin) {
  const page = await browser.newPage({ javaScriptEnabled: false, viewport: { width: 360, height: 800 } });
  try {
    await page.goto(origin);
    await sharingNote(page);
    await page.goto(origin + "/comparison");
    await fits(page, 360);
    const contents = page.getByRole("navigation", { name: "Comparison contents" });
    for (const href of await contents.locator("a").evaluateAll((links) => links.map((link) => link.hash))) {
      assert.equal(await page.locator(href).count(), 1);
    }
    const audit = page.getByRole("region", { name: "Verified Architecture & Privacy Trade-offs" });
    const repos = new Set();
    for (const item of await audit.getByRole("link").evaluateAll((anchors) =>
      anchors.map((anchor) => ({ href: anchor.href, label: anchor.textContent })))) {
      const match = item.label.match(/^([\w-]+\/[\w-]+)@([\da-f]{40}) (.+):(\d+)-(\d+)$/);
      assert.ok(match, item.label);
      const [, repo, revision, path, start, end] = match;
      assert.equal(item.href, `https://github.com/${repo}/blob/${revision}/${path.split("/").map(encodeURIComponent).join("/")}#L${start}-L${end}`);
      repos.add(repo);
    }
    assert.equal(repos.size, 8);
    assert.equal(await page.locator("#test-method + ol > li").count(), 4);
    for (const region of [
      page.getByRole("region", { name: "Traction’s Idle Budget" }).getByRole("region"),
      page.getByRole("region", { name: "Fixture results" }),
    ]) {
      await region.focus();
      await region.press("ArrowRight");
      const scrollLeft = () => region.evaluate((el) => el.scrollLeft);
      for (let sample = 0; sample < 20 && await scrollLeft() === 0; sample++) await sleep(25);
      assert.ok(await scrollLeft() > 0, "ArrowRight scrolls the focused table");
      const last = region.locator("tbody tr:last-child td:last-child");
      const lastColumnInView = () => last.evaluate((cell) => {
        const bounds = cell.getBoundingClientRect();
        const region = cell.closest("[role=region]").getBoundingClientRect();
        return bounds.right <= region.right;
      });
      for (let step = 0; step < 10 && !await lastColumnInView(); step++) {
        await region.press("ArrowRight");
        await sleep(125);
      }
      assert.ok(await lastColumnInView(), "Keyboard reaches the last column");
    }
  } finally {
    await page.context().close();
  }
}

export async function identityThemes(browser, origin, route, storageState) {
  const slug = route === "/dashboard" ? "dashboard" : "public-profile";
  const caption = route === "/dashboard" ? "Setup guide" : "Public view";
  for (const javaScriptEnabled of [false, true]) {
    const page = await browser.newPage({ javaScriptEnabled, storageState });
    const cancellations = [];
    const { errors } = observe(page, (request) => {
      const url = new URL(request.url());
      const reason = request.failure()?.errorText;
      const blockedScript = !javaScriptEnabled && reason === "csp" && request.resourceType() === "script" &&
        url.pathname.startsWith("/_next/static/");
      const disconnectedStream = reason === "net::ERR_ABORTED" && url.pathname === "/api/owner/live";
      if (url.origin !== origin || !(blockedScript || disconnectedStream)) return false;
      cancellations.push([url.pathname, reason]);
      return true;
    });
    try {
      await page.goto(origin + route);
      if (javaScriptEnabled) await trigger(page).waitFor();
      for (const [key, name] of javaScriptEnabled ? palettes : palettes.slice(0, 1)) {
        if (javaScriptEnabled) {
          await trigger(page).press("Enter");
          await radio(themeGroup(page), name).click();
          await radio(skinGroup(page), "Terminal Cat").click();
          assert.ok(await focused(radio(skinGroup(page), "Terminal Cat")));
          await page.keyboard.press("Escape");
          assert.ok(await focused(trigger(page)));
          assert.equal(await page.locator("html").getAttribute("data-theme"), key);
        }
        assert.equal(await pip(page).count(), 1);
        assert.equal(await pip(page).getAttribute("data-pip"), javaScriptEnabled ? "terminal-cat" : "desk-bot");
        assert.equal(await note(page).textContent(), caption);
        const samples = await colors(page);
        assertContrast(samples, key, route);
        const minima = Object.fromEntries([...new Set(samples.map(({ kind }) => kind))].map(kind =>
          [kind, Math.min(...samples.filter(sample => sample.kind === kind).map(sample => sample.ratio)).toFixed(3)]));
        console.error("Identity contrast", slug, key, javaScriptEnabled ? "JS" : "no JS", JSON.stringify(minima));
        for (const width of widths) {
          await page.setViewportSize({ width, height: width <= 375 ? 800 : 768 });
          await fits(page, width);
          if (evidence && (width === 360 || width === 1366)) {
            await page.screenshot({ path: join(evidence, `${slug}-${key}-${width}${javaScriptEnabled ? "" : "-nojs"}.png`), fullPage: true });
          }
        }
        if (javaScriptEnabled) {
          await page.reload();
          await trigger(page).waitFor();
          assert.equal(await page.locator("html").getAttribute("data-theme"), key);
        }
      }
      console.error("Identity browser cancellations", slug, JSON.stringify(cancellations));
      assert.deepEqual(errors, []);
    } finally {
      await page.context().close();
    }
  }
}

if (main) console.log("Screenshots:", evidence);
if (main) await withStandalone(async (port, pid) => {
  const origin = `http://127.0.0.1:${port}`;
  const browser = await chromium.launch();
  try {
    if (!baseline) {
      await themeMatrix(browser, origin);
      await preferencesAndPip(browser, origin);
      await degraded(browser, origin);
      await playableLanding(browser, origin);
      await comparisonEvidence(browser, origin);
    }
    if (!process.argv.includes("--checks-only")) {
      await capture(origin, browser, baseline ? "before" : "after-default");
      await resources(origin, browser);
      await serverCpu(origin, pid);
    }
  } finally {
    await browser.close();
  }
});
