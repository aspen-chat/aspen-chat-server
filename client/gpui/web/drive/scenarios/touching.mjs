// What a finger does to a conversation on a phone: the sheet a held message opens, which follows
// the finger and leaves the messages beneath it where they were and offers to report another's
// message, the sheets emoji are picked in and their skin tones, and a message box whose Enter
// writes a new line.

import assert from "node:assert/strict";
import { said } from "../driver.mjs";
import { Finger, PHONE } from "../touch.mjs";

const { width, height } = PHONE.viewport;
const LATEST = /^Morning! Is everyone around.*\(59\)$/;
/** A touch screen's width with room for the emoji search beside the six skin tones. */
const WIDE = 600;

/** What is named `words`, the one drawn last where several are: what lies beneath a sheet is still
 *  in the tree. */
async function topmost(app, words) {
  await app.find(said(words), "Button");
  const found = (await app.tree()).all(said(words), "Button");
  return found[found.length - 1];
}

const ACTIONS = "Message actions";

/** The sheet of the newest message, opened, moved, and put away by a finger. */
async function sheeted(app, finger, page) {
  const shown = () => app.find(said(ACTIONS), "Dialog");
  const gone = () => app.gone(said(ACTIONS), "Dialog");
  const at = await finger.resting(LATEST);
  const hold = async () => {
    await finger.hold(await finger.resting(LATEST));
    await shown();
    await finger.up();
    return (await finger.resting(said("Reply"), "Button")).y;
  };

  const rest = await hold();
  await app.shot(`${page}-actions`);
  const { bounds } = await app.find(said("Delete message"), "Button");
  assert.deepEqual([bounds.x, bounds.width], [0, width], "the sheet's width");
  assert.ok(bounds.y + bounds.height <= height && bounds.y + bounds.height > height - 40);

  // A choice's words begin beside its icon, at the side the language reads from.
  const copy = (await app.find(said("Copy text"), "Button")).bounds;
  const shares = Array.from({ length: 40 }, (_, at) => (at + 0.5) / 40);
  const words = shares.flatMap((x) => shares.map((y) => [0.14 + 0.1 * x, y]));
  const inked = async (points) => new Set((await app.colours(copy, points)).map(String)).size > 1;
  const far = words.map(([x, y]) => [1 - x, y]);
  const [first, last] = page === "mirrored" ? [far, words] : [words, far];
  assert.deepEqual([await inked(first), await inked(last)], [true, false], "where its words are");

  // Pulled by its middle, it follows, and let go at rest before half of it has gone it comes back.
  const from = { x: width / 2, y: 500 };
  await finger.down(from);
  await finger.move({ ...from, y: 620 }, 400);
  // What a drag takes to begin is not followed.
  const { y } = (await app.find(said("Reply"), "Button")).middle;
  assert.ok(y > rest + 80 && y <= rest + 120, `pulled by 120, it moved from ${rest} to ${y}`);
  await app.shot(`${page}-pulled`);
  await app.page.waitForTimeout(300);
  await finger.up();
  assert.equal((await finger.resting(said("Reply"), "Button")).y, rest, "it came back");

  // Thrown down, pressed beside, and by Escape.
  await finger.down(from);
  await finger.flick({ ...from, y: 700 }, 80);
  await gone();
  await hold();
  await finger.tap({ x: width / 2, y: 100 });
  await gone();
  await hold();
  await app.page.keyboard.press("Escape");
  await gone();
  assert.deepEqual(await finger.resting(LATEST), at, "the messages beneath scrolled");
}

/** Report message in the sheet of another member's message (the seed's newest is `other`'s), which
 *  opens the report dialog in the sheet's place; the sheet of the reader's own message, `own`,
 *  offers none. */
async function reporting(app, finger, own) {
  const report = said("Report message");
  const held = async (message) => {
    await finger.hold(await finger.resting(message));
    await app.find(said(ACTIONS), "Dialog");
    await finger.up();
    await finger.resting(said("Reply"), "Button");
  };
  await held(LATEST);
  await finger.press(report, "Button");
  await app.gone(said(ACTIONS), "Dialog");
  await app.find(said("Report this message"), "Dialog");
  await app.shot("reporting");
  await app.page.keyboard.press("Escape");
  await app.gone(said("Report this message"), "Dialog");
  await held(own);
  await app.find(said("Copy text"), "Button");
  assert.deepEqual((await app.tree()).all(report, "Button"), [], "the reader's own is reported");
  await app.page.keyboard.press("Escape");
  await app.gone(said(ACTIONS), "Dialog");
}

