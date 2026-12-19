// The message list under a finger, as `message-list/scrolling.md` and `message-list/tests.md` have
// it: nothing moves before the finger has gone the slop, and then the list moves by exactly what
// the finger went past it; a drag presses nothing; a touch that stops a coasting list is only a
// stop; a finger dragging back through 600 messages moves the view by its own distance alone and
// never comes to the top of what is loaded; and a finger that brings the list to its latest
// message pins it there.

import assert from "node:assert/strict";
import { api_of } from "../calls.mjs";
import { Hand, PHONE } from "../fingers.mjs";
import { COUNT, moves, serve_history, tops } from "../history.mjs";

/** How far a finger goes before it drags (`GestureTuning::touch_slop`). */
const SLOP = 8;
/** Between the header and the composer. */
const VIEW = { x: 0, y: 60, width: PHONE.viewport.width, height: 700 };
const X = 200;
/** How far the finger moves at each step of the long drag, and how many it takes. */
const STEP = 24;
const STEPS = 900;

/** Asserts that everything in view in both moved `distance`, or that nothing did. */
function moved(before, after, distance, what) {
  const each = moves(before, after);
  assert.ok(each.length > 0, `${what}: nothing in view stayed in view`);
  const stray = each.filter((by) => Math.abs(by - distance) > 1);
  assert.deepEqual(stray, [], `${what}: moved, not ${distance}`);
}

/** The phone in the empty channel at `path`, its history served in place of nothing. */
async function in_history(signed_in, path, like, options) {
  const app = await signed_in(null, PHONE);
  const read = await serve_history(app, path.split("/").at(-1), like, options);
  const api = api_of(app);
  await app.goto(path);
  await app.find(/^600: /);
  // The pictures already in view have settled.
  await app.page.waitForTimeout(2_000);
  return { app, api, read, hand: await Hand.over(app) };
}

/** A first move within the slop moves nothing, and one past it moves the view by what is past. */
async function slop({ app, hand }) {
  const before = await tops(app, VIEW);
  await hand.down({ x: X, y: 200 });
  await hand.move({ x: X, y: 200 + SLOP - 1 });
  moved(before, await tops(app, VIEW), 0, "within the slop");
  await hand.move({ x: X, y: 220 });
  moved(before, await tops(app, VIEW), 20 - SLOP, "a first move of 20 pixels");
  await hand.move({ x: X, y: 200 });
  await hand.wait(150);
  await hand.up();
}

/** Back through the history, a step at a time, the finger lifted and brought back to the top
 *  whenever it nears the bottom. */
async function dragging_back({ app, hand, read }) {
  const [top, bottom] = [VIEW.y + 40, VIEW.y + VIEW.height - 40];
  let y = top;
  let last;
  const take = async () => {
    y = top + 20;
    await hand.down({ x: X, y: top });
    await hand.move({ x: X, y });
    last = await tops(app, VIEW);
  };
  await take();
  for (let step = 0; step < STEPS; step += 1) {
    if (y + STEP > bottom) {
      // At rest before it lifts, or it would throw the list.
      await hand.wait(150);
      await hand.up();
      const resting = await tops(app, VIEW);
      await hand.wait(300);
      moved(resting, await tops(app, VIEW), 0, `resting before step ${step}`);
      await take();
      continue;
    }
    y += STEP;
    await hand.move({ x: X, y });
    const now = await tops(app, VIEW);
    moved(last, now, STEP, `step ${step}`);
    const waits = read.oldest > 1 && now.has(read.oldest) && now.get(read.oldest) > VIEW.y;
    assert.ok(!waits, `step ${step}: the top of what was loaded came into view`);
    last = now;
  }
  await hand.wait(150);
  await hand.up();
  const reached = Math.min(...last.keys());
  console.log(`  dragged back to message ${reached} of ${COUNT}`);
  assert.ok(reached < COUNT - 80, `the finger only reached message ${reached}`);
}

