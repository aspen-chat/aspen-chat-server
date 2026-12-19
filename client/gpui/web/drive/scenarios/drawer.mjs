// The member drawer under a finger: it follows one swiping toward the inline start across the
// channel, settles as it is thrown or past half, and follows one back; a finger moving mostly up
// or down, or over a wide code block with room left to scroll, is not its. In right-to-left layout
// the drawer is at the left, and all of it turns round.

import assert from "node:assert/strict";
import { Hand, PHONE } from "../fingers.mjs";
import { api_of } from "../calls.mjs";

/** How wide the drawer is on a phone 390 pixels across. */
const WIDTH = 320;
const { width, height } = PHONE.viewport;
/** Where the finger swipes, clear of the composer and the header. */
const Y = 400;

/** The drawer, the one dialog there is. */
const drawer = async (app) => (await app.tree()).nodes.find(({ role }) => role === "Dialog");

/** How much of the drawer is out, in pixels, as it is drawn now. */
async function out(app, mirrored) {
  const found = await drawer(app);
  if (!found) {
    return 0;
  }
  assert.equal(Math.round(found.bounds.width), WIDTH);
  return mirrored ? found.bounds.x + WIDTH : width - found.bounds.x;
}

/** Every way a finger draws the drawer out and puts it away. `mirrored` turns each across. */
async function follows(app, mirrored) {
  const hand = await Hand.over(app);
  const at = (x, y = Y) => ({ x: mirrored ? width - x : x, y });
  const shown = () => out(app, mirrored);
  const settles = (to, what) =>
    app.until(
      async () => Math.abs((await shown()) - to) < 1,
      `${what}: the drawer to be ${to} out`,
    );

  // The touch is heard before the frame that shows it is drawn.
  const near = (to, what) =>
    app.until(
      async () => Math.abs((await shown()) - to) <= 2,
      `the drawer to be ${to} out ${what}`,
    );

  // Up and down is the list's, though it wanders across.
  await hand.drag(at(300, 300), at(240, 420), { rests: true });
  assert.equal(await shown(), 0, "a finger that moved mostly down");
  // Back to the latest, which is the code the last check swipes over.
  await hand.drag(at(300, 200), at(300, 600), { rests: true });
  await hand.drag(at(300, 600), at(300, 200), { rests: true });
  await hand.drag(at(300, 600), at(300, 200), { rests: true });

  // Under the finger it is as far out as the finger has gone, and no further while it rests.
  await hand.down(at(350));
  await hand.move(at(344));
  assert.equal(await shown(), 0, "a finger within the slop");
  await hand.travel(at(344), at(250));
  await near(100, "under a finger 100 pixels from where it touched");
  await app.shot("under-a-finger");
  await hand.travel(at(250), at(230));
  await near(120, "under a finger 120 pixels from where it touched");
  // At rest short of half, it goes back.
  await hand.wait(150);
  await hand.move(at(230));
  await hand.up();
  await settles(0, "let go of short of half");

  // At rest past half, it stays.
  await hand.drag(at(370), at(190), { rests: true });
  await settles(WIDTH, "let go of past half");
  await app.shot("out");

  // Back toward the end, from over the list, it follows too; short of half it comes out again.
  await hand.down(at(200));
  await hand.travel(at(200), at(300));
  await near(WIDTH - 100, "put away under a finger");
  await hand.wait(150);
  await hand.move(at(300));
  await hand.up();
  await settles(WIDTH, "let go of with most of it out");
  // Over it, a finger up and down moves its list, not it.
  await hand.drag(at(250, 500), at(240, 300), { rests: true });
  assert.equal(await shown(), WIDTH);
  // Thrown, it goes though it has not gone far; here from over what it darkens.
  await hand.drag(at(20), at(90), { steps: 4 });
  await settles(0, "thrown away");

  // Thrown, it comes out too.
  await hand.drag(at(350), at(280), { steps: 4 });
  await settles(WIDTH, "thrown out");
  // A second finger breaks the swipe off, and it stays as it was.
  await hand.down(at(200));
  await hand.travel(at(200), at(380));
  await near(WIDTH - 180, "under the first finger");
  await hand.down(at(200, 700), 1);
  await settles(WIDTH, "a second finger");
  await hand.up(0);
  await hand.up();
  // A tap on what it darkens puts it away.
  await hand.tap(at(20, 700));
  await settles(0, "tapped beside");
}

/** Code wider than its block scrolls under the finger until it has no more to show, and only then
 *  does the drawer come out. */
async function leaves_code(app) {
  const hand = await Hand.over(app);
  const { y } = (await app.find(/^wider than any phone/, "Code")).middle;
  const swipe = (from, to) => hand.drag({ x: from, y }, { x: to, y }, { steps: 5, rests: true });
  await swipe(340, 240);
  assert.equal(await out(app), 0, "a finger over code with more to show");
  await app.shot("code-scrolled");
  for (let again = 0; again < 4; again += 1) {
    await swipe(370, 20);
  }
  await swipe(370, 100);
  await app.until(
    async () => (await out(app)) === WIDTH,
    "the drawer, once the code is at its end",
  );
}

export default async function swiping_the_drawer({ signed_in }) {
  const app = await signed_in("/", PHONE);
  const api = api_of(app);
  const hand = await Hand.over(app);
  await hand.tap_on(/^general/, "Link");
  await app.find(/\(59\)$/);
  const channel = new URL(app.page.url()).pathname.split("/").at(-1);
  await api("POST", `/channels/${channel}/messages`, {
    content: "```text\n" + "wider than any phone, ".repeat(6) + "\n```",
  });
  await app.find(/^wider than any phone/, "Code");
  await follows(app, false);
  await leaves_code(app);
  await hand.tap({ x: 20, y: 700 });
  await app.until(async () => (await out(app)) === 0, "the drawer to go");

  // Where the device does not reduce motion, what it slides to once let go of is the same.
  const moving = await signed_in(new URL(app.page.url()).pathname, {
    ...PHONE,
    reducedMotion: "no-preference",
  });
  await moving.find(/^wider than any phone/, "Code");
  await follows(moving, false);

  const speak = (language) => api("PATCH", "/users/@me/preferences", { language });
  await speak("ar-XB");
  await app.gone(/^Message #general/);
  await follows(app, true);
  await speak("automatic");
  for (const each of [app, moving]) {
    assert.deepEqual(each.errors, []);
  }
}
