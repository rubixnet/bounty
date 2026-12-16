import assert from "node:assert/strict";
import { createInterface } from "node:readline/promises";
import { chromium } from "playwright";
import { withStandalone } from "./standalone.mjs";

await withStandalone(async (webPort) => {
  // Rust configures the real Axum proxy and seeds its disposable database.
  console.log(webPort);
  const input = createInterface({ input: process.stdin, signal: AbortSignal.timeout(60_000) });
  for await (const line of input) {
    await exerciseForms(JSON.parse(line));
    return;
  }
  throw new Error("Axum test fixture did not start");
}, process.argv[2]);

async function exerciseForms({ origin, repo, project, draft, forbidden }) {
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage();
    const callbacks = [];
    const apiReplies = [];
    page.on("response", (response) => {
      const url = new URL(response.url());
      if (url.origin === origin && url.pathname === "/auth/github/callback") {
        callbacks.push(response);
      }
    });
    await page.route((url) => url.origin === origin &&
      url.pathname.startsWith("/api/owner/") && url.pathname !== "/api/owner/live", async (route) => {
      const response = await route.fetch();
      apiReplies.push(JSON.stringify(response.headers()) + await response.text());
      await route.fulfill({ response });
    });

    await page.goto(`${origin}/connections`);
    await page.waitForURL(`${origin}/sign-in`);
    await page.getByRole("link", { name: "Login with Hack Club" }).click();
    await page.getByRole("link", { name: "Project connections" }).click();
    const local = page.getByRole("article").filter({ has: page.getByRole("heading", { name: "Local draft" }) });
    await local.getByText("Unlinked").waitFor();
    await local.getByText(/Logged Human Active Time/).waitFor();
    assert.equal(await page.getByText("Other account folder").count(), 0);

    async function link(name, message) {
      await local.getByLabel("GitHub repository").fill(name);
      await local.getByRole("button", { name: "Link with GitHub", exact: true }).click();
      await page.getByRole("status").filter({ hasText: message }).waitFor();
    }

    // Simulate the user's denial at GitHub. Traction still gets a real
    // cross-origin navigation through its callback with the issued state.
    const authorize = "**/login/oauth/authorize?*";
    await page.route(authorize, async (route) => {
      const params = new URL(route.request().url()).searchParams;
      const callback = new URL(params.get("redirect_uri"));
      callback.search = new URLSearchParams({ error: "access_denied", state: params.get("state") });
      await route.fulfill({ status: 302, headers: { location: callback.href } });
    });
    await link(repo, "GitHub authorization cancelled");
    await local.getByText("Unlinked").waitFor();
    await page.unroute(authorize);

    await link("octocat/nonexistent", "Check the repository name");
    await local.getByText("Unlinked").waitFor();
    await link(repo, "GitHub repository linked");
    await local.getByText(repo).waitFor();
    await local.getByText(/Public at last check/).waitFor();

    await page.getByLabel("Merge this duplicate").selectOption(draft);
    await page.getByLabel("Into this Project").selectOption(project);
    await page.getByRole("button", { name: "Merge Projects" }).click();
    await page.getByRole("status").filter({ hasText: "Projects merged" }).waitFor();
    await page.getByRole("heading", { name: "Main folder" }).waitFor();
    assert.equal(await local.count(), 0);
    await page.getByText(repo).waitFor();
    // Raw time was 140s across two devices. Each of the two overlapping
    // minutes counts at most 60s under the existing merge rule.
    await page.getByText("Logged Human Active Time · 2m 0s").waitFor();

    const list = await page.request.get(`${origin}/api/owner/projects`);
    const { csrf_token } = await list.json();
    const repeat = await page.request.post(`${origin}/api/owner/projects/merge`, {
      headers: { Origin: origin, "X-CSRF-Token": csrf_token },
      data: { from_id: draft, to_id: project },
    });
    assert.equal(repeat.status(), 409);
    assert.equal((await repeat.json()).error, "already_merged");

    for (const serial of apiReplies) {
      for (const credential of forbidden) {
        assert.ok(!serial.includes(credential), "a credential reached the browser");
      }
    }
    assert.equal(callbacks.length, 3);
    for (const callback of callbacks) {
      assert.equal(callback.status(), 303);
      assert.equal(callback.headers()["referrer-policy"], "no-referrer");
      assert.match(callback.headers().location, /^\/connections\?result=(cancelled|access|linked)$/);
      const replay = await page.request.get(callback.url(), { maxRedirects: 0 });
      assert.equal(replay.headers().location, "/connections?result=expired");
    }
    assert.equal(page.url(), `${origin}/connections`);
  } finally {
    await browser.close();
  }
}
