// The message box on a phone's keyboard, and the emoji keyboard in that keyboard's place: the box
// stands on whichever is up, the messages keep their place above it, and one takes the other's
// place with nothing above them moving. A dialog's overlay ends at the keyboard.
//
// No browser here has an on-screen keyboard, so what one does to a page stands in for it, each way
// browsers do it: Chromium's makes the page shorter (`interactive-widget=resizes-content`), and
// WebKit's leaves the page its height and shows less of it (`visualViewport`), scrolled or not.
// Nothing here is raised by a field taking the focus: the check asserts that it has or lacks the
// focus, and moves the keyboard itself.

import assert from "node:assert/strict";
import { said } from "../driver.mjs";
import { Finger, PHONE, PHONE_SIDEWAYS } from "../touch.mjs";

const { width, height } = PHONE.viewport;
/** How tall the keyboard is: not the 40% of the page taken for one not seen yet. */
const KEYBOARD = 300;
const UNSEEN = Math.round(height * 0.4);
/** Between the box and what is beneath it. */
const BELOW = 4;
/** How long a room is kept for a keyboard that does not come (`HANDOVER`), and some to spare. */
const HANDED_OVER_MS = 1_300;

const IPHONE =
  "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) " +
  "Version/18.5 Mobile/15E148 Safari/604.1";

/** Each way a keyboard takes the page's foot: `cover` pixels of it, the rest scrolled by `by`. */
const CHROMIUM = {
  take: (app, cover) => app.page.setViewportSize({ width, height: height - cover }),
};
const WEBKIT = {
  init: () => {
    const taken = { cover: 0, by: 0 };
    const { get: whole } = Object.getOwnPropertyDescriptor(VisualViewport.prototype, "height");
    Object.defineProperty(VisualViewport.prototype, "height", {
      get() {
        return whole.call(this) - taken.cover;
      },
    });
    Object.defineProperty(VisualViewport.prototype, "offsetTop", { get: () => taken.by });
    window.takeFoot = (cover, by) => {
      Object.assign(taken, { cover, by });
      window.visualViewport.dispatchEvent(new Event("resize"));
    };
  },
  take: (app, cover, by = 0) =>
    app.page.evaluate(([cover, by]) => window.takeFoot(cover, by), [cover, by]),
};

/** What of the page these checks look at. */
async function looked(app) {
  await app.page.evaluate(
    () => new Promise((next) => requestAnimationFrame(() => requestAnimationFrame(next))),
  );
  const tree = await app.tree();
  const bottom = ({ y, height }) => Math.round(y + height);
  const [box] = tree.all(said("Message"), "MultilineTextInput");
  const [emoji] = tree.all(said("Emoji keyboard"), "Group");
  const [smiley] = tree.all(said("Insert an emoji"), "Button");
  return {
    box: bottom(smiley.bounds),
    emoji: emoji && [Math.round(emoji.bounds.height), bottom(emoji.bounds)],
    latest: Math.round(tree.all(LATEST)[0].bounds.y),
    text: box.raw.aria.value ?? "",
    typing: tree.focused?.role === "MultilineTextInput",
  };
}

const LATEST = /^Morning! Is everyone around.*\(59\)$/;

