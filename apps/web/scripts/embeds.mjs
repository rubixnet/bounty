import assert from "node:assert/strict";

export async function readEmbeds(page, profileUrl, { total, projects = [], forbidden, headers = {} }) {
  const bodies = [];
  for (const file of ["card.svg", "badge.svg"]) {
    const response = await page.request.get(`${profileUrl}/${file}`, { headers });
    assert.equal(response.status(), total === null ? 404 : 200);
    const metadata = response.headers();
    assert.match(metadata["cache-control"], /\bno-store\b/);
    for (const key of ["etag", "last-modified", "set-cookie"]) assert.equal(metadata[key], undefined);
    const body = await response.text();
    for (const [index, value] of forbidden.entries()) {
      assert.ok(!body.includes(value), `Private fixture value ${index} in ${file}`);
      assert.ok(!JSON.stringify(metadata).includes(value), `Private fixture value ${index} in ${file} headers`);
    }
    if (total === null) {
      assert.equal(body, "Profile not found");
    } else {
      assert.match(metadata["content-type"], /^image\/svg\+xml\b/);
      assert.equal(metadata["x-content-type-options"], "nosniff");
      const svg = await page.evaluate((body) => {
        const doc = new DOMParser().parseFromString(body, "image/svg+xml");
        const elements = [...doc.querySelectorAll("*")];
        return {
          elements: [...new Set(elements.map((node) => node.localName))],
          urls: elements.flatMap((node) => [...node.attributes]
            .filter(({ localName }) => ["href", "src"].includes(localName))
            .map(({ value }) => value)),
          title: doc.documentElement.querySelector(":scope > title")?.textContent,
          labels: [...doc.querySelectorAll("text")].map((node) => node.lastChild.textContent),
        };
      }, body);
      assert.equal(svg.elements[0], "svg");
      assert.ok(svg.elements.every((tag) => ["svg", "title", "a", "g", "rect", "text", "path"].includes(tag)));
      assert.deepEqual(svg.urls, [profileUrl]);
      assert.equal(svg.title, `${profileUrl.split("/").at(-1)} · Logged Human Active Time · ${total} sec`);
      assert.ok(svg.labels.includes(file === "card.svg" ? `${total} sec` : `${total} sec logged`));
      if (file === "card.svg") {
        for (const project of projects) assert.ok(svg.labels.includes(project));
      }
    }
    bodies.push(body);
  }
  return bodies;
}
