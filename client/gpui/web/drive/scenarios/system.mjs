// What the browser says of the system it runs on, followed as it changes: the reader's text size,
// more contrast, a finger in place of a mouse, and an Apple system's stretch past a list's end.

import assert from "node:assert/strict";

const LATEST = /^Morning! Is everyone around.*\(59\)$/;

/** The picture of `area` of the page, or of all of it, once two in a row are the same. */
async function settled(app, area) {
  let last;
  return app.until(async () => {
    const shot = await app.page.screenshot({ clip: area });
    const same = last?.equals(shot);
    last = shot;
    return same && shot;
  }, "the page to come to rest");
}

/** The text of a message grows with the page's root font size, and icons do not. */
async function text_size(signed_in) {
  const app = await signed_in();
  const before = (await app.find(LATEST)).bounds.height;
  const icon = (await app.find("Settings", "Button")).bounds;
  await app.page.evaluate(() => {
    document.documentElement.style.fontSize = "24px";
  });
  const grown = async (times) =>
    app.until(async () => {
      const { height } = (await app.find(LATEST)).bounds;
      return Math.abs(height / before - times) < 0.1;
    }, `text ${times} times the size`);
  await grown(1.5);
  const after = (await app.find("Settings", "Button")).bounds;
  assert.deepEqual([after.width, after.height], [icon.width, icon.height]);
  await app.shot("larger-text");
  await app.page.evaluate(() => {
    document.documentElement.style.fontSize = "";
  });
  await grown(1);
  assert.deepEqual(app.errors, []);
}

/** Contrast: System draws what More draws while the system asks for more, and what Standard draws
 *  otherwise. */
async function contrast(signed_in) {
  const app = await signed_in();
  await app.find(LATEST);
  const standard = await settled(app);
  await app.page.emulateMedia({ contrast: "more" });
  await app.until(async () => !(await app.page.screenshot()).equals(standard), "more contrast");
  const more = await settled(app);
  await app.shot("more-contrast");
  await app.page.emulateMedia({ contrast: "no-preference" });
  await app.until(async () => (await app.page.screenshot()).equals(standard), "standard contrast");
  assert.deepEqual(app.errors, []);

  // As the reader's own choice of More draws it, kept on the install.
  const chosen = await signed_in("/", {
    init: () => localStorage.setItem("aspen.contrast", "more"),
  });
  await chosen.find(LATEST);
  await chosen.until(
    async () => (await chosen.page.screenshot()).equals(more),
    "Contrast: More to draw what System drew",
  );
}

/** A wide, short window is a phone's under a finger, showing one pane, and a computer's under a
 *  mouse. */
async function pointer(signed_in) {
  const viewport = { width: 900, height: 420 };
  const mouse = await signed_in("/", { viewport });
  await mouse.find("Settings", "Button");
  await mouse.find(LATEST);
  await mouse.shot("short-under-a-mouse");
  const finger = await signed_in("/", { viewport, hasTouch: true, isMobile: true });
  await finger.find(/./, "Button");
  await finger.shot("short-under-a-finger");
  const tree = await finger.tree();
  const panes = [tree.all("Settings", "Button"), tree.all(LATEST)].filter(
    (seen) => seen.length > 0,
  );
  assert.equal(panes.length, 1, "a finger's short window showed both panes");
}

/** On a Mac the history stretches past its end and springs back; elsewhere it stops. */
async function stretch(signed_in) {
  const past_the_end = async (context) => {
    const app = await signed_in("/", context);
    const { y } = (await app.find(LATEST)).bounds;
    await app.page.mouse.move(700, 350);
    await app.page.mouse.wheel(0, 400);
    let least = y;
    const deadline = Date.now() + 1500;
    while (Date.now() < deadline) {
      least = Math.min(least, (await app.find(LATEST)).bounds.y);
    }
    const rest = (await app.find(LATEST)).bounds.y;
    assert.ok(Math.abs(rest - y) < 0.5, `the history came to rest ${rest - y} from its place`);
    assert.deepEqual(app.errors, []);
    return y - least;
  };
  assert.ok((await past_the_end({})) < 0.5, "the history stretched on Linux");
  const mac = await past_the_end({
    userAgent:
      "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36",
    init: () => Object.defineProperty(Navigator.prototype, "platform", { get: () => "MacIntel" }),
  });
  assert.ok(mac > 2 && mac < 36, `the history stretched by ${mac} on a Mac`);
}

export default async function system({ signed_in }) {
  await text_size(signed_in);
  await contrast(signed_in);
  await pointer(signed_in);
  await stretch(signed_in);
}