/** The box on the keyboard, and the two keyboards taking each other's place. */
async function swapped(app, way, name) {
  const finger = await Finger.on(app);
  const toggle = () => finger.press(said("Insert an emoji"), "Button");
  const touch_box = () => finger.press(said("Message"), "MultilineTextInput");
  await finger.press(/^general/, "Link");
  await finger.resting(LATEST);
  const rest = await looked(app);
  assert.equal(rest.box, height - BELOW, "the box stands on the page's foot");

  /** Where the box and the newest message are, with `taken` of the page's foot taken. */
  const stands = async (taken, what) => {
    const { box, latest } = await looked(app);
    assert.deepEqual([box, latest], [rest.box - taken, rest.latest - taken], what);
  };

  // No keyboard has been seen, so the emoji keyboard takes a share of the page.
  await toggle();
  assert.deepEqual((await looked(app)).emoji, [UNSEEN, height], "before any keyboard was seen");
  await stands(UNSEEN, "above the emoji keyboard");
  await touch_box();
  // The box has the focus, and the room is kept for a keyboard to rise in, which none does.
  let now = await looked(app);
  assert.deepEqual([now.emoji, now.typing], [undefined, true], "touching the box");
  await stands(UNSEEN, "its room kept");
  await finger.wait(HANDED_OVER_MS);
  await stands(0, "its room given up");

  await way.take(app, KEYBOARD);
  await stands(KEYBOARD, "on the keyboard");
  await app.shot(`${name}-keyboard`);
  // Opened over the keyboard, which then leaves it uncovered.
  await toggle();
  now = await looked(app);
  assert.equal(now.typing, false, "the box kept the focus");
  if (way === WEBKIT) {
    assert.deepEqual(now.emoji, [KEYBOARD, height], "as tall as the keyboard, beneath it");
  }
  await stands(KEYBOARD, "the emoji keyboard beneath the keyboard");
  await way.take(app, 0);
  await stands(KEYBOARD, "the emoji keyboard uncovered");
  assert.deepEqual((await looked(app)).emoji, [KEYBOARD, height]);
  await app.shot(`${name}-emoji`);

  // Two picks in a row, the box left as it is.
  for (const text of ["😀", "😀😀"]) {
    await finger.press(/^grinning face$/);
    now = await looked(app);
    assert.deepEqual([now.text, now.typing, now.emoji?.[0]], [text, false, KEYBOARD]);
  }

  // Put away by the smiley, and the keyboard rises in its place and goes.
  await toggle();
  now = await looked(app);
  assert.deepEqual([now.emoji, now.typing], [undefined, true], "put away");
  await stands(KEYBOARD, "its room kept for the keyboard");
  await way.take(app, KEYBOARD);
  await stands(KEYBOARD, "the keyboard in its room");
  await finger.wait(HANDED_OVER_MS);
  await stands(KEYBOARD, "the keyboard there still");
  await way.take(app, 0);
  const { box } = await looked(app);
  assert.equal(box, rest.box, "the keyboard gone");
}

/** Its height is kept between launches, for the way up the keyboard was seen. */
async function kept(app) {
  await app.goto(new URL(app.page.url()).pathname);
  const finger = await Finger.on(app);
  await finger.press(said("Insert an emoji"), "Button");
  assert.deepEqual(
    (await looked(app)).emoji,
    [KEYBOARD, height],
    "after the page was loaded again",
  );
  const sideways = PHONE_SIDEWAYS.viewport;
  await app.page.setViewportSize(sideways);
  const unseen = Math.round(sideways.height * 0.4);
  await app.until(
    async () => (await looked(app)).emoji?.[0] === unseen,
    "its height with the phone on its side, where no keyboard was seen",
  );
}

/** Where WebKit has scrolled the page to show the field, everything is in the part that shows. */
async function scrolled(app) {
  const finger = await Finger.on(app);
  await finger.press(/^general/, "Link");
  await finger.resting(LATEST);
  const back = async () => (await app.find(said("Back to channels"), "Button")).bounds.y;
  const header = await back();
  await WEBKIT.take(app, KEYBOARD, 120);
  assert.equal((await looked(app)).box, height - KEYBOARD + 120 - BELOW);
  assert.equal(await back(), header + 120, "the header");
}

/** A drag on the messages puts the keyboard away on iOS, and leaves it up elsewhere. */
async function dragged(app, ios) {
  const finger = await Finger.on(app);
  await finger.press(/^general/, "Link");
  await finger.resting(LATEST);
  const drag = () => finger.drag({ x: width / 2, y: 200 }, { x: width / 2, y: 260 });
  await finger.press(said("Message"), "MultilineTextInput");
  await WEBKIT.take(app, KEYBOARD);
  assert.equal((await looked(app)).typing, true);
  await drag();
  assert.equal((await looked(app)).typing, !ios, "typing after a drag");
  await WEBKIT.take(app, 0);
  await finger.press(said("Insert an emoji"), "Button");
  assert.equal((await looked(app)).emoji?.[0], KEYBOARD);
  await drag();
  const { emoji, box, typing } = await looked(app);
  const left = ios ? [undefined, height - BELOW] : [[KEYBOARD, height], height - KEYBOARD - BELOW];
  assert.deepEqual([emoji, box, typing], [...left, false], "the emoji keyboard after a drag");
}

/** Beneath a notch, as `fitting` holds a phone upright. */
const NOTCHED = { top: 59, right: 0, bottom: 34, left: 0 };
/** Inside a frame 1rem from the screen's side, within its padding, where nothing else is drawn. */
const FRAME_X = 20;

/** A dialog's overlay dims the screen under the notch and down to the keyboard, not beneath it,
 *  and what it frames stands clear of the notch and of the home indicator or the keyboard
 *  (`overlayClass`, `overlay-inset`). */
