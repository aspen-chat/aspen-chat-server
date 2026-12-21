// What the browser says of the system it runs on, followed as it changes: the reader's text size,
// more contrast, its own few colours, less motion, a finger in place of a mouse, and an Apple system's stretch past a
// list's end.

import assert from "node:assert/strict";
import { isDeepStrictEqual } from "node:util";
import { api_of } from "../calls.mjs";

/** More than the room the scroll bar takes at the edge of what it scrolls, in pixels. */
const SCROLL_BAR = 16;

const LATEST = /^Morning! Is everyone around.*\(59\)$/;

/** The page but for the scroll bar at the history's far edge, which fades at a time of its own. */
async function drawn(app) {
  const { bounds } = await app.find("Members", "Complementary");
  const { height } = app.page.viewportSize();
  return app.page.screenshot({ clip: { x: 0, y: 0, width: bounds.x - SCROLL_BAR, height } });
}

/** What is `drawn` once nothing is on its way, the last fonts among it, unpacked and drawn, and it
 *  has stayed the same for half a second. */
async function settled(app) {
  await app.page.waitForLoadState("networkidle");
  // Asked of no text, which needs no font of its own.
  await app.until(
    () =>
      app.page.evaluate(async () => {
        const module = await import(new URL("/aspen_web.js", window.location.href).href);
        return JSON.parse(module.text_drawn("")).waiting === 0;
      }),
    "the fonts to arrive",
  );
  let last;
  let since;
  return app.until(async () => {
    const shot = await drawn(app);
    if (!last?.equals(shot)) {
      [last, since] = [shot, Date.now()];
    }
    return Date.now() - since > 500 && shot;
  }, "the page to come to rest");
}

/** The text of a message grows with the page's root font size, and icons do not. */
async function text_size(signed_in) {
  const app = await signed_in();
  const before = (await app.find(LATEST)).bounds.height;
  const icon = (await app.find("Settings", "Button")).bounds;
  const chip = async () => (await app.find(/^(Remove your|React with) /, "Button")).bounds.height;
  const chip_before = await chip();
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
  // A reaction's chip grows with its emoji, which it would otherwise cut off; seen in the picture.
  const [chip_after, limit] = [await chip(), chip_before * 1.5];
  assert.ok(
    chip_after > chip_before * 1.2 && chip_after <= limit,
    `a chip is ${chip_after}px tall`,
  );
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
  await app.shot("standard-contrast");
  await app.page.emulateMedia({ contrast: "more" });
  await app.until(async () => !(await drawn(app)).equals(standard), "more contrast");
  const more = await settled(app);
  await app.shot("more-contrast");
  await app.page.emulateMedia({ contrast: "no-preference" });
  await app.until(async () => (await drawn(app)).equals(standard), "standard contrast");
  assert.deepEqual(app.errors, []);

  // As the reader's own choice of More draws it, kept on the install.
  const chosen = await signed_in("/", {
    init: () => localStorage.setItem("aspen.contrast", "more"),
  });
  await chosen.find(LATEST);
  await chosen.until(
    async () => (await drawn(chosen)).equals(more),
    "Contrast: More to draw what System drew",
  );
}

/** Where the system draws every page in a few colours of its own (`forced-colors`), the app draws in
 *  those, followed as they change, and outlines what is chosen and what the keyboard is on. */
async function forced_colours(signed_in) {
  const app = await signed_in("/", { forcedColors: "active", colorScheme: "dark" });
  const named = () =>
    app.page.evaluate(() => {
      const probe = document.body.appendChild(document.createElement("span"));
      const named = ["Canvas", "CanvasText", "Highlight", "HighlightText"].map((name) => {
        probe.style.color = name;
        return getComputedStyle(probe).color.match(/\d+/g).slice(0, 3).map(Number);
      });
      probe.remove();
      return named;
    });
  // The ground beside a row's text, and its outline halfway down, two pixels wide.
  const row = async (name) => {
    const { bounds } = await app.find(name, "Link");
    const [ground, edge] = await app.colours(bounds, [
      [0.9, 0.5],
      [1 / bounds.width, 0.5],
    ]);
    return { ground, edge };
  };
  const drawn_in_them = async () => {
    const [canvas, text, highlight] = await named();
    assert.notDeepEqual(highlight, text);
    await app.until(async () => {
      const [chosen, other] = [await row("general"), await row("random")];
      return isDeepStrictEqual(
        [chosen, other],
        [
          { ground: canvas, edge: highlight },
          { ground: canvas, edge: canvas },
        ],
      );
    }, "the channels in the system's colours");
    const { bounds } = await app.find("Message", "MultilineTextInput");
    assert.deepEqual(await app.colours(bounds, [[0.9, 0.5]]), [canvas], "the message box's ground");
    return canvas;
  };
  const dark = await drawn_in_them();
  await app.shot("forced-dark");
  await selected_in_them(app, named);
  await app.page.emulateMedia({ colorScheme: "light" });
  assert.notDeepEqual(await drawn_in_them(), dark);
  await app.shot("forced-light");

  await app.page.keyboard.press("Tab");
  await app.page.keyboard.press("Tab");
  await app.shot("forced-focus");
  await app.page.emulateMedia({ forcedColors: "none" });
  await app.until(
    async () => !isDeepStrictEqual((await row("general")).ground, (await row("random")).ground),
    "the palette's colours again",
  );
  assert.deepEqual(app.errors, []);
}

/** Text selected in a message is drawn in the system's own pair, its ground in `Highlight` and its
 *  letters in `HighlightText`. */