/** The raised hand each skin tone is named by, in no tone and in each. */
const HAND = /^\u{270B}\p{Emoji_Modifier}?$/u;

/** Where in `bounds` ink is drawn on the ground at its end, along three rows of pixels through its
 *  middle: `[first, last]` in pixels from its start, or `null` where none is. */
async function inked(app, bounds) {
  const columns = Math.floor(bounds.width);
  const points = [0.4, 0.5, 0.6].flatMap((y) =>
    Array.from({ length: columns }, (_, x) => [(x + 0.5) / columns, y]),
  );
  const drawn = await app.colours(bounds, points);
  const ground = drawn[Math.floor(columns * 1.5) - 3];
  const ink = new Set();
  drawn.forEach((colour, at) => {
    if (colour.some((channel, c) => Math.abs(channel - ground[c]) > 64)) {
      ink.add(at % columns);
    }
  });
  return ink.size === 0 ? null : [Math.min(...ink), Math.max(...ink)];
}

/** The six skin tones of a sheet's picker, each a finger button 36px across and 8px from the
 *  next, so their touch areas do not overlap; the one in no tone, pressed again, puts them away.
 *  Where the search field has `room` for its icon and whole placeholder beside them it keeps both
 *  whole, and where it has not the six lie over it; either way the field stays where it was, and
 *  nothing beneath moves. */
async function toned(app, finger, page, room) {
  const hands = async () => (await app.tree()).all(HAND, "Button");
  const search = async () => (await app.find(said("Search emoji"))).bounds;
  const first = async () => (await app.find(/^grinning face$/)).bounds;
  const [field, below] = [await search(), await first()];
  // Inside the field's border and padding, where its icon and placeholder are drawn.
  const inside = { ...field, x: field.x + 2, width: field.width - 4 };
  const words = await inked(app, inside);
  assert.ok(words !== null, "the search field's icon and placeholder are drawn");
  await finger.press("\u{270B}", "Button");
  await app.until(async () => (await hands()).length === 6, "the six skin tones");
  await app.shot(`${page}-tones`);
  const six = (await hands()).map(({ bounds }) => bounds).sort((a, b) => a.x - b.x);
  for (const { width, height } of six) {
    assert.deepEqual([width, height].map(Math.round), [36, 36], "a skin tone's size");
  }
  for (let at = 1; at < six.length; at++) {
    const between = six[at].x - (six[at - 1].x + six[at - 1].width);
    assert.equal(Math.round(between), 8, "the room between two skin tones");
  }
  assert.deepEqual(await first(), below, "the emoji beneath the search moved");
  const open = await search();
  const over = six[0].x < open.x + open.width && six[5].x + six[5].width > open.x;
  if (room) {
    assert.ok(!over, "the skin tones lie over a search field with room beside them");
    assert.deepEqual(
      await inked(app, { ...inside, width: open.width - 4 }),
      words,
      "the search field's icon and placeholder are not drawn whole beside the skin tones",
    );
  } else {
    assert.ok(over, "the skin tones squeeze a search field without the room beside them");
    assert.deepEqual(open, field, "the search field beneath the skin tones moved");
  }
  await finger.press("\u{270B}", "Button");
  await app.until(async () => (await hands()).length === 1, "the skin tones put away");
}

/** The picker of a reaction to the newest message, opened from its sheet in that sheet's place. */
async function reacting(app, finger) {
  await finger.hold(await finger.resting(LATEST));
  await finger.up();
  await finger.resting(said("Reply"), "Button");
  await finger.tap((await topmost(app, "Add a reaction")).middle);
  await app.gone(said("Reply"), "Button");
}

