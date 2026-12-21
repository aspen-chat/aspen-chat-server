// A call of more people than a page of it holds, on a phone held upright: the pages of people
// turned by a finger, the keys, and a sideways wheel, one page a gesture however busy the page is,
// with a dot for each and the status saying which; the last page's people leaving under whoever
// reads it; more people than are drawn, counted; all of it right to left; and a group DM's call,
// its pages holding whom it rings.

import assert from "node:assert/strict";
import { audited } from "../audit.mjs";
import { api_of, noting, with_devices } from "../calls.mjs";
import { fill, gather } from "../crowd.mjs";
import { said } from "../driver.mjs";
import { Finger, PHONE } from "../touch.mjs";

const { width } = PHONE.viewport;

/** How many tiles a page holds, and the most of a call drawn. */
const PER_PAGE = 4;
const MOST_DRAWN = 24;

/** What the status says: page `at` of `count`, from 1. */
const saying = (at, count) => said(`Page ${at} of ${count}`);

const statuses = async (app) =>
  (await app.tree())
    .all(/./, "Status")
    .map(({ name }) => name)
    .filter((name) => /\d+\P{L}+\p{L}+\P{L}+\d+/u.test(name));

/** The page shown is `at` of `count`, as the status says, and the dots do: one for each page, the
 *  filled one its own, counted from the inline start. */
async function shows(app, at, count, mirrored = false) {
  await app.find(saying(at, count), "Status");
  await app.until(
    async () => (await dots(app)).join() === expected(at, count, mirrored).join(),
    async () => `dot ${at} of ${count} to be the one filled`,
  );
}

const expected = (at, count, mirrored) => {
  const row = Array.from({ length: count }, (_, dot) => (dot + 1 === at ? "filled" : "faint"));
  return mirrored ? row.reverse() : row;
};

/** The dots drawn at the foot of the call, from the left: each 6 pixels wide and 6 from the next,
 *  about the middle. */
async function dots(app) {
  const status = (await app.tree()).nodes.find(
    ({ role, name }) => role === "Status" && /\d/.test(name ?? ""),
  );
  const count = Number(/(\d+)\P{N}*$/u.exec(status.name)[1]);
  const row = { x: 0, y: status.middle.y - 3, width, height: 6 };
  const middles = Array.from({ length: count }, (_, dot) => {
    const x = width / 2 + (dot - (count - 1) / 2) * 12;
    return [x / width, 0.5];
  });
  const [ground, ...drawn] = await app.colours(row, [[0.01, 0.5], ...middles]);
  const far = (colour) => Math.max(...colour.map((part, at) => Math.abs(part - ground[at])));
  const most = Math.max(...drawn.map(far));
  assert.ok(Math.min(...drawn.map(far)) > 10, `a dot is not drawn: ${drawn.join("; ")}`);
  return drawn.map((colour) => (far(colour) === most ? "filled" : "faint"));
}

/** The names of the people on the page shown, in their order, and where each one's tile is. */
async function people(app) {
  return (await app.tree()).nodes.filter(
    ({ role, name, middle, bounds }) =>
      role === "ListItem" && name && middle.x > 0 && middle.x < width && bounds.height > 60,
  );
}

const names = async (app) => (await people(app)).map(({ name }) => name);

/** Waits for the page shown to hold just `wanted`. */
const holds = (app, wanted) =>
  app.until(
    async () => (await names(app)).join() === wanted.join(),
    `the page to hold ${wanted.join(", ")}`,
  );

/** Keeps the page from hearing or drawing anything for `ms`. */
const keep_busy = (app, ms) =>
  app.page.evaluate((ms) => {
    const until = performance.now() + ms;
    while (performance.now() < until);
  }, ms);

