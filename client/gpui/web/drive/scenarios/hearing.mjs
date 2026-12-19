// What the app reads out, as a browser is told of it: each announcement an element added, with its
// words, to the one polite live region, which is there from the start, since browsers announce only
// what is added to a region they already know.

import assert from "node:assert/strict";
import { differences } from "../mirrored.mjs";

/** Notes the words of each element added to a live region from now on. */
const listen = (app) =>
  app.page.evaluate(() => {
    window.heard = [];
    new MutationObserver((records) => {
      for (const { addedNodes, target } of records) {
        const region = target.parentElement?.closest("[aria-live]") ?? target;
        const politeness = region.getAttribute?.("aria-live");
        for (const added of politeness ? addedNodes : []) {
          window.heard.push([politeness, added.textContent]);
        }
      }
    }).observe(document.querySelector("[data-accesskit]"), { childList: true, subtree: true });
  });

const heard = (app) => app.page.evaluate(() => window.heard.splice(0));

export default async function hearing({ signed_in }) {
  const app = await signed_in();
  const { page } = app;
  await app.find("random", "Link");
  const regions = await page.evaluate(() =>
    [...document.querySelectorAll("[data-accesskit] [aria-live]")].map((region) =>
      region.getAttribute("aria-live"),
    ),
  );
  assert.deepEqual(regions, ["polite"], "there is one live region, and it is polite");

  // Carrying a channel through the list and back, each step said once.
  await listen(app);
  await app.press("Drag random", "Button");
  await page.waitForTimeout(300);
  await page.keyboard.press("ArrowUp");
  await page.waitForTimeout(500);
  await page.keyboard.press("ArrowDown");
  await page.waitForTimeout(500);
  await page.keyboard.press("Enter");
  await page.waitForTimeout(500);
  const said = await heard(app);
  assert.deepEqual(
    said.map(([politeness]) => politeness),
    ["polite", "polite", "polite", "polite"],
    JSON.stringify(said),
  );
  assert.match(said[0][1], /random/);
  assert.equal(new Set(said.map(([, words]) => words)).size, 4, JSON.stringify(said));

  // An upload that fails says so beside the file it was of.
  await page.route(/./, (route) =>
    route.request().method() === "PUT" ? route.abort() : route.fallback(),
  );
  const choosing = page.waitForEvent("filechooser");
  await app.click("Attach a file", "Button");
  await (
    await choosing
  ).setFiles([{ name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("notes") }]);
  const failed = await app.find("Upload failed", "Label");
  const words = await page.evaluate(
    (id) => document.getElementById(`node-${id}`).textContent,
    failed.id,
  );
  assert.equal(words, "Upload failed");
  assert.deepEqual(await differences(app), []);
  await app.shot("upload-failed");
}
