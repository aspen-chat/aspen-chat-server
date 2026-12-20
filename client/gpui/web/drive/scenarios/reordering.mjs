// The rows a finger puts in another order: held, a community of the rail, a channel of the list, and
// a row of a community's Layout are carried to their new places, and what a finger carries to an
// edge scrolls what is under it. A finger that is not held scrolls, and one held and let go of
// where it was changes nothing and opens no menu. The mouse drags a row as soon as it moves.

import assert from "node:assert/strict";
import { api_of } from "../calls.mjs";
import { said } from "../driver.mjs";
import { Finger, PHONE } from "../touch.mjs";

/** Near the foot of the channel list, which the reader's own row is beneath. */
const FOOT = 756;
/** As many as an account with one may make at once. */
const COMMUNITIES = ["Maple", "Birch"];
const SHELF = "Shelf";
/** What is in the shelf, and what is in no category: more than a phone's screen holds. */
const SHELVED = ["inside-1", "inside-2"];
const LOOSE = Array.from({ length: 22 }, (_, at) => `loose-${String(at + 1).padStart(2, "0")}`);

/** A row's own name begins what it is called, which says too what is unread in it. */
const row = (name) => new RegExp(`^${name}\\b`);

/** Of `names`, those drawn as links or listed, from the top of the screen down. */
async function order(app, names) {
  const { nodes } = await app.tree();
  return nodes
    .filter(({ role, name }) => role === "Link" && names.some((each) => row(each).test(name)))
    .sort((one, other) => one.bounds.y - other.bounds.y)
    .map(({ name }) => names.find((each) => row(each).test(name)));
}

/** `names` with `moved` right after `target`, or right before it. */
function placed(names, moved, target, after = true) {
  const rest = names.filter((name) => name !== moved);
  rest.splice(rest.indexOf(target) + (after ? 1 : 0), 0, moved);
  return rest;
}

/** Where in the row `name` a finger comes to: `share` of the way down it. */
async function in_row(app, name, share, role = "Link") {
  const { bounds } = await app.find(row(name), role);
  return { x: bounds.x + bounds.width / 2, y: bounds.y + bounds.height * share };
}

async function no_menu(app, what) {
  const menus = (await app.tree()).nodes.filter(({ role }) => /^Menu/.test(role));
  assert.deepEqual(menus, [], `${what} opened a menu`);
}

/** Holds the row `name` and carries it to `share` of the way down the row `target`. */
async function carry(app, finger, name, target, share, shot, role = "Link") {
  await finger.hold(await finger.resting(row(name), role));
  await no_menu(app, `a finger held on ${name}`);
  await finger.move(await in_row(app, target, share, role), 300);
  if (shot) {
    await app.shot(shot);
  }
  await finger.let_go();
}

/** The channels of the community as the deployment has them, in order, by their categories. */
async function stored({ api, community }) {
  const { included } = await api("GET", `/communities/${community}?include=channels`);
  return included.channels.sort((one, other) => one.sortIndex - other.sortIndex);
}

async function channels(app, finger, made, page) {
  const listed = () => order(app, LOOSE);
  const is = (wanted, what) =>
    app.until(
      async () => JSON.stringify(await listed()) === JSON.stringify(wanted),
      async () => `${what}: ${wanted} where there is ${await listed()}`,
    );
  const before = await listed();
  const [first, , third] = before;

  // Held and let go of: no tap, no menu, no move.
  const path = app.page.url();
  await finger.hold(await finger.resting(row(first), "Link"));
  await no_menu(app, "a held finger");
  await finger.up();
  await app.page.waitForTimeout(300);
  assert.deepEqual(await listed(), before, "held in place");
  assert.equal(app.page.url(), path, "a held finger opened the channel");

  // Not held, it scrolls.
  const { y } = await finger.resting(row(first), "Link");
  await finger.drag(await in_row(app, before[8], 0.5), await in_row(app, before[2], 0.5));
  assert.ok((await finger.resting(row(first), "Link")).y < y - 60, "a quick finger did not scroll");
  assert.deepEqual(await listed(), before, "scrolled");
  await finger.drag(await in_row(app, before[8], 0.5), { x: 200, y: FOOT });
  assert.equal((await finger.resting(row(first), "Link")).y, y, "scrolled back");

  // Past others of its group, the line showing where it would be.
  await carry(app, finger, first, third, 0.8, `${page}-channel`);
  const moved = placed(before, first, third);
  await is(moved, "dropped further down");

  // To the foot of the list, it scrolls until its end.
  await finger.hold(await finger.resting(row(first), "Link"));
  const last = moved.at(-1);
  await finger.move({ x: 200, y: FOOT }, 300);
  const where = () => app.find(row(last), "Link").then(({ bounds }) => bounds.y + bounds.height);
  let at = await where();
  await app.until(async () => {
    const now = await where();
    const still = now === at && now < FOOT + 12;
    at = now;
    await finger.wait(100);
    return still;
  }, "the list to scroll to its end under what is carried");
  await app.shot(`${page}-edge`);
  await finger.move(await in_row(app, last, 0.8), 200);
  await finger.let_go();
  const ended = placed(moved, first, last);
  await is(ended, "dropped at the end");

  // Into the category, whose channels are at the end of the list.
  await carry(app, finger, first, SHELVED[1], 0.2, `${page}-into`);
  const parent = async () => (await stored(made)).find(({ name }) => name === first).parentCategory;
  await app.until(async () => (await parent()) === made.shelf, `${first} to be in ${SHELF}`);
  assert.deepEqual(await order(app, [...SHELVED, first]), [SHELVED[0], first, SHELVED[1]]);
  // And out of it again.
  await carry(app, finger, first, last, 0.8);
  await app.until(async () => (await parent()) === null, `${first} to be out of ${SHELF}`);
  await is(ended, "dropped out of the category");
  const names = (await stored(made))
    .filter(({ parentCategory }) => parentCategory === null)
    .map(({ name }) => name);
  assert.deepEqual(
    names.filter((name) => LOOSE.includes(name)),
    ended,
    "as it is stored",
  );
  // Back to the top, at rest: a touch while the list coasts would only stop it.
  await finger.drag({ x: 200, y: 200 }, { x: 200, y: FOOT });
}

