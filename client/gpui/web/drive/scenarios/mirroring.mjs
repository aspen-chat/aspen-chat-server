// The app's accessibility tree as a browser hands it to assistive technology: every node the app
// builds, as what it is, where it is drawn, at any zoom, with only what changed written again.

import assert from "node:assert/strict";
import { mirrored } from "../audit.mjs";
import { launch } from "../driver.mjs";

/** The ids of the elements written to while `act` runs, each once. */
async function written(app, act) {
  await app.page.evaluate(() => {
    window.written = new Set();
    window.observer = new MutationObserver((records) => {
      for (const { target } of records) {
        const element = target.nodeType === Node.TEXT_NODE ? target.parentElement : target;
        window.written.add(element?.id ?? "");
      }
    });
    window.observer.observe(document.querySelector("[data-accesskit]"), {
      attributes: true,
      characterData: true,
      childList: true,
      subtree: true,
    });
  });
  await act();
  return app.page.evaluate(() => {
    window.observer.disconnect();
    return [...window.written];
  });
}

/** The conversation in a browser with `times` the screen's pixels to each of the page's, as its
 *  zoom and a denser screen both make it. DevTools' emulation of one does not reach the size the
 *  canvas is drawn at. */
async function zoomed(signed_in, times) {
  const browser = await launch({
    args: [`--force-device-scale-factor=${times}`, "--window-size=1100,800"],
  });
  try {
    const app = await signed_in("/", { viewport: null }, browser);
    await app.find(LATEST);
    assert.equal((await app.tree()).scale, times);
    await mirrored(app, `the conversation at a zoom of ${times}`);
    await app.shot(`zoomed-${times}`);
    assert.deepEqual(app.errors, []);
  } finally {
    await browser.close();
  }
}

const LATEST = /^Morning! Is everyone around.*\(59\)$/;

export default async function mirroring({ open, signed_in }) {
  const arriving = await open();
  await arriving.goto("/");
  await arriving.find("Yes", "Button");
  await mirrored(arriving, "the age question");
  await arriving.click("Yes");
  await arriving.find("Password");
  await mirrored(arriving, "signing in");

  const app = await signed_in();
  await app.find(LATEST);
  await mirrored(app, "the conversation");
  for (const times of [1.5, 0.75]) {
    await zoomed(signed_in, times);
  }
  await app.click("Settings", "Button");
  await app.find("Close", "Button");
  await mirrored(app, "the settings");
  await app.page.keyboard.press("Escape");
  await app.gone("Settings", "Dialog");
  await mirrored(app, "the conversation come back to");

  await app.click(/^Message/, "MultilineTextInput");
  await app.page.keyboard.type("a");
  await app.page.waitForTimeout(500);
  assert.deepEqual(
    await written(app, () => app.page.waitForTimeout(1000)),
    [],
    "elements were written to while nothing changed",
  );
  const kept = await app.page.evaluate(
    () => document.querySelectorAll("[data-accesskit] [id^=node-]").length,
  );
  const typed = await written(app, async () => {
    await app.page.keyboard.type("bc");
    await app.page.waitForTimeout(500);
  });
  assert.ok(kept > 100, `the conversation is kept as ${kept} elements`);
  assert.ok(typed.length < 10, `two letters wrote to ${typed.length} elements: ${typed}`);
  await app.page.keyboard.press("ControlOrMeta+a");
  await app.page.keyboard.press("Delete");
  assert.deepEqual([...arriving.errors, ...app.errors], []);
}