export default async function crowding({ open, launch_own, directory, origin }) {
  const browser = await launch_own(with_devices(directory));
  const [{ name }, ...crowd] = await gather(browser, origin, MOST_DRAWN);
  const app = await open({ init: noting, ...PHONE }, browser);
  const api = api_of(app);
  await app.sign_in(name);
  const finger = await Finger.on(app);
  const channel = await (async () => {
    await finger.press("lobby", "Link");
    await app.find("Voice connected", "Status");
    return new URL(app.page.url()).pathname.split("/").pop();
  })();
  const pages = (await app.find("Pages of the call", "List")).bounds;
  const y = pages.y + pages.height / 2;
  const called = crowd.map((person) => person.name);
  const focus = async () => {
    const { id } = (await app.tree()).nodes.find(
      ({ role, bounds }) => role === "List" && bounds.width === pages.width,
    );
    await app.page.evaluate((id) => document.getElementById(`node-${id}`).focus(), id);
  };

  // As many as a page holds have no dots; one more makes a page of their own.
  await fill(crowd.slice(0, PER_PAGE - 1), channel);
  await holds(app, [name, ...called.slice(0, 3)]);
  assert.deepEqual(await statuses(app), []);
  for (const { bounds } of await people(app)) {
    assert.ok(bounds.width > pages.width / 2 - 24, "two tiles fill the page's width");
    assert.ok(bounds.height > pages.height / 2 - 24, "two tiles fill the page's height");
  }
  await fill(crowd.slice(3, 4), channel);
  await shows(app, 1, 2);
  await holds(app, [name, ...called.slice(0, 3)]);
  await finger.drag({ x: 340, y }, { x: 60, y }, 300);
  await shows(app, 2, 2);
  await holds(app, [called[3]]);
  assert.deepEqual(await audited(app, "second-page"), []);

  // They leave, and with them the page being read.
  await crowd[3].leave();
  await holds(app, [name, ...called.slice(0, 3)]);
  await app.until(async () => (await statuses(app)).length === 0, "one page to have no dots");

  // Of three pages the last goes, and the one before it is shown.
  await fill(crowd.slice(3, 8), channel);
  await shows(app, 1, 3);
  await focus();
  await app.page.keyboard.press("End");
  await shows(app, 3, 3);
  await holds(app, [called[7]]);
  await crowd[7].leave();
  await shows(app, 2, 2);
  await holds(app, called.slice(3, 7));

  // One more than are drawn is counted, under every page.
  await fill(crowd.slice(7), channel);
  await shows(app, 2, 6);
  await app.find("and 1 more");
  assert.deepEqual(await audited(app, "crowded"), []);
  await app.page.keyboard.press("End");
  await shows(app, 6, 6);
  await holds(app, called.slice(19, 23));
  await crowd[23].leave();
  await app.gone("and 1 more");
  await shows(app, 6, 6);

  await turned(app, finger, y, focus);

  // Right to left the next page is at the left, and so are its people and its dot.
  await api("PATCH", "/users/@me/preferences", { language: "ar-XB" });
  await app.gone("Pages of the call", "List");
  await turned(app, finger, y, focus, true);
  await app.page.keyboard.press("Home");
  await shows(app, 1, 6, true);
  const [first, second, third, fourth] = await people(app);
  assert.ok(first.middle.x > second.middle.x, "a row of people begins at the right");
  assert.ok(third.middle.x > fourth.middle.x && third.middle.y > first.middle.y);
  assert.deepEqual(await audited(app, "right-to-left"), []);
  await api("PATCH", "/users/@me/preferences", { language: "automatic" });
  await app.find("Pages of the call", "List");
  await app.click("Leave call", "Button");
  await app.gone("Leave call", "Button");
  await Promise.all(crowd.slice(0, 23).map((person) => person.leave()));

  // A group DM's call rings everyone in it, each a tile until they join, or decline and go.
  const rung = crowd.slice(0, 5);
  const dm = await api("POST", "/users/@me/dms", { recipients: rung.map(({ id }) => id) });
  await app.goto(`/dms/${dm.id}`);
  await app.click("Start a call", "Button");
  await app.find("Voice connected", "Status");
  await shows(app, 1, 2);
  const ringing = async () =>
    (await people(app)).filter(({ aria }) => aria.description === "Ringing").length;
  assert.equal(await ringing(), 3);
  // A DM's messages take the rest of the screen, so its pages are shorter.
  const { middle } = (await people(app))[0];
  assert.deepEqual(await audited(app, "ringing"), []);
  await finger.drag({ x: 340, y: middle.y }, { x: 60, y: middle.y }, 300);
  await shows(app, 2, 2);
  await app.until(async () => (await ringing()) === 2, "the last two to be ringing");
  const [last, before] = (await names(app)).reverse();
  const person = (called) => rung.find(({ name }) => name === called);
  // Whoever answers goes before those still rung.
  await person(last).join(dm.id);
  await app.until(
    async () => !(await names(app)).includes(last),
    `${last} to be on the first page`,
  );
  assert.equal(await ringing(), 2);
  await person(before).decline(dm.id);
  await app.until(async () => (await ringing()) === 1, `${before} to be rung no more`);
  await shows(app, 2, 2);
  const [alone] = await names(app);
  await person(alone).decline(dm.id);
  await app.until(async () => (await statuses(app)).length === 0, "one page to have no dots");
  assert.deepEqual((await names(app)).slice(0, 2), [name, last]);
  assert.equal(await ringing(), 2);
  assert.deepEqual(await audited(app, "answered"), []);
  await person(last).leave();
  assert.deepEqual(app.errors, []);
}

/** Every way the six pages turn. `mirrored` turns each across. */
async function turned(app, finger, y, focus, mirrored = false) {
  const at = (x) => ({ x: mirrored ? width - x : x, y });
  const [onward, back] = mirrored ? ["ArrowLeft", "ArrowRight"] : ["ArrowRight", "ArrowLeft"];
  const page = (number) => shows(app, number, 6, mirrored);
  await focus();
  await app.page.keyboard.press("Home");
  await page(1);
  await app.page.keyboard.press(back);
  await page(1);
  await app.page.keyboard.press(onward);
  await page(2);
  await app.page.keyboard.press(onward);
  await page(3);
  await app.page.keyboard.press(back);
  await page(2);

  // The page after comes from the inline end, under the finger.
  const [tile] = await people(app);
  await finger.down(at(300));
  await finger.move(at(200));
  await app.until(async () => {
    const now = (await app.tree()).all(tile.name, "ListItem")[0].bounds.x;
    return Math.abs(now - tile.bounds.x - (mirrored ? 100 : -100)) <= 2;
  }, "the page to be 100 pixels along under the finger");
  await finger.move(at(60));
  await finger.let_go();
  await page(3);
  await finger.throw(at(100), at(200));
  await page(2);

  // A wheel turns one page a gesture, though half of it is heard late.
  await app.page.mouse.move(width / 2, y);
  const rests = () => app.page.waitForTimeout(500);
  const wheel = (by) => app.page.mouse.wheel(mirrored ? -by : by, 0);
  await wheel(150);
  await page(3);
  await rests();
  const sent = [];
  for (let event = 0; event < 20; event += 1) {
    if (event === 4) {
      sent.push(keep_busy(app, 500));
    }
    sent.push(wheel(60));
    await finger.wait(16);
  }
  await Promise.all(sent);
  await rests();
  await page(4);
  await wheel(-150);
  await page(3);
}