async function selected_in_them(app, named) {
  const [, , highlight, highlight_text] = await named();
  assert.notDeepEqual(highlight, highlight_text);
  const { bounds, middle } = await app.find(LATEST);
  await app.page.mouse.move(middle.x, middle.y);
  await app.page.mouse.click(middle.x, middle.y, { clickCount: 3 });
  await app.until(async () => {
    const { ground, ink } = await app.selection_drawn(bounds, highlight, highlight_text);
    return ground > bounds.width * 4 && ink > 20;
  }, "the selected message in Highlight and HighlightText");
  await app.shot("forced-selected");
}

/** Where the system asks for less motion, what would slide into place is there at once. A dialog is
 *  in its place from the first either way, so it may be pressed as it opens. */
async function motion(signed_in) {
  const app = await signed_in("/", { reducedMotion: "no-preference" });
  const api = api_of(app);
  // At a tenth of the speed, what moves does so for seconds, and is caught on its way.
  const speed = (value) =>
    api("PATCH", "/users/@me/preferences", { "look.motionSpeed": value }).then(() =>
      app.page.reload(),
    );
  /** How far what is named comes from its place once `press` has shown it. */
  const travelled = async (press, name, role) => {
    await press();
    const first = (await app.find(name, role)).middle;
    await app.page.waitForTimeout(4_000);
    const rest = (await app.find(name, role)).middle;
    return Math.hypot(first.x - rest.x, first.y - rest.y);
  };
  const panel = async () => {
    await app.click("Hide members", "Button");
    await app.gone("Members", "Complementary");
    return travelled(() => app.click("Show members", "Button"), "Members", "Complementary");
  };
  const dialog = async () => {
    const moved = await travelled(() => app.click("Add new…", "Button"), "Text channel", "Button");
    await app.page.keyboard.press("Escape");
    await app.gone("Text channel", "Button");
    return moved;
  };
  await app.find("Hide members", "Button");
  await speed(0.1);
  try {
    const slid = await panel();
    assert.ok(slid > 2, `the members slid ${slid}px in`);
    assert.equal(await dialog(), 0, "a dialog moved as it opened");
    await app.page.emulateMedia({ reducedMotion: "reduce" });
    assert.equal(await panel(), 0, "the members slid in, with less motion asked for");
    assert.equal(await dialog(), 0, "a dialog moved as it opened, with less motion asked for");
  } finally {
    await speed(1);
  }
  assert.deepEqual(app.errors, []);
}

/** A wide, short window is a phone's under a finger, showing one pane, and a computer's under a
 *  mouse. */
async function pointer(signed_in) {
  const viewport = { width: 900, height: 420 };
  const mouse = await signed_in("/", { viewport });
  await mouse.find("Settings", "Button");
  await mouse.find("Message", "MultilineTextInput");
  await mouse.find(LATEST);
  await mouse.shot("short-under-a-mouse");
  const finger = await signed_in("/", { viewport, hasTouch: true, isMobile: true });
  // The communities' own buttons are there while everything is still being read.
  await finger.find("Settings", "Button");
  await finger.shot("short-under-a-finger");
  const conversation = (await finger.tree()).all("Message", "MultilineTextInput");
  assert.equal(conversation.length, 0, "a finger's short window showed both panes");
}

/** What Chrome and Safari on a Mac send of a trackpad's travel and of a mouse wheel's turning, in
 *  pixels: `delta` and `wheelDelta`, which both count Chrome's way and, for a trackpad, Safari's. */
const TRACKPAD = Array.from({ length: 10 }, () => ({ deltaY: 40, wheelDeltaY: -120 }));
const CHROME_WHEEL = [0.1, 0.4, 1, 3, 6].map((lines) => ({
  deltaY: (Math.round(lines * 65536) / 65536) * 40,
  wheelDeltaY: -120,
}));
const SAFARI_WHEEL = CHROME_WHEEL.map(({ deltaY }) => ({
  deltaY,
  wheelDeltaY: Math.trunc(-3 * deltaY),
}));

/** Sends `events`, the browser's own for a Mac's pointing devices, to the app a frame apart. */
async function scrolled(app, events) {
  await app.page.evaluate(async (events) => {
    for (const event of events) {
      const [clientX, clientY] = [700, 350];
      document.elementFromPoint(clientX, clientY).dispatchEvent(
        new WheelEvent("wheel", {
          clientX,
          clientY,
          bubbles: true,
          cancelable: true,
          ...event,
        }),
      );
      await new Promise((drawn) => requestAnimationFrame(drawn));
    }
  }, events);
}

/** On a Mac the history stretches past its end under a trackpad and springs back, and stops under a
 *  mouse's wheel; elsewhere it stops. */
async function stretch(signed_in) {
  const past_the_end = async (context, events) => {
    const app = await signed_in("/", context);
    const { y } = (await app.find(LATEST)).bounds;
    await app.page.mouse.move(700, 350);
    if (events === undefined) {
      await app.page.mouse.wheel(0, 400);
    } else {
      await scrolled(app, events);
    }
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
  const mac = {
    userAgent:
      "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36",
    init: () => Object.defineProperty(Navigator.prototype, "platform", { get: () => "MacIntel" }),
  };
  const trackpad = await past_the_end(mac, TRACKPAD);
  assert.ok(trackpad > 2 && trackpad < 36, `the history stretched by ${trackpad} on a Mac`);
  for (const [browser, turned] of Object.entries({ Chrome: CHROME_WHEEL, Safari: SAFARI_WHEEL })) {
    const wheel = await past_the_end(mac, turned);
    assert.ok(wheel < 0.5, `a wheel in ${browser} on a Mac stretched the history by ${wheel}`);
  }
}

export default async function system({ signed_in }) {
  await text_size(signed_in);
  await contrast(signed_in);
  await forced_colours(signed_in);
  await motion(signed_in);
  await pointer(signed_in);
  await stretch(signed_in);
}