async function overlaid(app) {
  const session = await app.context.newCDPSession(app.page);
  await session.send("Emulation.setSafeAreaInsetsOverride", { insets: NOTCHED });
  await app.find(/^general/, "Link");
  const top = height - KEYBOARD;
  // Beside the frame: under the notch, and just above and below the keyboard's top.
  const points = [30, top - 8, top + 8].map((y) => [4 / width, y / height]);
  const seen = () => app.colours({ x: 0, y: 0, width, height }, points);
  // The overlay is black at 40%, which leaves 60% of what is beneath it.
  const light = ([red, green, blue]) => red + green + blue;
  const dimmed = (before, after) =>
    before.map((colour, at) => light(after[at]) < light(colour) * 0.8);
  const round = ({ x, y, width, height }) => [x, y, width, height].map(Math.round);
  /** Where the frame reaches, top and foot, down a column inside its padding: as far as its ground
   *  runs above and below its title row, where `close` is. */
  const reach = async (close) => {
    const column = await app.colours(
      { x: FRAME_X, y: 0, width: 1, height },
      Array.from({ length: height }, (_, y) => [0, (y + 0.5) / height]),
    );
    const at = Math.round(close.middle.y);
    const ground = column[at];
    const same = (colour) =>
      colour.every((channel, which) => Math.abs(channel - ground[which]) <= 3);
    let [from, to] = [at, at];
    while (from > 0 && same(column[from - 1])) from -= 1;
    while (to < height - 1 && same(column[to + 1])) to += 1;
    return [from, to + 1];
  };
  /** The overlay ends at `foot`, and the frame stands between the notch and `clear`; where it is
   *  taller than that room, it takes all of it and scrolls. */
  const framed = async (foot, clear, what) => {
    const tree = await app.tree();
    const [dialog] = tree.all(/./, "Dialog");
    assert.deepEqual(round(dialog.bounds), [0, 0, width, foot], `${what}: the overlay`);
    const byKey = new Map(tree.nodes.map((node) => [node.key, node]));
    const within = [];
    const walk = (node) => {
      for (const key of node.children) {
        const child = byKey.get(key);
        within.push(child);
        walk(child);
      }
    };
    walk(dialog);
    const close = within.find(({ role, name }) => role === "Button" && name === "Close");
    assert.ok(close, `${what}: the dialog has no Close`);
    const [from, to] = await reach(close);
    assert.ok(from >= NOTCHED.top && to <= clear, `${what}: the frame reaches ${from} to ${to}`);
    const reaches = Math.max(...within.map(({ bounds: { y, height: tall } }) => y + tall));
    if (reaches > clear) {
      // Its rounded corner leaves the column a pixel short of the foot.
      assert.ok(to >= clear - 3, `${what}: the frame ends at ${to}, short of ${clear}`);
    }
  };

  const bare = await seen();
  await WEBKIT.take(app, KEYBOARD);
  const typing = await seen();
  await WEBKIT.take(app, 0);
  await app.press("Add new…", "Button");
  await app.find(/./, "Dialog");
  await framed(height, height - NOTCHED.bottom, "with no keyboard");
  assert.deepEqual(dimmed(bare, await seen()), [true, true, true], "with no keyboard");
  await WEBKIT.take(app, KEYBOARD);
  await app.until(
    async () => Math.round((await app.find(/./, "Dialog")).bounds.height) === top,
    "the overlay to end at the keyboard",
  );
  // Kept the home indicator's depth above the keyboard, as above the screen's foot.
  await framed(top, top - Math.max(16, NOTCHED.bottom), "on the keyboard");
  await app.shot("overlaid-keyboard");
  assert.deepEqual(dimmed(typing, await seen()), [true, true, false], "on the keyboard");
  await app.page.keyboard.press("Escape");
  await app.gone(/./, "Dialog");
  await WEBKIT.take(app, 0);
}

export default async function keyboards({ signed_in }) {
  const moving = { reducedMotion: "no-preference" };
  const mirrored = { locale: "ar-XB" };
  const pages = [
    ["still", CHROMIUM, {}],
    ["mirrored", WEBKIT, mirrored],
    ["moving", WEBKIT, moving],
  ];
  for (const [name, way, context] of pages) {
    const app = await signed_in("/", { ...PHONE, init: way.init, ...context });
    await swapped(app, way, name);
    if (way === CHROMIUM) {
      await kept(app);
    }
    assert.deepEqual(app.errors, [], name);
  }
  const webkit = { ...PHONE, init: WEBKIT.init };
  await scrolled(await signed_in("/", webkit));
  const notched = await signed_in("/", webkit);
  await overlaid(notched);
  assert.deepEqual(notched.errors, [], "overlaid");
  await dragged(await signed_in("/", webkit), false);
  await dragged(await signed_in("/", { ...webkit, ...mirrored, userAgent: IPHONE }), true);
}
