import assert from "node:assert/strict";
import { once } from "node:events";
import { execFile } from "node:child_process";
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { createInterface } from "node:readline/promises";
import { promisify } from "node:util";
import { chromium } from "playwright";
import { within, withStandalone } from "./standalone.mjs";

const [, , tag] = process.argv;
const downloads = "https://github.com/rubixnet/bounty/releases/download";
const shellCommand = (url) =>
  `(installer=$(curl -qfsSL --proto-redir '=https' ${url}) && sh -c "$installer" sh ${tag})`;
const HTTP_TIMEOUT = 15_000;
const BROWSER_TIMEOUT = 15_000;
const CLOSE_TIMEOUT = 5_000;
const widths = [320, 360, 375, 768, 1024, 1440, 1366];

async function axumFixture(port) {
  // Reserve stdout for the bound port. Rust replies with the Axum fixture.
  const input = createInterface({ input: process.stdin });
  const closed = once(input, "close").then(() => {
    throw new Error("Rust closed stdin before sending the Axum fixture");
  });
  console.log(port);
  try {
    const signal = AbortSignal.timeout(150_000);
    return JSON.parse(await Promise.race([input.question("", { signal }), closed]));
  } catch (error) {
    throw new Error("Waiting for the Axum fixture failed", { cause: error });
  } finally {
    input.close();
    process.stdin.destroy();
  }
}

async function loopback(url, options = {}) {
  try {
    const response = await fetch(url, { ...options, signal: AbortSignal.timeout(HTTP_TIMEOUT) });
    // Consume even status-only responses so their sockets can be released.
    return { status: response.status, url: response.url, body: Buffer.from(await response.arrayBuffer()) };
  } catch (error) {
    throw new Error(`${options.method ?? "GET"} ${url} failed (headers/body deadline ${HTTP_TIMEOUT} ms)`, {
      cause: error,
    });
  }
}

