import assert from "node:assert/strict";
import { createInterface } from "node:readline/promises";
import { chromium } from "playwright";
import { readEmbeds } from "./embeds.mjs";
import { withStandalone } from "./standalone.mjs";

const settingsPath = "/api/owner/visibility";
const hello = "Hello-World";
const lighthouse = "Lighthouse";

function noStore(response) {
  assert.match(response.headers()["cache-control"] ?? "", /\bno-store\b/);
  assert.equal(response.headers()["set-cookie"], undefined);
}

function onlyPublic(body, forbidden) {
  for (const value of forbidden) {
    assert.ok(!body.includes(value), `Unexpected value in public response (${forbidden.indexOf(value)})`);
  }
}

function totals(human_active_sec, struggle_credit_sec, agent_compute_sec) {
  return { human_active_sec, struggle_credit_sec, agent_compute_sec };
}

function project(project_name, ...seconds) {
  return { project_name, ...totals(...seconds) };
}

async function readPublic(page, origin, userId, handle, projects, total, forbidden) {
  const profilePath = `/u/${handle}`;
  const missing = total === null;
  const withheld = [hello, lighthouse].filter((name) => !projects.some((p) => p.project_name === name));
  const expectPublicText = (content) => {
    onlyPublic(content, [...forbidden, ...withheld]);
    for (const { project_name } of projects) assert.ok(content.includes(project_name));
  };

  const html = await page.goto(origin + profilePath);
  assert.equal(html.status(), missing ? 404 : 200);
  noStore(html);
  const source = await html.text();
  expectPublicText(source);
  const serialized = source.match(/<script[^>]*>self\.__next_f\.push[\s\S]*?<\/script>/g);
  assert.ok(serialized?.length, "HTML includes serialized React data");
  expectPublicText(serialized.join("\n"));
  if (!missing) {
    assert.deepEqual(await page.locator("main li").allTextContents(), projects.map(
      (p) => `${p.project_name}${p.human_active_sec} sec`,
    ));
    await page.getByText(`${total.human_active_sec} sec`, { exact: true }).first().waitFor();
  }

  // Fetch the Flight response in Chromium through the same warmed proxy.
  const rsc = await page.evaluate(async (path) => {
    const response = await fetch(path, { headers: { RSC: "1" } });
    return [response.headers.get("content-type"), response.headers.get("cache-control"), await response.text()];
  }, profilePath);
  assert.match(rsc[0], /text\/x-component/);
  assert.match(rsc[1], /\bno-store\b/);
  expectPublicText(rsc[2]);

  const api = await page.request.get(`${origin}/api/public/profiles/${handle}`);
  assert.equal(api.status(), missing ? 404 : 200);
  noStore(api);
  expectPublicText(await api.text());
  assert.deepEqual(await api.json(), missing ? { error: "not_found" } : {
    handle, profile_url: origin + profilePath, projects, totals: total,
    progress: {
      as_of_day_ms: projects.length ? Date.UTC(2026, 10, 30) : null,
      deep_flow_streak_days: 0,
      comfort_zone_growth: null,
    },
  });

  const legacy = await page.request.get(`${origin}/v1/users/${userId}/projects`);
  assert.equal(legacy.status(), 200);
  noStore(legacy);
  expectPublicText(await legacy.text());
  assert.deepEqual(await legacy.json(), { visibility: "public", projects });
}

async function signIn(page, origin, expectedOwner) {
  await page.goto(`${origin}/sign-in`);
  await page.getByRole("link", { name: "Login with Hack Club" }).click();
  await page.getByRole("link", { name: "Profile visibility" }).click();
  await page.getByRole("checkbox", { name: "Publish my profile" }).waitFor();
  const session = await page.request.get(`${origin}/auth/session`);
  assert.equal((await session.json()).user_id, expectedOwner);
  const settings = await page.request.get(origin + settingsPath);
  noStore(settings);
  return await settings.json();
}

async function toggle(page, name) {
  await page.getByRole("checkbox", { name, exact: true }).click();
  await page.getByRole("status").filter({ hasText: "Settings saved." }).waitFor();
}

