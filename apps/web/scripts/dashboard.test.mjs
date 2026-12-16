import assert from "node:assert/strict";
import { createInterface } from "node:readline/promises";
import { chromium } from "playwright";
import { withStandalone } from "./standalone.mjs";

const dashboardPath = "/api/owner/dashboard";
const livePath = "/api/owner/live";
const fabricatedReference = "9".repeat(64);

function totals(human_active_sec, struggle_credit_sec, agent_compute_sec) {
  return { human_active_sec, struggle_credit_sec, agent_compute_sec };
}

function noStore(response) {
  assert.equal(response.headers()["cache-control"], "no-store");
  assert.equal(response.headers()["set-cookie"], undefined);
}

function excludes(body, needles) {
  for (const [index, needle] of needles.entries()) {
    assert.ok(!body.includes(needle), `Unexpected value in response (${index})`);
  }
}

async function signIn(page, origin) {
  await page.goto(`${origin}/sign-in`);
  await page.getByRole("link", { name: "Login with Hack Club" }).click();
  await page.waitForURL(`${origin}/dashboard`);
  await page.getByRole("heading", { name: "Logged Hours" }).waitFor();
}

async function renderedTotals(page, seconds) {
  const region = page.getByRole("region", { name: "Logged Hours" });
  await region.getByText(seconds[0], { exact: true }).first().waitFor();
  for (const label of ["Human Active Time", "Credited Time", "Agent Compute Time"]) {
    assert.ok(await region.getByText(label, { exact: true }).isVisible());
  }
  assert.deepEqual(await region.locator("dd").allTextContents(), seconds);
}

async function readDashboard(page, origin, options, expected) {
  const response = await page.request.get(origin + dashboardPath, options);
  assert.equal(response.status(), 200);
  noStore(response);
  const data = await response.json();
  assert.deepEqual(data.totals, expected);
  return data.projects;
}