/** An emoji picked for a reaction, from a sheet of them in the place of the message's. */
async function picked(app, finger, page) {
  await reacting(app, finger);
  const emoji = await app.find(/^grinning face$/);
  await finger.resting(/^grinning face$/);
  await app.shot(`${page}-picker`);
  const { focused } = await app.tree();
  assert.notEqual(focused?.role, "TextInput", "its search raised the keyboard");
  // Whole emoji across the sheet, as far from one edge as from the other.
  const row = (await app.tree()).nodes.filter(
    ({ role, bounds }) =>
      role === emoji.role && bounds?.y === emoji.bounds.y && bounds.height === emoji.bounds.height,
  );
  const left = Math.min(...row.map(({ bounds }) => bounds.x));
  const right = width - Math.max(...row.map(({ bounds }) => bounds.x + bounds.width));
  assert.ok(left >= 0 && Math.abs(left - right) <= 1, `${left} before the emoji, ${right} after`);
  assert.ok(left + right < emoji.bounds.width, "room for another emoji was left empty");
  await toned(app, finger, page, false);
  await finger.press(/^grinning face$/);
  await app.gone(/./, "Dialog");
  await app.find(/😀/, "Button");
}

/** The pickers of a poll's options and of a status, each a sheet over the dialog it is chosen in,
 *  which is there again once it is. */
async function chosen(app, finger) {
  const over = async (dialog, button) => {
    await finger.resting(button, "Button");
    const { bounds } = await app.find(button, "Button");
    await finger.press(button, "Button");
    await finger.press(/^grinning face$/);
    await app.gone(/^grinning face$/);
    await finger.resting(dialog, "Dialog");
    const shares = Array.from({ length: 16 }, (_, at) => (at + 0.5) / 16);
    const points = shares.flatMap((x) => shares.map((y) => [x, y]));
    // The glyph it was is drawn in the ink's one colour and shades between; an emoji's yellow is
    // bright red and green, and little blue.
    const drawn = await app.colours(bounds, points);
    assert.ok(
      drawn.some(([red, green, blue]) => red > 200 && green > 150 && blue < 120),
      `${button} shows no emoji`,
    );
    await app.shot(dialog.replace(" ", "-"));
    await app.page.keyboard.press("Escape");
  };
  await finger.press(/^Add a file or a poll/, "Button");
  await finger.press(/poll/i, "MenuItem");
  await over("New poll", "Choose an emoji for option 1");
  await app.gone("New poll", "Dialog");
  await finger.press("Back to channels", "Button");
  await finger.press("Edit profile", "Button");
  await over("Your profile", "Choose a status emoji");
  await app.gone(/./, "Dialog");
}

/** Enter writes a line, which only the button sends. */
async function written(app, finger, text) {
  await finger.press(said("Message"), "MultilineTextInput");
  await app.page.keyboard.type(text);
  await app.page.keyboard.press("Enter");
  await app.page.keyboard.type("beneath");
  await app.page.waitForTimeout(500);
  await app.shot("written");
  const lines = `${text}\nbeneath`;
  assert.deepEqual((await app.tree()).all(text, "Label"), [], "Enter sent it");
  const hint = await app.page.evaluate(() => document.activeElement?.getAttribute("enterkeyhint"));
  assert.equal(hint, "enter", "what the phone's keyboard calls its Enter");
  await finger.press(said("Send"), "Button");
  await app.find(lines, "Label");
  await app.shot("sent");
}

export default async function touching({ signed_in }) {
  const pages = {
    still: {},
    mirrored: { locale: "ar-XB" },
    moving: { reducedMotion: "no-preference" },
  };
  for (const [name, context] of Object.entries(pages)) {
    const app = await signed_in("/", { ...PHONE, ...context });
    const finger = await Finger.on(app);
    await finger.press(/^general/, "Link");
    await sheeted(app, finger, name);
    if (name !== "moving") {
      await picked(app, finger, name);
    }
    if (name === "still") {
      await written(app, finger, "above");
      await reporting(app, finger, "above\nbeneath");
      await chosen(app, finger);
      // A touch screen wide enough for the search field beside the six skin tones.
      await app.page.setViewportSize({ width: WIDE, height });
      await finger.press(/^general/, "Link");
      await reacting(app, finger);
      await finger.resting(/^grinning face$/);
      await toned(app, finger, "wide", true);
      await app.page.keyboard.press("Escape");
      await app.gone(/./, "Dialog");
    }
    assert.deepEqual(app.errors, [], name);
  }
}
