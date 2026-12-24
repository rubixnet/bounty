import assert from "node:assert/strict";
import { createInterface } from "node:readline/promises";
import { chromium } from "playwright";
import { readEmbeds } from "./embeds.mjs";
import { withStandalone } from "./standalone.mjs";
import { identityThemes } from "./workbench.test.mjs";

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

function progress(as_of_day_ms, deep_flow_streak_days, comfort_zone_growth = null) {
  return { as_of_day_ms, deep_flow_streak_days, comfort_zone_growth };
}

async function checkProgress(browser, owner, origin, day, synchronize) {
  const { hidden } = await synchronize("progress-history");
  const settings = await (await owner.request.get(origin + "/api/owner/visibility")).json();
  const profilePath = `/u/${settings.handle}`;
  const profileApi = `/api/public/profiles/${settings.handle}`;
  const ownerSsr = await browser.newPage({
    javaScriptEnabled: false,
    storageState: await owner.context().storageState(),
  });
  const reader = await browser.newPage({ javaScriptEnabled: false });
  const earlier = (days) => day - days * 86_400_000;
  const firstDays = progress(earlier(3), 0);
  const returned = progress(day, 1, { baseline_per_mille: 333, observation_per_mille: 395 });
  const withHidden = progress(day, 2, { baseline_per_mille: 333, observation_per_mille: 566 });

  async function read(page, path, apiPath, expected, streak, growth) {
    const html = await page.goto(origin + path);
    assert.equal(html.status(), 200);
    noStore(html);
    const flow = page.getByRole("region", { name: "Deep-flow streak" });
    const comfort = page.getByRole("region", { name: "Comfort-zone growth" });
    assert.ok(await flow.getByText(streak, { exact: true }).isVisible());
    assert.ok(await comfort.getByText(growth, { exact: true }).isVisible());
    assert.equal(await page.locator("time[datetime]").last().getAttribute("datetime"),
      new Date(expected.as_of_day_ms).toISOString().slice(0, 10));
    const api = await page.request.get(origin + apiPath);
    noStore(api);
    assert.deepEqual((await api.json()).progress, expected);
    return html.text();
  }

  await read(reader, profilePath, profileApi, firstDays, "No recorded streak.", "Insufficient evidence.");
  await synchronize("progress-gap");
  await read(reader, profilePath, profileApi, firstDays, "No recorded streak.", "Insufficient evidence.");
  await synchronize("progress-overlap");
  await read(reader, profilePath, profileApi, firstDays, "No recorded streak.", "Insufficient evidence.");
  await read(ownerSsr, "/dashboard", dashboardPath, progress(earlier(1), 1), "1 day", "Insufficient evidence.");

  await synchronize("progress-return");
  await owner.getByRole("region", { name: "Comfort-zone growth" })
    .getByText("+23.3 percentage points", { exact: true }).waitFor();
  const publicRead = () => read(reader, profilePath, profileApi, returned, "1 day", "+6.2 percentage points");
  const ownerRead = () => read(ownerSsr, "/dashboard", dashboardPath, withHidden, "2 days", "+23.3 percentage points");
  const beforeSharing = await publicRead();
  await identityThemes(browser, origin, profilePath);
  await ownerRead();
  const ownerRegions = await ownerSsr.locator("section[aria-labelledby='deep-flow'], section[aria-labelledby='comfort-growth']").allTextContents();
  await ownerRead();
  assert.deepEqual(await ownerSsr.locator("section[aria-labelledby='deep-flow'], section[aria-labelledby='comfort-growth']").allTextContents(),
    ownerRegions);

  await synchronize("progress-publish");
  await read(reader, profilePath, profileApi, withHidden, "2 days", "+23.3 percentage points");
  const publishedFlight = await reader.request.get(origin + profilePath, { headers: { RSC: "1" } });
  assert.ok((await publishedFlight.text()).includes("+23.3 percentage points"));

  const withdrawn = await owner.request.post(`${origin}/api/owner/visibility/projects/${encodeURIComponent(hidden)}`, {
    headers: { Origin: origin, "X-CSRF-Token": settings.csrf_token },
    data: { share_on_profile: false },
  });
  assert.equal(withdrawn.status(), 204);
  const afterWithdrawal = await publicRead();
  const flight = await reader.request.get(origin + profilePath, { headers: { RSC: "1" } });
  noStore(flight);
  assert.match(flight.headers()["content-type"], /^text\/x-component/);
  for (const content of [beforeSharing, afterWithdrawal, await flight.text()]) {
    assert.ok(content.includes("+6.2 percentage points"));
    excludes(content, ["+23.3 percentage points", "Extra-progress", "Private progress folder", hidden]);
  }
  await ownerRead();
}