async function checkRoutes(origin, bundleA, bundleB) {
  const url = (path) => origin + path;
  const license = await loopback(url("/legal/LICENSE"));
  assert.equal(license.status, 200);
  assert.match(license.body.toString(), /GNU AFFERO GENERAL PUBLIC LICENSE/);
  const notices = await loopback(url("/legal/NOTICE"));
  assert.equal(notices.status, 200);
  assert.match(notices.body.toString(), /The Hack Foundation/);
  const inventory = await loopback(url("/legal/web-dependencies.json"));
  assert.equal(inventory.status, 200);
  const { revision, dependencies } = JSON.parse(inventory.body.toString());
  assert.match(revision, /^[a-f0-9]{40}$/);
  const reviewed = JSON.parse(await readFile(new URL("../../../docs/notices/web-sources.json", import.meta.url)));
  for (const [name, upstream] of Object.entries(reviewed)) {
    assert.ok(dependencies[name]?.integrity);
    assert.equal(dependencies[name].source, upstream.source);
  }
  const landing = await loopback(url("/"));
  assert.ok(landing.body.toString().includes(
    `href="${downloads}/${tag}/traction-source-${revision}.tar.gz"`,
  ));
  assert.equal((await loopback(url("/_next/image?url=%2Frobots.txt&w=640&q=75"))).status, 404);
  const robots = await loopback(url("/robots.txt"));
  assert.equal(robots.status, 200);
  assert.match(robots.body.toString(), /Disallow: \/review\//);
  for (const path of ["/api/miss", "/auth/miss", "/v1/miss", "/review/miss"]) {
    const response = await loopback(url(path));
    assert.equal(response.status, 404);
    assert.equal(response.body.toString(), "", path);
  }
  const review = await loopback(url("/review"));
  assert.equal(review.url, url("/review/"));
  assert.match(review.body.toString(), /\/review\/app.js/);
  assert.ok(review.body.toString().includes(
    `href="${downloads}/${tag}/traction-source-${revision}.tar.gz"`,
  ));
  if (process.env.TRACTION_REQUIRE_DB === "1") {
    assert.ok(bundleA && bundleB, "PostgreSQL checks require both walkthrough submissions");
  }
  for (const bundle of [bundleA ?? "unknown", bundleB ?? "unknown"]) {
    const submission = `/review/submissions/${bundle}`;
    assert.equal((await loopback(url(submission))).status, 401);
    assert.equal((await loopback(url(`/v1${submission}/view`))).status, 401);
  }
  assert.equal((await loopback(url("/v1/review/me"))).status, 401);
  assert.equal((await loopback(url("/"), { method: "POST" })).status, 405);
  assert.equal((await loopback(url("/"), { method: "HEAD" })).status, 200);
}

async function checkReviewer(browser, origin, bundleA, bundleB) {
  if (bundleA && bundleB) {
    const session = await browser.newContext({ baseURL: origin });
    session.setDefaultTimeout(BROWSER_TIMEOUT);
    try {
      await checkReviewPins(session, bundleA, bundleB);
    } finally {
      await within(CLOSE_TIMEOUT, "Closing the reviewer context", () => session.close());
    }
  }
}

async function openSubmission(session, bundle) {
  const page = await session.newPage();
  const path = `/review/submissions/${bundle}`;
  const [data, response] = await Promise.all([
    page.waitForResponse((reply) => new URL(reply.url()).pathname === `/v1${path}/view`),
    page.goto(path),
  ]);
  assert.equal(response.status(), 200);
  assert.match(response.headers()["content-type"], /^text\/html/);
  assert.equal(await page.locator("body").getAttribute("data-bundle"), bundle);
  assert.equal(data.status(), 200);
  const { report, timeline_available, extent } = await within(
    HTTP_TIMEOUT, `Reading /v1${path}/view`, () => data.json(),
  );
  assert.equal(report.bundle_id, bundle);
  assert.equal(timeline_available, true);
  await page.locator("#strip dl").waitFor();
  return { page, pins: report.pins, extent };
}

async function checkInterval(page, pin) {
  const axis = page.locator("#tracks .axis");
  const cursor = new Date(pin.start_ms).toISOString().slice(0, 19).replace("T", " ");
  await axis.getByText(`cursor ${cursor} UTC`, { exact: true }).waitFor();
  const [from, , to] = await axis.locator("span").allTextContents();
  const timestamp = (label) => Date.parse(label.replace(" ", "T").replace(" UTC", ":00Z"));
  assert.ok(timestamp(from) <= pin.start_ms);
  assert.ok(timestamp(to) >= pin.end_ms);
  assert.equal(await page.locator("#tracks .lane").count(), 4);
  assert.equal(await page.locator("#tracks").evaluate((tracks) => tracks === document.activeElement), true);
  return timestamp(to) - timestamp(from);
}

async function checkReviewPins(session, bundleA, bundleB) {
  const login = await session.request.get("/auth/review", { maxRedirects: 0, timeout: HTTP_TIMEOUT });
  assert.equal(login.status(), 302);
  assert.equal(login.headers().location, "/review/");
  const me = await session.request.get("/v1/review/me", { timeout: HTTP_TIMEOUT });
  assert.equal(me.status(), 200);
  assert.deepEqual(await me.json(), { display_name: "Fixture reviewer", role: "reviewer" });

  const a = await openSubmission(session, bundleA);
  assert.equal(a.pins.length, 1);
  assert.equal(a.pins[0].reason_code, "self_built");
  assert.equal(await a.page.locator("#pin-count").innerText(), "1 finding");
  const build = a.page.getByRole("button", { name: /Rank #1 Build signature unavailable/ });
  assert.match(await build.innerText(), /could not verify a CI build signature/);
  await a.page.keyboard.press("Tab"); // All submissions
  await a.page.keyboard.press("Tab"); // Rank #1
  assert.equal(await build.evaluate((button) => button === document.activeElement), true);
  await a.page.keyboard.press("Enter");
  await checkInterval(a.page, a.pins[0]);

  const { page, pins, extent } = await openSubmission(session, bundleB);
  assert.equal(await page.locator("#pin-count").innerText(), "4 findings");
  assert.equal(pins[0].reason_code, "impossible_offline_cloud_session");
  assert.equal(pins[1].reason_code, "zero_change_stretch");
  const cloud = page.getByRole("button", { name: /Rank #1 Cloud AI time marked offline/ });
  const noChanges = page.getByRole("button", { name: /Rank #2 Activity without file changes/ });
  assert.match(await cloud.innerText(), /which the server marked as offline/);
  assert.match(await noChanges.innerText(), /without any recorded file changes or commits/);
  const details = page.locator("#pin-list li").first().locator("details");
  const code = details.locator("code.reason");
  assert.equal(await code.isVisible(), false);
  await page.keyboard.press("Tab"); // All submissions
  await page.keyboard.press("Tab"); // Rank #1
  assert.equal(await cloud.evaluate((button) => button === document.activeElement), true);
  await page.keyboard.press("Enter");
  const zoomed = await checkInterval(page, pins[0]);
  assert.ok(zoomed < extent.to_ms - extent.from_ms, "selecting rank #1 zooms the Flamegraph");

  await cloud.focus();
  await page.keyboard.press("Tab"); // Technical details
  assert.equal(await details.locator("summary").evaluate((summary) => summary === document.activeElement), true);
  await page.keyboard.press("Enter");
  assert.equal(await code.innerText(), "impossible_offline_cloud_session");
  assert.equal(await code.isVisible(), true);
  await page.keyboard.press("Tab"); // Rank #2
  assert.equal(await noChanges.evaluate((button) => button === document.activeElement), true);
  await page.keyboard.press("Space");
  await checkInterval(page, pins[1]);

  const syncedLater = page.getByRole("button", { name: /Rank #4 Activity synced later/ });
  assert.match(await syncedLater.innerText(), /Severity Informational · Duration 120 min/);
  await syncedLater.click();
  await checkInterval(page, {
    start_ms: extent.from_ms,
    end_ms: extent.from_ms + 120 * 60_000,
  });

  await cloud.click();
  assert.equal(await checkInterval(page, pins[0]), zoomed);
}

async function checkCommands(browser, origin) {
  for (const [userAgent, preferred] of [
    ["Mozilla/5.0 (Windows NT 10.0; Win64; x64)", "windows"],
    ["Microsoft-Windows/10.0 (Windows NT 10.0; Win64; x64)", "windows"],
    ["Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 (KHTML, like Gecko)", "macos"],
    ["Mozilla/5.0 (X11; CrOS Linux x86_64)", "macos"],
    ["Mozilla/5.0 (X11; Linux x86_64)", "linux"],
    ["Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)", "macos"],
    ["Unknown", "macos"],
  ]) {
    const page = await browser.newPage({
      javaScriptEnabled: false,
      userAgent,
      extraHTTPHeaders: { "x-traction-origin": "https://untrusted.invalid" },
      viewport: { width: 360, height: 800 },
    });
    page.setDefaultTimeout(BROWSER_TIMEOUT);
    const response = await page.goto(origin);
    assert.equal(response.status(), 200);
    assert.equal(await page.locator("input:checked").getAttribute("value"), preferred);
    const visible = page.locator("fieldset code:visible");
    assert.match(await visible.innerText(), new RegExp(`install-${preferred}\\.`));
    for (const name of ["macos", "linux", "windows", "homebrew"]) {
      await page.locator(`label[for="${name}"]`).click();
      const command = await visible.innerText();
      const file = `install-${name}.${name === "windows" ? "ps1" : "sh"}`;
      const url = `${downloads}/${tag}/${file}`;
      if (name === "windows") {
        assert.ok(command.includes(`Invoke-WebRequest -UseBasicParsing "${url}"`), command);
        assert.ok(command.endsWith(` ${tag}`), command);
      } else {
        assert.equal(command, shellCommand(url));
      }
      assert.ok(await visible.evaluate((el) => el.getBoundingClientRect().right <= innerWidth));
    }
    await within(CLOSE_TIMEOUT, `Closing the ${preferred} installer page`, () => page.close());
  }
}

async function checkComparison(browser, origin) {
  const page = await browser.newPage({
    javaScriptEnabled: false,
    viewport: { width: 360, height: 800 },
  });
  page.setDefaultTimeout(BROWSER_TIMEOUT);
  try {
    await page.goto(origin);
    const [response] = await Promise.all([
      page.waitForResponse(`${origin}/comparison`),
      page.getByRole("link", { name: "Compare trackers" }).click(),
    ]);
    assert.equal(response.status(), 200);
    assert.match(response.headers()["content-type"], /^text\/html/);
    const html = await within(HTTP_TIMEOUT, "Reading the comparison response", () => response.text());
    assert.match(html, /<h1[^>]*>Compare time trackers<\/h1>/);
    await page.getByRole("heading", { name: "Compare time trackers" }).waitFor();
    for (const tracker of ["Traction", "Hackatime", "Kairos", "Lapse", "Lookout", "Hack Hour"]) {
      await page.getByRole("heading", { name: tracker, exact: true }).waitFor();
      const measurements = page.getByRole("row").filter({
        has: page.getByRole("rowheader", { name: tracker, exact: true }),
      });
      assert.equal(await measurements.getByRole("cell", { name: "Unavailable", exact: true }).count(), 3);
    }
    await page.getByRole("row", { name: /macos-latest.*phys_footprint.*resident_size/ }).waitFor();
    await page.getByText(/About 60 seconds after extra context/).waitFor();
    await page.getByRole("link", { name: "Step 5 walkthrough log" }).waitFor();
    for (const id of ["anti-spoof", "cost-proof"]) {
      await page.locator(`h2#${id}`).waitFor();
    }
    const evidence = page.getByRole("region", { name: "Anti-Spoof evidence" });
    for (const attack of ["Synthetic HID jiggler", "Scripted OpenCode loop", "Static or blank Frames"]) {
      await evidence.getByRole("rowheader", { name: attack }).getByRole("link").waitFor();
    }
    await evidence.getByText(/150-second turn/).waitFor();
    await evidence.getByText(/Comparing decoded pixels/).waitFor();
    const costs = page.getByRole("region", { name: "Modeled all-in hosting cost" });
    await costs.getByText("$277.99/mo", { exact: true }).waitFor();
    await costs.getByText("$372.99/mo", { exact: true }).waitFor();
    assert.equal(await page.getByRole("cell", { name: "Unavailable", exact: true }).count(), 18);
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    for (const width of widths) {
      await page.setViewportSize({ width, height: 768 });
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),
        `comparison overflows at ${width}px`);
    }
  } finally {
    await within(CLOSE_TIMEOUT, "Closing the comparison page", () => page.close());
  }
}

async function checkDemos(page) {
  const fits = () => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth);
  const focused = (locator) => locator.evaluate((element) => element === document.activeElement);
  for (const width of widths) {
    await page.setViewportSize({ width, height: 768 });
    assert.ok(await fits(), `landing overflows at ${width}px`);
    if (width === 1366) {
      for (const id of ["macos", "linux", "windows", "homebrew"]) {
        await page.locator(`label[for="${id}"]`).click();
        for (const el of [page.getByRole("button"), page.locator("fieldset code:visible")]) {
          assert.ok(await el.evaluate((node) => node.getBoundingClientRect().bottom + scrollY <= 768), id);
        }
      }
    }
  }

  const slider = page.getByRole("slider", { name: "Inspect minute" });
  assert.match(await slider.getAttribute("aria-valuetext"), /14:09 UTC, 60s human, 60s agent/);
  await slider.press("End");
  assert.equal(await slider.inputValue(), "59");
  await slider.press("Home");
  assert.equal(await slider.inputValue(), "0");
  await slider.click();
  assert.ok([29, 30].includes(Number(await slider.inputValue())));
  const pin = page.getByRole("link", { name: /Rank #1 · Activity without file changes/ });
  await pin.press("Enter");
  await page.getByText(/Activity continued for 30 minutes/).waitFor();
  assert.ok(await focused(slider));
  assert.equal(await slider.inputValue(), "12");
  assert.equal(await pin.getAttribute("aria-current"), "true");
  await slider.press("ArrowRight");
  assert.match(await slider.getAttribute("aria-valuetext"), /14:13 UTC, 0s human, 60s agent, 30s unverified, 0 file mutations/);
  await page.getByRole("link", { name: "Full hour" }).press("Space");
  assert.equal(await slider.inputValue(), "9");
  assert.equal(await pin.getAttribute("aria-current"), "false");
  assert.equal(await page.locator("#sample-finding").isVisible(), false);

  const tab = (name) => page.getByRole("tab", { name, exact: true });
  const panel = (name) => page.getByRole("tabpanel", { name, exact: true });
  async function move(from, key, to) {
    await tab(from).press(key);
    await panel(to).waitFor();
    assert.ok(await focused(tab(to)));
    assert.equal(await tab(to).getAttribute("aria-selected"), "true");
    assert.equal(await tab(to).getAttribute("tabindex"), "0");
    assert.equal(await tab(from).getAttribute("tabindex"), "-1");
    assert.equal(await tab(to).getAttribute("aria-controls"), await panel(to).getAttribute("id"));
  }
  const json = async (name) => {
    const text = await panel(name).locator("code").textContent();
    const value = JSON.parse(text);
    assert.equal(JSON.stringify(value), text, name);
    return value;
  };
  const local = panel("While you code");
  await local.getByRole("link", { name: "View sample record" }).press("Enter");
  assert.ok(await local.locator("code").isVisible());
  assert.equal((await json("While you code")).schema_version, 1);
  await move("While you code", "ArrowLeft", "What gets synced");
  const synced = panel("What gets synced");
  await synced.getByText(/project names and paths.*OS username/).waitFor();
  await synced.getByText(/zero raw source code, prompts or keystrokes/).waitFor();
  assert.equal((await json("What gets synced")).work_buckets[0].agent_compute_sec, 60);
  await move("What gets synced", "ArrowLeft", "Before you submit");
  const bundle = panel("Before you submit");
  const redact = page.getByRole("switch", { name: "Redact sample Frame" });
  const before = await json("Before you submit");
  assert.equal(before.redacted, false);
  assert.equal(before.reason, null);
  assert.match(before.record.frame_hash, /^[a-f0-9]{64}$/);
  assert.equal(await bundle.getByText("Included").count(), 2);
  await redact.press("Space");
  await bundle.getByText("100% redacted").waitFor();
  await bundle.getByText("Sample hash chain verified").waitFor();
  assert.deepEqual(await json("Before you submit"), { ...before, reason: "user", redacted: true });
  assert.equal(await bundle.getByText("Removed").count(), 2);
  await move("Before you submit", "End", "What gets synced");
  await move("What gets synced", "ArrowLeft", "Before you submit");
  assert.equal(await redact.getAttribute("aria-checked"), "true");
  await redact.press("Enter");
  await bundle.getByText("0% redacted", { exact: true }).waitFor();
  assert.deepEqual(await json("Before you submit"), before);
  await move("Before you submit", "Home", "While you code");

  await move("Build Story", "ArrowLeft", "GitHub README SVG Card");
  const embeds = panel("GitHub README SVG Card");
  assert.equal(await embeds.getByRole("img").count(), 2);
  assert.match(await embeds.innerText(), /badge\.svg\)\]/);
  const sharing = page.getByRole("switch", { name: "Public profile" });
  await sharing.press("Enter");
  await page.getByText("Profile not found").waitFor();
  assert.equal(await page.locator('img[src^="data:image/svg+xml"]').count(), 0);
  for (const name of ["GitHub README SVG Card", "Build Story", "Craft Breakdown"]) {
    await tab(name).click();
    await panel(name).getByText("Public profile and embeds unavailable.").waitFor();
    assert.equal(await panel(name).locator("img, svg, code, time").count(), 0);
    assert.doesNotMatch(await panel(name).textContent(), /Orbit|Retried after a change/);
    assert.equal(await sharing.getAttribute("aria-checked"), "false");
  }
  await sharing.press("Space");
  await panel("Craft Breakdown").getByText(/Owner preview/).waitFor();
  assert.equal(await page.getByRole("button").count(), 1);
  assert.equal(await page.locator("input:checked").count(), 1);
}

async function checkClient(browser, origin) {
  const page = await browser.newPage({ permissions: ["clipboard-read", "clipboard-write"] });
  page.setDefaultTimeout(BROWSER_TIMEOUT);
  const responses = [];
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("requestfailed", (request) => errors.push(request.url()));
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(message.text());
  });
  page.on("response", (response) => responses.push(response));
  await page.goto(origin);
  await page.locator("hc-button:visible [part=arrow]").waitFor();
  await page.locator("hc-badge [part=badge]").waitFor();
  await within(BROWSER_TIMEOUT, "Waiting for landing page fonts", () =>
    page.evaluate(() => document.fonts.ready),
  );
  await page.setViewportSize({ width: 375, height: 800 });
  await page.getByText("Windows", { exact: true }).click();
  assert.ok(await page.getByRole("button").isVisible());
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await page.getByText("Homebrew", { exact: true }).click();
  await page.getByRole("button", { name: "Copy command" }).click();
  await page.getByText("Copied!").waitFor();
  const copied = await within(BROWSER_TIMEOUT, "Reading the copied command from Chromium", () =>
    page.evaluate(() => navigator.clipboard.readText()),
  );
  assert.equal(copied, await page.locator("fieldset code:visible").innerText());
  await checkDemos(page);
  for (const response of responses) {
    assert.equal(new URL(response.url()).origin, origin);
    assert.ok(response.ok(), response.url());
  }
  for (const type of ["text/css", "javascript"]) {
    assert.ok(
      responses.some(
        (r) =>
          r.url().startsWith(`${origin}/_next/`) && r.headers()["content-type"]?.includes(type),
      ),
      `missing ${type}`,
    );
  }
  assert.ok(!responses.some((r) => r.headers()["content-type"]?.startsWith("font/")));
  assert.deepEqual(errors, []);
  return copied;
}

async function checkCopiedCommandAfterUpgrade(command) {
  const url = new URL(`${downloads}/${tag}/install-homebrew.sh`);
  assert.equal(command, shellCommand(url));
  // Mirror GitHub's tagged assets locally, preserving the entire requested path.
  const script = await readFile("../../scripts/install-homebrew.sh");
  const assetPath = (version) => new URL(`${downloads}/${version}/install-homebrew.sh`).pathname;
  const assets = new Map([[assetPath(tag), script]]);
  const mirror = createServer((req, res) => {
    if (req.url === "/redirect") {
      res.writeHead(302, { Location: "/complete" }).end();
      return;
    }
    // A complete, executable line arrives before the transfer breaks.
    if (req.url === "/partial") {
      res.writeHead(200, { "Content-Length": 100, Connection: "close" });
      res.end("echo partial-script-ran\n");
      return;
    }
    const bytes = assets.get(req.url);
    res.writeHead(bytes ? 200 : 404).end(bytes);
  });
  try {
    await within(CLOSE_TIMEOUT, "Starting the installer mirror", () => {
      const listening = once(mirror, "listening");
      mirror.listen(0, "127.0.0.1");
      return listening;
    });
    const base = `http://127.0.0.1:${mirror.address().port}`;
    const download = async (path) => {
      const response = await loopback(base + path);
      assert.equal(response.status, 200);
      return response.body;
    };
    // Run the copied command only against harmless loopback fixtures.
    const run = (path) => within(12_000, `Running the installer probe at ${path}`, () =>
      promisify(execFile)("sh", ["-c", command.replace(url.href, base + path)], {
        env: { PATH: "/usr/bin:/bin" },
        timeout: 10_000,
        killSignal: "SIGKILL",
      }),
    );
    await assert.rejects(run("/missing"), { code: 22, stdout: "" });
    await assert.rejects(run("/partial"), { code: 18, stdout: "" });
    assets.set("/complete", 'echo "$1"\n');
    // The loopback URL substitutes for GitHub only on the initial request.
    // curl must refuse a redirect to HTTP before executing the target.
    await assert.rejects(run("/redirect"), { code: 1, stdout: "" });
    assert.equal((await run("/complete")).stdout, `${tag}\n`);

    const before = await download(url.pathname);
    assert.deepEqual(before, script);
    // The web bundle is now offline. Publish a changed installer at a new tag.
    const next = assetPath("v99.0.0");
    assets.set(next, "# newer installer");
    assert.notDeepEqual(await download(next), before);
    assert.deepEqual(await download(url.pathname), before);
  } finally {
    const closed = new Promise((resolve) => mirror.close(resolve));
    mirror.closeAllConnections();
    await within(CLOSE_TIMEOUT, "Closing the installer mirror", () => closed);
  }
}

let phase = "starting standalone Next.js";
const exitWatchdog = setTimeout(() => {
  console.error(`[landing] Node exceeded the harness deadline while ${phase}`, process.getActiveResourcesInfo());
  process.exit(1);
}, 270_000).unref();

function step(label, run) {
  phase = label;
  console.error(`[landing] ${phase}`);
  return run();
}

const copied = await withStandalone(async (port) => {
  phase = "waiting for the Axum fixture";
  const { origin, bundleA, bundleB } = await axumFixture(port);
  const server = await step("launching Chromium", () =>
    chromium.launchServer({ host: "127.0.0.1", timeout: BROWSER_TIMEOUT }),
  );
  try {
    const browser = await chromium.connect(server.wsEndpoint(), { timeout: BROWSER_TIMEOUT });
    return await within(90_000, "Running landing browser checks", async () => {
      await step("checking loopback routes", () => checkRoutes(origin, bundleA, bundleB));
      await step("checking reviewer fixtures and keyboard navigation", () =>
        checkReviewer(browser, origin, bundleA, bundleB),
      );
      await step("checking installer commands", () => checkCommands(browser, origin));
      await step("checking the comparison page", () => checkComparison(browser, origin));
      return step("checking landing hydration and clipboard", () => checkClient(browser, origin));
    });
  } catch (error) {
    throw new Error(`Landing test failed while ${phase}`, { cause: error });
  } finally {
    const pid = server.process().pid;
    try {
      await step(`closing Chromium (pid ${pid})`, () =>
        within(CLOSE_TIMEOUT, `Closing Chromium (pid ${pid})`, () => server.close()),
      );
    } catch (error) {
      console.error(`[landing] ${error.message}. Forcing Chromium to exit.`);
      await within(CLOSE_TIMEOUT, `Reaping Chromium (pid ${pid})`, () => server.kill());
      throw error;
    } finally {
      phase = "stopping standalone Next.js";
      console.error(`[landing] ${phase}`);
    }
  }
});
await step("checking the copied command against the installer mirror", () =>
  checkCopiedCommandAfterUpgrade(copied),
);
clearTimeout(exitWatchdog);
// Leave enough time for idle HTTP clients to release their handles naturally.
setTimeout(() => {
  console.error("[landing] Assertions finished but Node is still active", process.getActiveResourcesInfo());
  process.exit(1);
}, 10_000).unref();
