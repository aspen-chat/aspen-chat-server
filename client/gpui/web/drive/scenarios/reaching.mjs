// What a mouse finds by hovering is shown outright where a finger is the only pointer, and a finger
// held where a right click opens a menu opens none.

import assert from "node:assert/strict";
import { Finger, PHONE } from "../touch.mjs";

/** Whether anything is drawn of what is named `name`, beside the ground it stands on. */
async function seen(app, name) {
  const { bounds } = await app.find(name, "Button");
  const shares = Array.from({ length: 24 }, (_, at) => (at + 0.5) / 24);
  const points = shares.flatMap((x) => shares.map((y) => [x, y]));
  const colours = await app.colours(bounds, points);
  return new Set(colours.map(String)).size > 1;
}

const OPTIONS = "Options for general";
const CATEGORY = "Shelf";
/** What a category's heading offers someone who may manage it. */
const OFFERED = [`Options for ${CATEGORY}`, `Who can use the ${CATEGORY} category`];

export default async function reaching({ signed_in }) {
  const mouse = await signed_in();
  await mouse.find(OPTIONS, "Button");
  await mouse.page.mouse.move(700, 350);
  assert.equal(await seen(mouse, OPTIONS), false, "a channel's options are shown to a mouse");
  const { x, y } = (await mouse.find(/^random/, "Link")).middle;
  await mouse.page.mouse.move(x, y);
  await mouse.until(() => seen(mouse, "Options for random"), "a pointed channel's options");

  const app = await signed_in("/", PHONE);
  const finger = await Finger.on(app);
  await app.until(() => seen(app, OPTIONS), "a channel's options on a phone");
  await finger.hold(await finger.resting(/^general/, "Link"));
  await app.shot("held");
  assert.deepEqual(
    (await app.tree()).nodes.filter(({ role }) => role === "Menu" || role === "MenuItem"),
    [],
    "a held finger opened a menu",
  );
  // It picked the row up, to carry it elsewhere (`reordering`), and opened nothing.
  await finger.up();
  await finger.press(/^general/, "Link");
  await finger.press("Back to channels", "Button");

  await finger.press("Add new…", "Button");
  await finger.press("Category", "Button");
  await finger.press("Category name", "TextInput");
  await app.page.keyboard.type(CATEGORY);
  await app.page.keyboard.press("Enter");
  for (const name of OFFERED) {
    await app.until(() => seen(app, name), `${name} on a phone`);
  }
  await app.shot("shown");
  await finger.press(OFFERED[0], "Button");
  await app.shot("options");
  await finger.press(/^Delete/, "MenuItem");
  await app.shot("asked");
  await finger.press(/^Delete/, "Button");
  await app.gone(OFFERED[0], "Button");
  assert.deepEqual([...mouse.errors, ...app.errors], []);
}