async function rail(app, finger, page) {
  const listed = () => order(app, COMMUNITIES);
  const before = await listed();
  await carry(app, finger, before[0], before[1], 0.9, `${page}-rail`);
  const wanted = [before[1], before[0]];
  await app.until(
    async () => JSON.stringify(await listed()) === JSON.stringify(wanted),
    `${before[0]} after ${before[1]}`,
  );
  await no_menu(app, "a carried community");
}

/** In the community's settings, whose list has rows of its own. */
async function layout(app, finger, made, page) {
  await finger.press(said("Community settings"), "Button");
  await finger.press(said("Layout"), "Tab");
  const [first, second] = (await stored(made))
    .filter(({ parentCategory }) => parentCategory === null)
    .map(({ name }) => name)
    .filter((name) => LOOSE.includes(name));
  const listed = async () =>
    (await app.tree()).nodes
      .filter(({ role, name }) => role === "ListItem" && LOOSE.some((each) => row(each).test(name)))
      .map(({ name }) => name);
  await carry(app, finger, first, second, 0.8, `${page}-layout`, "ListItem");
  await app.until(async () => {
    const now = await listed();
    return now.indexOf(second) < now.indexOf(first);
  }, `${first} after ${second} in Layout`);
  await app.page.keyboard.press("Escape");
  await app.gone(said("Layout"), "Tab");
}

export default async function reordering({ signed_in }) {
  const app = await signed_in(null, PHONE);
  const api = api_of(app);
  await app.goto("/");
  await app.find(/^general/, "Link");
  const ids = [];
  for (const name of COMMUNITIES) {
    ids.push((await api("POST", "/communities", { name })).id);
  }
  const [community] = ids;
  const { id: shelf } = await api("POST", `/communities/${community}/categories`, {
    name: SHELF,
    sortIndex: 0,
  });
  const add = (name, sortIndex, parentCategory = null) =>
    api("POST", "/channels", { community, name, sortIndex, parentCategory, ty: "text" });
  for (const [at, name] of LOOSE.entries()) {
    await add(name, at);
  }
  for (const [at, name] of SHELVED.entries()) {
    await add(name, at, shelf);
  }
  const made = { api, community, shelf };

  const all = async (on, page) => {
    const finger = await Finger.on(on);
    await finger.press(row(COMMUNITIES[0]), "Link");
    for (const name of COMMUNITIES) {
      await on.find(row(name), "Link");
    }
    await on.find(row(LOOSE[0]), "Link");
    await rail(on, finger, page);
    await channels(on, finger, made, page);
    await layout(on, finger, made, page);
    const shown = [await order(on, LOOSE), await order(on, COMMUNITIES)];
    await on.goto("/");
    await on.find(row(COMMUNITIES[0]), "Link");
    await finger.press(row(COMMUNITIES[0]), "Link");
    await on.find(row(LOOSE[0]), "Link");
    assert.deepEqual([await order(on, LOOSE), await order(on, COMMUNITIES)], shown, "read again");
  };
  await all(app, "still");
  // The mouse's own drag, which begins as it moves.
  const mouse = await signed_in();
  await mouse.click(row(COMMUNITIES[0]), "Link");
  await mouse.find(row(LOOSE[0]), "Link");
  const [first, second] = await order(mouse, LOOSE);
  const { x, y } = await in_row(mouse, first, 0.5);
  await mouse.page.mouse.move(x, y);
  await mouse.page.mouse.down();
  await mouse.page.mouse.move(x, y + 12, { steps: 3 });
  const to = await in_row(mouse, second, 0.8);
  await mouse.page.mouse.move(to.x, to.y, { steps: 3 });
  await mouse.shot("by-mouse");
  await mouse.page.mouse.up();
  await mouse.until(
    async () => (await order(mouse, LOOSE))[0] === second,
    `${first} after ${second}`,
  );
  await mouse.close();

  const moving = await signed_in("/", { ...PHONE, reducedMotion: "no-preference" });
  await all(moving, "moving");
  await moving.close();

  const speak = (language) => api("PATCH", "/users/@me/preferences", { language });
  await speak("ar-XB");
  await app.gone(/^Settings$/, "Button");
  await all(app, "mirrored");
  await speak("automatic");
  for (const id of ids) {
    await api("DELETE", `/communities/${id}`);
  }
  assert.deepEqual([...app.errors, ...mouse.errors, ...moving.errors], []);
}