async function exercise({ origin, owner, day }, synchronize) {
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
    const firstRun = noJs.getByRole("region", { name: "Log your first hour." });
    assert.equal(await firstRun.getByRole("link").getAttribute("href"), "/#install");
    assert.deepEqual(await firstRun.locator("li strong").allTextContents(), ["Install", "Pair", "Start coding"]);
    const recovery = "Still waiting? Run traction doctor and check Pairing and last sync.";
    assert.ok(await firstRun.getByText(recovery, { exact: true }).isVisible());
    assert.equal(await firstRun.locator("code").last().evaluate((code) => getComputedStyle(code).userSelect), "all");
    await noJs.getByRole("region", { name: "Weekly debugging activity" }).waitFor();
    assert.ok(await noJs.getByText("No synced Human Active Time yet.").isVisible());
    assert.ok(await noJs.getByText("Insufficient evidence.").isVisible());
    assert.ok(await noJs.getByText("Projects appear here as your devices sync.").isVisible());
    await signIn(page, origin);
    await page.getByRole("status").getByText("Live", { exact: true }).waitFor();
    await identityThemes(browser, origin, "/dashboard", await ownerContext.storageState());
    await page.getByRole("region", { name: "Log your first hour." }).getByRole("link").focus();

    // Exercise the two exact UI boundaries in an isolated page. Axum still
    // authenticates the read and the real upload below drives the SSE refresh.
    const boundary = await browser.newPage({ storageState: await ownerContext.storageState() });
    let humanSeconds = 0;
    await boundary.route(origin + dashboardPath, async (route) => {
      const response = await route.fetch();
      assert.equal(response.status(), 200);
      const data = await response.json();
      await route.fulfill({ response, json: { ...data, totals: totals(humanSeconds, 0, 40) } });
    });
    await boundary.goto(origin + "/dashboard");
    await renderedTotals(boundary, ["0s", "0s", "40s"]);
    const boundaryHelp = boundary.getByRole("region", { name: "Log your first hour." });
    assert.ok(await boundaryHelp.getByText("No hands-on hours synced yet.", { exact: true }).isVisible());
    assert.ok(await boundaryHelp.getByText(recovery, { exact: true }).isVisible());
    await boundaryHelp.getByRole("link").focus();
    humanSeconds = 1;

    const { token } = await synchronize("first-device");
    await renderedTotals(boundary, ["1s", "0s", "40s"]);
    assert.equal(await boundaryHelp.count(), 0);
    assert.equal(await boundary.evaluate(() => document.activeElement.id), "logged-hours");
    await boundary.context().close();
    await renderedTotals(page, ["1m 10s", "35s", "40s"]);
    assert.equal(await page.getByRole("region", { name: "Log your first hour." }).count(), 0);
    assert.equal(await page.evaluate(() => document.activeElement.id), "logged-hours");
    assert.equal(await page.locator("#pip-note").textContent(), "Synced work");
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
    assert.deepEqual(await page.getByRole("region", { name: "Projects" }).locator("li dl:first-of-type dd").allTextContents(),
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
    const projects = await readDashboard(recovering, origin, {}, totals(190, 95, 120));
    assert.deepEqual(projects.map(({ craft, ...project }) => project), merged.projects);
    assert.ok(projects.every(({ craft }) => craft.verification_loop_minute_start_ms === null));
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
    const profileUrl = `${origin}/u/${handle}`;
    const profileApi = `${origin}/api/public/profiles/${handle}`;
    const publicApi = await anonymous.request.get(profileApi);
    noStore(publicApi);
    const publicControl = {
      handle,
      profile_url: profileUrl,
      projects: [{ project_name: "Dashboard-public", ...totals(140, 70, 80) }],
      totals: totals(140, 70, 80),
      progress: progress(day, 0),
    };
    assert.deepEqual(await publicApi.json(), publicControl);
    const embedExpected = {
      total: 140, projects: ["Dashboard-public"],
      forbidden: [...credentials, "Hidden local draft", "Open playground", "Debugging-public",
        "Retried after a change", "verification_loop", "timeline_marks", "verdict"],
    };
    const embedsBefore = await readEmbeds(anonymous, profileUrl, embedExpected);
    const { minute } = await synchronize("craft");

    const crafted = await noJs.goto(`${origin}/dashboard`);
    assert.equal(crafted.status(), 200);
    noStore(crafted);
    const hidden = noJs.getByRole("listitem").filter({ hasText: "Hidden local draft" });
    await hidden.getByRole("heading", { name: "Craft Breakdown" }).waitFor();
    await hidden.getByRole("heading", { name: "Build Stories" }).waitFor();
    assert.deepEqual(await hidden.locator("dl:first-of-type dd").allTextContents(), ["2m 16s", "1m 15s", "1m 25s"]);
    assert.deepEqual(await hidden.locator("dl:last-of-type dd").allTextContents(), ["1", "1"]);
    const weekly = noJs.getByRole("region", { name: "Weekly debugging activity" });
    await weekly.getByText("1 min with a verification loop", { exact: true }).waitFor();
    await weekly.getByText("1 min with rework", { exact: true }).waitFor();
    assert.ok(await hidden.getByText("Retried after a change", { exact: true }).isVisible());
    assert.equal(await hidden.locator("time").getAttribute("datetime"), new Date(minute).toISOString());
    assert.ok(await hidden.getByText(/tool failure, a file change/).isVisible());
    assert.ok(await hidden.getByText(/retry outcome are unknown/).isVisible());
    assert.ok(await hidden.getByText(/limited or missing presence telemetry/).isVisible());
    assert.ok(await hidden.getByText(/older Ruleset leaves file-change counts unavailable/).isVisible());
    const open = noJs.getByRole("listitem").filter({ hasText: "Open playground" });
    assert.ok(await open.getByText("No verification-loop evidence in this window.").isVisible());
    assert.ok(await open.getByText(/Unsigned Timeline Marks are excluded/).isVisible());
    const firstRead = await recovering.request.get(origin + dashboardPath);
    const nextRead = await recovering.request.get(origin + dashboardPath);
    const snapshot = await firstRead.json();
    assert.deepEqual(await nextRead.json(), snapshot);
    assert.deepEqual(snapshot.projects.find((p) => p.project_name === "Hidden local draft").craft, {
      verification_loop_minute_start_ms: minute,
      verification_loop_minutes: 1,
      rework_signal_minutes: 1,
      limited_presence: true,
      change_counts_unavailable: true,
    });
    assert.deepEqual(snapshot.projects.find((p) => p.project_name === "Open playground").craft, {
      verification_loop_minute_start_ms: null,
      verification_loop_minutes: 0,
      rework_signal_minutes: 0,
      limited_presence: false,
      change_counts_unavailable: true,
    });
    assert.deepEqual(await (await anonymous.request.get(profileApi)).json(), publicControl);
    assert.deepEqual(await readEmbeds(anonymous, profileUrl, {
      ...embedExpected, forbidden: [...embedExpected.forbidden, String(minute)],
    }), embedsBefore);
    // The same authenticated browser sees only the public projection here.
    for (const headers of [{}, { RSC: "1" }]) {
      const response = await recovering.request.get(`${origin}/u/${handle}`, { headers });
      assert.equal(response.status(), 200);
      noStore(response);
      const content = await response.text();
      assert.ok(content.includes("Dashboard-public"));
      excludes(content, [
        ...credentials, "Hidden local draft", "Open playground", "Retried after a change",
        "verification_loop_minute_start_ms", String(minute), '"human_active_sec":190',
      ]);
    }

    await synchronize("publish-craft-project");
    const sharedApi = await anonymous.request.get(profileApi);
    noStore(sharedApi);
    const shared = await sharedApi.json();
    const sharedStory = shared.projects.find((p) => p.project_name === "Debugging-public");
    assert.equal(sharedStory.verification_loop_minute_start_ms, minute);
    assert.equal(sharedStory.craft, undefined);
    const sharedPage = await anonymous.goto(`${origin}/u/${handle}`);
    assert.equal(sharedPage.status(), 200);
    noStore(sharedPage);
    await anonymous.getByText("Retried after a change", { exact: true }).waitFor();
    const legacy = await anonymous.request.get(`${origin}/v1/users/${owner}/projects`);
    assert.ok((await legacy.json()).projects.every((p) => p.verification_loop_minute_start_ms === undefined));
    await checkProgress(browser, other, origin, day, synchronize);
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