/** Flicked toward the latest until the list comes to its end, it stays there as more arrives. */
async function pinned({ app, api, hand }, channel) {
  await hand.tap_on("Jump to latest", "Button");
  await app.until(async () => (await tops(app, VIEW)).has(COUNT), "the latest message");
  await hand.drag({ x: X, y: 200 }, { x: X, y: 500 }, { rests: true });
  const away = await tops(app, VIEW);
  await api("POST", `/channels/${channel}/messages`, { content: "601: while away" });
  await hand.wait(1_000);
  moved(away, await tops(app, VIEW), 0, "a message arriving while the reader is up in history");
  // Brought to rest there as well as thrown there, faster than the list has left to go.
  for (const [way, rests] of [
    ["thrown", false],
    ["brought", true],
  ]) {
    for (let flick = 0; flick < 3; flick += 1) {
      await hand.drag({ x: X, y: 600 }, { x: X, y: 200 }, { steps: 6, rests });
      await hand.wait(600);
    }
    const last = Math.max(...(await tops(app, VIEW)).keys());
    await api("POST", `/channels/${channel}/messages`, {
      content: `${last + 1}: ${way} to the end`,
    });
    await app.until(
      async () => (await tops(app, VIEW)).has(last + 1),
      `what arrives at the end the list was ${way} to`,
    );
    // Clear of the end once more.
    await hand.drag({ x: X, y: 200 }, { x: X, y: 300 }, { steps: 4, rests: true });
  }
}

/** Over a history of long links: stopping a throw opens none, dragging from one opens none,
 *  pressing the pill over one opens none, and a tap once the list rests opens what is there. */
async function only_a_stop({ app, hand }) {
  const opened = [];
  await app.context.route("https://example.com/**", (route) => route.abort());
  app.context.on("page", (page) => opened.push(page.url()));
  const at = { x: X, y: 400 };

  await hand.drag({ x: X, y: 300 }, { x: X, y: 420 }, { rests: true });
  for (let throwing = 0; throwing < 5; throwing += 1) {
    await hand.drag({ x: X, y: 250 }, { x: X, y: 600 }, { steps: 6 });
    let last = await tops(app, VIEW);
    await app.until(async () => {
      const each = moves(last, (last = await tops(app, VIEW)));
      return each.some((by) => by > 5);
    }, "the list to coast once it was thrown");
    await hand.down(at);
    const caught = await tops(app, VIEW);
    await hand.wait(700);
    // Held long past a long press, it is still only a stop.
    moved(caught, await tops(app, VIEW), 0, "held still under the finger that stopped it");
    await hand.up();
    await hand.wait(300);
    moved(caught, await tops(app, VIEW), 0, "once the finger that stopped it lifts");
  }
  // The pill lies over a link too, and pressing it presses that alone.
  for (let up = 0; up < 8; up += 1) {
    await hand.drag({ x: X, y: 150 }, { x: X, y: 700 }, { rests: true });
  }
  await hand.tap_on("Jump to latest", "Button");
  await app.until(async () => (await tops(app, VIEW)).has(COUNT), "the latest message");
  await app.gone("Jump to latest", "Button");

  const sheets = (await app.tree()).nodes.filter(({ role }) => /Dialog|Menu/.test(role));
  assert.deepEqual(
    [opened, sheets.map(({ name }) => name)],
    [[], []],
    "more was pressed than the pill",
  );

  await hand.drag({ x: X, y: 300 }, { x: X, y: 420 }, { rests: true });
  await hand.tap(at);
  await app.until(() => opened.length > 0, "a tap once it rests to open the link there");
}

export default async function the_list_under_a_finger({ signed_in }) {
  const first = await signed_in();
  const shown = () => new URL(first.page.url()).pathname;
  await first.until(() => /channels/.test(shown()), "a channel to open");
  const like = shown().split("/").at(-1);
  await first.click("random", "Link");
  await first.until(() => !shown().endsWith(like), "the other channel");
  const path = shown();
  await first.close();

  const reading = await in_history(signed_in, path, like);
  await slop(reading);
  await dragging_back(reading);
  await reading.app.shot("dragged-back");
  await pinned(reading, path.split("/").at(-1));
  assert.deepEqual(reading.app.errors, []);

  const links = await in_history(signed_in, path, like, {
    content: (n) =>
      `${n}: https://example.com/${n}/${"a-long-way-round-the-reservoir/".repeat(12)}`,
  });
  await only_a_stop(links);
  await links.app.shot("stopped");
  assert.deepEqual(links.app.errors, []);
}
