// The app's accessibility tree as a browser hands it to assistive technology: every node the app
// builds, as what it is, where it is drawn, at any zoom, with only what changed written again.

import assert from "node:assert/strict";
import { mirrored } from "../audit.mjs";
import { launch } from "../driver.mjs";

/** The elements written to while `act` runs, each once, as its id, role, and name or text, with
 *  what each write changed: an attribute or text from what it was, or children added or taken. */
async function written(app, act) {
  await app.page.evaluate(() => {
    window.written = new Map();
    window.observer = new MutationObserver((records) => {
      for (const { type, target, attributeName, oldValue } of records) {
        const element = target.nodeType === Node.TEXT_NODE ? target.parentElement : target;
        const change = {
          attributes: () => {
            const now = element.getAttribute(attributeName);
            return `${attributeName} ${JSON.stringify(oldValue)} to ${JSON.stringify(now)}`;
          },
          characterData: () => `text ${JSON.stringify(oldValue)} to ${JSON.stringify(target.data)}`,
          childList: () => "children",
        }[type]();
        window.written.set(element, [...(window.written.get(element) ?? []), change]);
      }
    });
    window.observer.observe(document.querySelector("[data-accesskit]"), {
      attributes: true,
      attributeOldValue: true,
      characterData: true,
      characterDataOldValue: true,
      childList: true,
      subtree: true,
    });
  });
  await act();
  return app.page.evaluate(() => {
    window.observer.disconnect();
    return [...window.written].map(([element, changes]) => {
      const role = element?.getAttribute("role") ?? element?.localName;
      const said = element?.getAttribute("aria-label") ?? element?.textContent?.slice(0, 60);
      return `${element?.id} (${role} ${JSON.stringify(said)}): ${changes.join("; ")}`;
    });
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

/** The most rows out of view one frame writes for the first time (`conversation::hearing`). */
const NEW_ROWS = 24;

/** Opening a channel writes the messages out of view a few a frame, however many are loaded, so
 *  the browser never lays them all out at once, and goes on until each is there. Counted rather than
 *  timed, which would judge the machine. */
async function opened_in_slices(app) {
  await app.click("random", "Link");
  await app.gone(LATEST);
  await app.page.evaluate(() => {
    window.slices = [];
    window.observer = new MutationObserver((records) => {
      const rows = new Set(
        records
          .flatMap(({ addedNodes }) => [...addedNodes])
          .filter((node) => node instanceof Element)
          .flatMap((node) => [node, ...node.querySelectorAll("*")])
          .filter((node) => node.role === "article" && node.style.height === "0px"),
      );
      window.slices.push(rows.size);
    });
    window.observer.observe(document.querySelector("[data-accesskit]"), {
      childList: true,
      subtree: true,
    });
  });
  await app.click("general", "Link");
  await app.find(LATEST);
  const rows = await app.until(async () => {
    const rows = () =>
      app.page.evaluate(() => document.querySelectorAll("[data-accesskit] [role=article]").length);
    const before = await rows();
    await app.page.waitForTimeout(500);
    return before > 0 && before === (await rows()) && before;
  }, "the channel's rows to be written");
  const slices = await app.page.evaluate(() => {
    window.observer.disconnect();
    return window.slices.filter((rows) => rows > 0);
  });
  console.log(`${rows} rows, those out of view in slices of ${slices}`);
  assert.ok(Math.max(...slices) <= NEW_ROWS, `a frame wrote ${slices} rows out of view`);
  const unseen = slices.reduce((sum, rows) => sum + rows, 0);
  assert.ok(unseen > NEW_ROWS, `only ${unseen} rows were out of view, too few to show it`);
  assert.ok(rows >= PAGE, `${rows} rows were written of a page of ${PAGE}`);
}

/** How long someone signed in before this scenario (the run's other account, as registering signs
 *  it in, or as an earlier scenario does) may still be online: presence outlives a last request or
 *  connection by a minute (`user:{uuid}:online`), and the channel's count follows within ten
 *  seconds (`channelOnline`). */
const OTHERS_GONE_MS = 120_000;

/** Waits until the caller is the only one online, as the channel's header and its member list
 *  both say, so that nobody going offline is written to the tree while it is watched. */
async function alone(app) {
  await app.until(
    async () => {
      const tree = await app.tree();
      return tree.all("1 online").length > 0 && tree.all("Online — 1", "Heading").length > 0;
    },
    "the caller to be the only one online",
    OTHERS_GONE_MS,
  );
}

/** The messages a channel opens with (`MESSAGE_PAGE_SIZE`), fewer than the channel has. */
const PAGE = 50;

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

  await opened_in_slices(app);

  await alone(app);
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
