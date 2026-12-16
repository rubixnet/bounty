import assert from "node:assert/strict";
import { once } from "node:events";
import { execFile } from "node:child_process";
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { createInterface } from "node:readline/promises";
import { promisify } from "node:util";
import { chromium } from "playwright";
import { withStandalone } from "./standalone.mjs";

const [, , tag] = process.argv;
const downloads = "https://github.com/rubixnet/bounty/releases/download";
const shellCommand = (url) =>
  `(installer=$(curl -qfsSL --proto-redir '=https' ${url}) && sh -c "$installer" sh ${tag})`;

async function axumFixture(port) {
  // Reserve stdout for the bound port. Rust replies with the Axum fixture.
  const input = createInterface({ input: process.stdin });
  console.log(port);
  try {
    return JSON.parse(await input.question("", { signal: AbortSignal.timeout(30_000) }));
  } finally {
    input.close();
  }
}

async function checkRoutes(browser, origin, bundleA, bundleB) {
  const url = (path) => origin + path;
  const license = await fetch(url("/legal/LICENSE"));
  assert.equal(license.status, 200);
  assert.match(await license.text(), /GNU AFFERO GENERAL PUBLIC LICENSE/);
  const notices = await fetch(url("/legal/NOTICE"));
  assert.equal(notices.status, 200);
  assert.match(await notices.text(), /The Hack Foundation/);
  const inventory = await fetch(url("/legal/web-dependencies.json"));
  assert.equal(inventory.status, 200);
  const { revision, dependencies } = await inventory.json();
  assert.match(revision, /^[a-f0-9]{40}$/);
  const reviewed = JSON.parse(await readFile(new URL("../../../docs/notices/web-sources.json", import.meta.url)));
  for (const [name, upstream] of Object.entries(reviewed)) {
    assert.ok(dependencies[name]?.integrity);
    assert.equal(dependencies[name].source, upstream.source);
  }
  const landing = await fetch(url("/"));
  assert.ok((await landing.text()).includes(
    `href="${downloads}/${tag}/traction-source-${revision}.tar.gz"`,
  ));
  assert.equal((await fetch(url("/_next/image?url=%2Frobots.txt&w=640&q=75"))).status, 404);
  const robots = await fetch(url("/robots.txt"));
  assert.equal(robots.status, 200);
  assert.match(await robots.text(), /Disallow: \/review\//);
  for (const path of ["/api/miss", "/auth/miss", "/v1/miss", "/review/miss"]) {
    const response = await fetch(url(path));
    assert.equal(response.status, 404);
    assert.equal(await response.text(), "", path);
  }
  const review = await fetch(url("/review"));
  assert.equal(review.url, url("/review/"));
  assert.match(await review.text(), /\/review\/app.js/);
  if (process.env.TRACTION_REQUIRE_DB === "1") {
    assert.ok(bundleA && bundleB, "PostgreSQL checks require both walkthrough submissions");
  }
  for (const bundle of [bundleA ?? "unknown", bundleB ?? "unknown"]) {
    const submission = `/review/submissions/${bundle}`;
    assert.equal((await fetch(url(submission))).status, 401);
    assert.equal((await fetch(url(`/v1${submission}/view`))).status, 401);
  }
  assert.equal((await fetch(url("/v1/review/me"))).status, 401);
  if (bundleA && bundleB) {
    const session = await browser.newContext({ baseURL: origin });
    try {
      await checkReviewPins(session, bundleA, bundleB);
    } finally {
      await session.close();
    }
  }
  assert.equal((await fetch(url("/"), { method: "POST" })).status, 405);
  assert.equal((await fetch(url("/"), { method: "HEAD" })).status, 200);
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
  const { report, timeline_available, extent } = await data.json();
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
  const login = await session.request.get("/auth/review", { maxRedirects: 0 });
  assert.equal(login.status(), 302);
  assert.equal(login.headers().location, "/review/");
  const me = await session.request.get("/v1/review/me");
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
    await page.close();
  }
}

async function checkComparison(browser, origin) {
  const page = await browser.newPage({
    javaScriptEnabled: false,
    viewport: { width: 360, height: 800 },
  });
  try {
    await page.goto(origin);
    const [response] = await Promise.all([
      page.waitForResponse(`${origin}/comparison`),
      page.getByRole("link", { name: "Compare trackers" }).click(),
    ]);
    assert.equal(response.status(), 200);
    assert.match(response.headers()["content-type"], /^text\/html/);
    assert.match(await response.text(), /<h1[^>]*>Compare time trackers<\/h1>/);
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
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  } finally {
    await page.close();
  }
}

async function checkClient(browser, origin) {
  const page = await browser.newPage({ permissions: ["clipboard-read", "clipboard-write"] });
  const responses = [];
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("response", (response) => responses.push(response));
  await page.goto(origin);
  await page.locator("hc-button:visible [part=arrow]").waitFor();
  await page.locator("hc-badge [part=badge]").waitFor();
  await page.evaluate(() => document.fonts.ready);
  await page.setViewportSize({ width: 375, height: 800 });
  await page.getByText("Windows", { exact: true }).click();
  assert.ok(await page.getByRole("button").isVisible());
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await page.getByText("Homebrew", { exact: true }).click();
  await page.getByRole("button", { name: "Copy command" }).click();
  await page.getByText("Copied!").waitFor();
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  assert.equal(copied, await page.locator("fieldset code:visible").innerText());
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
  mirror.listen(0, "127.0.0.1");
  await once(mirror, "listening");
  const base = `http://127.0.0.1:${mirror.address().port}`;
  const download = async (path) => {
    const response = await fetch(base + path);
    assert.equal(response.status, 200);
    return Buffer.from(await response.arrayBuffer());
  };
  try {
    // Run the copied command only against harmless loopback fixtures.
    const run = (path) => promisify(execFile)("sh", ["-c", command.replace(url.href, base + path)], {
      env: { PATH: "/usr/bin:/bin" },
      timeout: 10_000,
    });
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
    mirror.close();
  }
}

const copied = await withStandalone(async (port) => {
  const { origin, bundleA, bundleB } = await axumFixture(port);
  const browser = await chromium.launch();
  try {
    await checkRoutes(browser, origin, bundleA, bundleB);
    await checkCommands(browser, origin);
    await checkComparison(browser, origin);
    return await checkClient(browser, origin);
  } finally {
    await browser.close();
  }
});
await checkCopiedCommandAfterUpgrade(copied);
