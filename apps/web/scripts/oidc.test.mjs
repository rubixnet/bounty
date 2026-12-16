import assert from "node:assert/strict";
import { createServer } from "node:net";
import { chromium } from "playwright";
import { withOidcDemo } from "./oidc-demo.mjs";
import { withStandalone } from "./standalone.mjs";

const [, , demo] = process.argv;
const socket = createServer();
await new Promise((resolve) => socket.listen(0, "127.0.0.1", resolve));
const axumPort = socket.address().port;
await new Promise((resolve) => socket.close(resolve));

async function signIn(page, origin) {
  await page.goto(`${origin}/sign-in`);
  await page.getByRole("heading", { name: "Sign in to Traction" }).waitFor();
  const callback = page.waitForResponse((response) => {
    const url = new URL(response.url());
    return url.origin === origin && url.pathname === "/auth/callback";
  });
  const authorize = page.waitForResponse((response) => {
    const url = new URL(response.url());
    return url.hostname === "localhost" && url.pathname === "/authorize";
  });
  await page.getByRole("link", { name: "Login with Hack Club" }).click();
  assert.equal((await authorize).status(), 302);
  return await callback;
}

async function withContext(browser, run) {
  const context = await browser.newContext();
  try {
    await run(context, await context.newPage());
  } finally {
    await context.close();
  }
}

await withStandalone(async (webPort) => {
  const browser = await chromium.launch();
  try {
    for (const invalid of ["issuer", "signature"]) {
      await withOidcDemo(demo, axumPort, webPort, async (origin) => {
        await withContext(browser, async (context, page) => {
          const callback = await signIn(page, origin);
          assert.equal(callback.status(), 400);
          await page.getByText("Sign-in failed. Run the login again.").waitFor();
          assert.equal((await page.request.get(`${origin}/auth/session`)).status(), 401);
          assert.ok(!(await context.cookies(origin)).some(({ name }) => name === "traction_owner"));
        });
      }, invalid);
    }
    await withOidcDemo(demo, axumPort, webPort, async (origin) => {
      await withContext(browser, async (context, page) => {
        const callback = await signIn(page, origin);
        assert.equal(callback.status(), 302);
        await page.waitForURL(`${origin}/dashboard`);
        await page.getByText("Ada Lovelace").waitFor();
        const ownerCookie = (await context.cookies(origin)).find(({ name }) => name === "traction_owner");
        assert.ok(ownerCookie?.httpOnly);
        assert.equal(ownerCookie.sameSite, "Lax");
        const first = await page.request.get(`${origin}/auth/session`);
        assert.equal(first.status(), 200);
        const { user_id: firstUser } = await first.json();
        assert.ok(firstUser);

        const logout = page.waitForResponse((response) => response.url() === `${origin}/auth/logout`);
        await page.getByRole("button", { name: "Sign out" }).click();
        assert.equal((await logout).status(), 204);
        await page.waitForURL(`${origin}/sign-in`);
        assert.equal((await page.request.get(`${origin}/auth/session`)).status(), 401);
        assert.ok(!(await context.cookies(origin)).some(({ name }) => name === "traction_owner"));

        assert.equal((await signIn(page, origin)).status(), 302);
        await page.getByText("Ada Lovelace").waitFor();
        const returning = await page.request.get(`${origin}/auth/session`);
        assert.equal((await returning.json()).user_id, firstUser);
      });
    });
  } finally {
    await browser.close();
  }
}, axumPort);