async function exercise({ origin, owner }, synchronize) {
  const browser = await chromium.launch();
  try {
    const noJs = await browser.newPage({ javaScriptEnabled: false });
    const ownerContext = await browser.newContext();
    const page = await ownerContext.newPage();
    const other = await browser.newPage();
    const anonymous = await browser.newPage();
    for (const reader of [noJs, page, other, anonymous]) reader.setDefaultTimeout(12_000);

    for (const headers of [{}, { RSC: "1" }]) {
      const denied = await anonymous.request.get(`${origin}/dashboard`, { headers, maxRedirects: 0 });
      assert.equal(denied.status(), 303);
      assert.equal(denied.headers().location, "/sign-in");
      noStore(denied);
    }
    const wrongMethod = await anonymous.request.post(`${origin}/dashboard`);
    assert.equal(wrongMethod.status(), 405);
    noStore(wrongMethod);

    await signIn(noJs, origin);
    await renderedTotals(noJs, ["0s", "0s", "0s"]);
    assert.ok(await noJs.getByText("No synced work yet.").isVisible());
    assert.ok(await noJs.getByText("Projects appear here as your devices sync.").isVisible());
    await signIn(page, origin);
    await page.getByRole("status").getByText("Live", { exact: true }).waitFor();

    const { token } = await synchronize("first-device");
    await renderedTotals(page, ["1m 10s", "35s", "40s"]);
    await page.getByRole("heading", { name: "Open playground" }).waitFor();

    await synchronize("second-owner");
    let otherRefreshes = 0;
    await other.route(origin + livePath, (route) => {
      return route.continue({ url: `${origin}${livePath}?user_id=${owner}` });
    });
    other.on("request", (request) => {
      if (request.url() === origin + dashboardPath) otherRefreshes++;
    });
    await signIn(other, origin);
    await other.getByRole("status").getByText("Live", { exact: true }).waitFor();
    const initialOtherRefreshes = otherRefreshes;
    assert.ok(initialOtherRefreshes > 0);
    const forged = await other.request.get(`${origin}${dashboardPath}?user_id=${owner}`);
    noStore(forged);
    assert.deepEqual((await forged.json()).totals, totals(0, 0, 0));

    for (const path of [dashboardPath, livePath]) {
      const bearerOnly = await anonymous.request.get(origin + path, {
        headers: { Authorization: `Bearer ${token}` },
      });
      assert.equal(bearerOnly.status(), 401);
      noStore(bearerOnly);
      const foreign = await page.request.get(origin + path, {
        headers: { Origin: "https://elsewhere.invalid" },
      });
      assert.equal(foreign.status(), 403);
      noStore(foreign);
      const sibling = await page.request.get(origin + path, {
        headers: { "Sec-Fetch-Site": "same-site" },
      });
      assert.equal(sibling.status(), 403);
      noStore(sibling);
    }
    assert.equal((await page.request.get(`${origin}/v1/live`)).status(), 401);
    const renderRefusal = await page.request.post(`${origin}/api/internal/web/dashboard`, {
      headers: { "X-Traction-Dashboard-Render": fabricatedReference },
    });
    assert.equal(renderRefusal.status(), 404);
    noStore(renderRefusal);

    await synchronize("overlap");
    await renderedTotals(page, ["2m", "1m", "1m 20s"]);
    await page.getByRole("heading", { name: "Hidden local draft" }).waitFor();
    assert.deepEqual(await page.getByRole("region", { name: "Projects" }).locator("li dd").allTextContents(),
      ["1m", "30s", "40s", "1m", "30s", "40s"]);
    await renderedTotals(other, ["0s", "0s", "0s"]);
    assert.equal(await other.getByRole("region", { name: "Projects" }).getByRole("listitem").count(), 0);

    // Keep the rendered page while its new stream is disconnected. The first
    // notification after the gap must update the stale HTML without a reload.
    const recovering = await ownerContext.newPage();
    recovering.setDefaultTimeout(12_000);
    const gate = Promise.withResolvers();
    await recovering.route(origin + livePath, async (route) => {
      await gate.promise;
      await route.continue();
    });
    const connecting = recovering.waitForRequest(origin + livePath);
    await recovering.goto(`${origin}/dashboard`);
    await connecting;
    await renderedTotals(recovering, ["2m", "1m", "1m 20s"]);
    await page.close();
    const merged = await synchronize("missed");
    const reconnect = recovering.waitForResponse(origin + livePath);
    gate.resolve();
    const stream = await reconnect;
    assert.equal(stream.status(), 200);
    assert.match(stream.headers()["content-type"], /^text\/event-stream/);
    noStore(stream);
    await renderedTotals(recovering, ["3m 10s", "1m 35s", "2m"]);
    assert.deepEqual(await readDashboard(recovering, origin, {}, totals(190, 95, 120)), merged.projects);
    assert.equal(otherRefreshes, initialOtherRefreshes);

    const cookies = (await recovering.context().cookies(origin)).filter(({ name }) => name === "traction_owner");
    assert.equal(cookies.length, 1);
    assert.equal(cookies[0].httpOnly, true);
    assert.equal(cookies[0].sameSite, "Lax");
    const session = await recovering.request.get(`${origin}/auth/session`);
    const { csrf_token } = await session.json();
    const credentials = [cookies[0].value, csrf_token, token, merged.hiddenToken, "x-traction-dashboard-render"];

    const ssr = await noJs.goto(`${origin}/dashboard`);
    assert.equal(ssr.status(), 200);
    noStore(ssr);
    excludes(await ssr.text(), [...credentials, "/home/u/", "fixture_os_username"]);
    await renderedTotals(noJs, ["3m 10s", "1m 35s", "2m"]);
    await noJs.getByRole("heading", { name: "Hidden local draft" }).waitFor();

    const spoof = {
      Host: "elsewhere.invalid",
      Forwarded: "host=elsewhere.invalid;proto=https",
      "X-Forwarded-Host": "elsewhere.invalid",
      "X-Forwarded-Port": "1",
      "X-Traction-Dashboard-Render": fabricatedReference,
      "If-None-Match": "*",
      Authorization: `Bearer ${token}`,
      "X-CSRF-Token": csrf_token,
    };
    for (const headers of [spoof, { ...spoof, RSC: "1" }]) {
      const response = await recovering.request.get(`${origin}/dashboard?user_id=spoofed`, { headers });
      assert.equal(response.status(), 200);
      noStore(response);
      if (headers.RSC) assert.match(response.headers()["content-type"], /^text\/x-component/);
      const content = await response.text();
      assert.ok(content.includes("Hidden local draft"));
      excludes(content, [...credentials, "elsewhere.invalid", fabricatedReference]);
    }

    const visibility = await recovering.request.get(`${origin}/api/owner/visibility`);
    const { handle } = await visibility.json();
    const publicApi = await anonymous.request.get(`${origin}/api/public/profiles/${handle}`);
    noStore(publicApi);
    assert.deepEqual(await publicApi.json(), {
      handle,
      projects: [{ project_name: "Dashboard-public", ...totals(140, 70, 80) }],
      totals: totals(140, 70, 80),
    });
    // The same authenticated browser sees only the public projection here.
    for (const headers of [{}, { RSC: "1" }]) {
      const response = await recovering.request.get(`${origin}/u/${handle}`, { headers });
      assert.equal(response.status(), 200);
      noStore(response);
      const content = await response.text();
      assert.ok(content.includes("Dashboard-public"));
      excludes(content, [...credentials, "Hidden local draft", "Open playground", '"human_active_sec":190']);
    }
  } finally {
    await browser.close();
  }
}

await withStandalone(async (webPort) => {
  console.log(webPort);
  const input = createInterface({ input: process.stdin, signal: AbortSignal.timeout(90_000) });
  try {
    const lines = input[Symbol.asyncIterator]();
    const read = async () => {
      const { value, done } = await lines.next();
      assert.ok(!done, "Axum test fixture stopped");
      return JSON.parse(value);
    };
    await exercise(await read(), async (step) => {
      console.log(step);
      return read();
    });
  } finally {
    input.close();
  }
}, process.argv[2]);