async function exercise({ origin, owners, project: main, duplicate, forbidden }, synchronize) {
  const browser = await chromium.launch();
  try {
    const owner = await browser.newPage();
    const other = await browser.newPage();
    const reader = await browser.newPage();
    const first = await signIn(owner, origin, owners[0]);
    await synchronize("second-owner");
    const second = await signIn(other, origin, owners[1]);
    for (const settings of [first, second]) {
      assert.match(settings.handle, /^builder-[a-f0-9]{32}$/);
      assert.equal(settings.profile_public, true);
      assert.match(settings.csrf_token, /^[a-f0-9]+$/);
    }
    assert.notEqual(first.handle, second.handle);
    assert.equal(first.projects.length, 6);
    assert.deepEqual(first.projects.filter((p) => p.published).map((p) => p.project_name), [
      "Local lighthouse folder", "Primary local folder", "Secondary local folder",
    ]);
    assert.deepEqual(second.projects.map((p) => p.project_name), ["Second owner folder"]);
    const privateValues = [...forbidden, first.csrf_token, second.csrf_token];
    for (const page of [owner, other]) {
      for (const { name, value } of await page.context().cookies(origin)) {
        if (name === "traction_owner") privateValues.push(value);
      }
    }

    const ownerHtml = await owner.request.get(`${origin}/visibility`);
    noStore(ownerHtml);
    onlyPublic(await ownerHtml.text(), privateValues);
    const noOwner = await reader.request.get(origin + settingsPath);
    assert.equal(noOwner.status(), 401);
    noStore(noOwner);
    await reader.goto(`${origin}/visibility`);
    await reader.waitForURL(`${origin}/sign-in`);

    const denied = (page, path, headers) => page.request.post(origin + path, {
      headers, data: { share_on_profile: false },
    });
    const target = `${settingsPath}/projects/${encodeURIComponent(main)}`;
    for (const [page, headers, status] of [
      [owner, { Origin: origin }, 403],
      [owner, { Origin: "http://untrusted.invalid", "X-CSRF-Token": first.csrf_token }, 403],
      [other, { Origin: origin, "X-CSRF-Token": first.csrf_token }, 403],
      [other, { Origin: origin, "X-CSRF-Token": second.csrf_token }, 404],
      [reader, { Origin: origin }, 401],
    ]) {
      const response = await denied(page, target, headers);
      assert.equal(response.status(), status);
      noStore(response);
    }

    const profileA = (projects, total, page = reader) =>
      readPublic(page, origin, owners[0], first.handle, projects, total, [...privateValues, second.handle]);
    const profileB = (projects, total) =>
      readPublic(reader, origin, owners[1], second.handle, projects, total, [...privateValues, first.handle]);
    const initial = [project(hello, 40, 20, 40), project(hello, 40, 20, 40), project(lighthouse, 40, 20, 40)];
    await profileA(initial, totals(120, 60, 120));
    await profileA(initial, totals(120, 60, 120), other);
    await profileA(initial, totals(120, 60, 120), owner);
    const profileUrl = `${origin}/u/${first.handle}`;
    const cardUrl = `${profileUrl}/card.svg`;
    assert.equal(await owner.getByLabel("Profile card URL").inputValue(), cardUrl);
    assert.equal(await owner.getByRole("link", { name: "Open profile card" }).getAttribute("href"), cardUrl);
    const markdown = await owner.getByLabel("GitHub README badge Markdown").inputValue();
    const links = markdown.match(/^\[!\[[^\]]+\]\(([^)]+)\)\]\(([^)]+)\)$/);
    assert.deepEqual(links?.slice(1), [`${profileUrl}/badge.svg`, profileUrl]);
    await reader.setContent(`<a href="${links[2]}"><img src="${links[1]}" alt="Traction badge"></a>`);
    await reader.locator("img").evaluate((img) => img.decode());
    await reader.getByRole("link", { name: "Traction badge" }).click();
    await reader.waitForURL(profileUrl);
    await reader.goto(cardUrl);
    await reader.getByText("View public profile", { exact: true }).click();
    await reader.waitForURL(profileUrl);
    await owner.goto(`${origin}/visibility`);
    await profileB([project(hello, 70, 35, 40)], totals(70, 35, 40));

    // Browser routing headers cannot choose the Axum origin used by SSR.
    const spoof = {
      Host: "untrusted.invalid",
      Forwarded: "host=untrusted.invalid;proto=https",
      "X-Forwarded-Host": "untrusted.invalid",
      "X-Forwarded-Port": "1",
    };
    const spoofed = await reader.request.get(profileUrl, { headers: spoof });
    assert.equal(spoofed.status(), 200);
    assert.ok((await spoofed.text()).includes(hello));
    assert.ok(!(await spoofed.text()).includes("untrusted.invalid"));
    const embedPrivate = [...privateValues, second.handle, "untrusted.invalid", "anomaly", "verification_loop"];
    const conditional = { "If-None-Match": "*", "If-Modified-Since": "Thu, 01 Jan 2099 00:00:00 GMT" };
    await readEmbeds(reader, profileUrl, {
      total: 120, projects: [hello, lighthouse], forbidden: embedPrivate, headers: spoof,
    });

    const afterHide = [project(hello, 60, 30, 40), project(lighthouse, 60, 30, 40)];
    await toggle(owner, "Share Secondary local folder");
    await profileA(afterHide, totals(120, 60, 80));

    const merge = await owner.request.post(`${origin}/api/owner/projects/merge`, {
      headers: { Origin: origin, "X-CSRF-Token": first.csrf_token },
      data: { from_id: duplicate, to_id: main },
    });
    assert.equal(merge.status(), 201);
    const stable = [project(lighthouse, 70, 35, 40)];
    await profileA(stable, totals(70, 35, 40));
    await readEmbeds(reader, profileUrl, {
      total: 70, projects: [lighthouse], forbidden: [...embedPrivate, hello], headers: conditional,
    });
    await owner.reload();
    await toggle(owner, "Share Secondary local folder");
    const merged = [project(hello, 80, 40, 80), project(lighthouse, 40, 20, 40)];
    await profileA(merged, totals(120, 60, 120));

    await toggle(owner, "Publish my profile");
    await profileA([], null);
    for (const page of [reader, owner]) {
      await readEmbeds(page, profileUrl, {
        total: null, forbidden: [...embedPrivate, first.handle, hello, lighthouse], headers: conditional,
      });
    }
    assert.equal(await owner.getByRole("link", { name: "View public profile" }).count(), 0);
    const ownerHistory = await owner.request.get(`${origin}/api/owner/projects`);
    noStore(ownerHistory);
    const { projects: history } = await ownerHistory.json();
    assert.equal(history.length, 5);
    assert.ok(history.some((p) => p.project_name === "Private local folder" && p.human_active_sec > 0));
    assert.ok(history.some((p) => p.project_name === "Primary local folder" && p.human_active_sec > 0));
    await profileB([project(hello, 70, 35, 40)], totals(70, 35, 40));
    await synchronize("profile-opted-out");

    await toggle(owner, "Publish my profile");
    await profileA(merged, totals(120, 60, 120));
    await synchronize("visibility-expired");
    await profileA(stable, totals(70, 35, 40));
    await profileB([], totals(0, 0, 0));
    await readEmbeds(reader, profileUrl, {
      total: 70, projects: [lighthouse], forbidden: [...embedPrivate, hello], headers: conditional,
    });
    await synchronize("visibility-restored");
    await profileA(merged, totals(120, 60, 120));
    await profileB([project(hello, 70, 35, 40)], totals(70, 35, 40));
    await synchronize("repo-private");
    await profileA(stable, totals(70, 35, 40));
    await profileB([], totals(0, 0, 0));
    await readEmbeds(reader, profileUrl, {
      total: 70, projects: [lighthouse], forbidden: [...embedPrivate, hello], headers: conditional,
    });
    await owner.reload();
    assert.match(await owner.getByText("Owner-only until linked to a checked public repo").first().textContent(), /Owner-only/);
  } finally {
    await browser.close();
  }
}

await withStandalone(async (webPort) => {
  console.log(webPort);
  const input = createInterface({ input: process.stdin, signal: AbortSignal.timeout(120_000) });
  try {
    const lines = input[Symbol.asyncIterator]();
    const next = async () => {
      const line = await lines.next();
      assert.ok(!line.done, "Axum browser fixture stopped");
      return line.value;
    };
    const settings = JSON.parse(await next());
    await exercise(settings, async (step) => {
      console.log(step);
      assert.equal(await next(), "ready");
    });
  } finally {
    input.close();
  }
}, process.argv[2]);
