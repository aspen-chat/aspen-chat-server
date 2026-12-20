// The pictures of a message over a phone's whole window, under its fingers (`ImageGallery.tsx`):
// they follow one that swipes and land on the one it was thrown toward or brought more than half
// way in, giving a little past the first and the last; two fingers pinch the one shown about their
// middle, one pans it zoomed and carries on into the next past its side, and a double-tap zooms in
// on the point tapped and back out. A tap on a picture leaves it; one beside it leaves the gallery.

import assert from "node:assert/strict";
import { api_of } from "../calls.mjs";
import { Finger, PHONE } from "../touch.mjs";
import { png } from "../history.mjs";

const { width, height } = PHONE.viewport;
/** A picture's own size, and as fitted to the stage, which keeps a margin at each side. */
const NATURAL = [1200, 800];
const FITTED = width - 2 * 16;
const COLOURS = [
  [200, 40, 40],
  [40, 160, 40],
  [40, 40, 200],
  [200, 160, 0],
];
const X = width / 2;

/** Posts four pictures in one message to `random`, from a wide window. */
async function post(app) {
  await app.click("random", "Link");
  await app.find("random", "Heading");
  const choosing = app.page.waitForEvent("filechooser");
  await app.click("Attach a file", "Button");
  const files = COLOURS.map((colour, n) => ({
    name: `picture-${n + 1}.png`,
    mimeType: "image/png",
    buffer: png(...NATURAL, colour),
  }));
  // The message is sent once the deployment has confirmed every upload.
  let confirmed = 0;
  app.page.on("response", (response) => {
    confirmed += Number(/\/attachments\/[^/]+\/confirm$/.test(response.url()) && response.ok());
  });
  await (await choosing).setFiles(files);
  await app.until(() => confirmed === files.length, "the pictures to be uploaded");
  await app.click("Message", "MultilineTextInput");
  await app.page.keyboard.insertText("Four pictures");
  await app.page.keyboard.press("Enter");
}

/** Every way fingers move the pictures, `mirrored` across where the page is. */
async function under_fingers(app, mirrored) {
  const finger = await Finger.on(app);
  const at = (x, y) => ({ x: mirrored ? width - x : x, y });
  const gallery = async () => (await app.tree()).nodes.find(({ role }) => role === "Dialog");
  /** What a screen reader finds of `role` in the gallery: the message under it has buttons of the
   *  same names. */
  const inside = async (role) => {
    const { nodes } = await app.tree();
    const by_key = new Map(nodes.map((node) => [node.key, node]));
    const held = (node) =>
      !node || node.aria.hidden
        ? []
        : [node, ...node.children.flatMap((key) => held(by_key.get(key)))];
    return held(nodes.find((node) => node.role === "Dialog")).filter((node) => node.role === role);
  };
  /** Where the picture shown is drawn. */
  const picture = async () =>
    (await inside("Image")).find(({ name }) => /picture-/.test(name ?? ""))?.bounds;
  const shows = (n) => app.find(new RegExp(`^\\D*${n}\\D+4\\D*$`), "Label");
  /** Waits for the picture shown to be drawn `wide`, its middle at `x` and `y`. */
  const drawn = async (what, wide, x, y) => {
    let last;
    await app.until(
      async () => {
        last = await picture();
        return (
          last &&
          Math.abs(last.width - wide) < 3 &&
          (x === undefined || Math.abs(last.x + last.width / 2 - x) < 3) &&
          (y === undefined || Math.abs(last.y + last.height / 2 - y) < 3)
        );
      },
      () => `${what}: the picture ${wide} wide about ${x}, ${y}, not ${JSON.stringify(last)}`,
    );
  };
  const settled = async (what) => drawn(what, FITTED, X);

  await app.until(async () => (await app.tree()).nodes.some(shown_in_message), "the pictures");
  const first = (await app.tree()).nodes.find(shown_in_message);
  await finger.tap(first.middle);
  await shows(1);
  await settled("opened");
  const middle = (await picture()).y + (await picture()).height / 2;
  for (const name of [/Previous/, /Next/]) {
    const arrows = (await inside("Button")).filter((button) => name.test(button.name));
    assert.deepEqual(arrows, [], "there are arrows where the only pointer is a finger");
  }

  // The controls above are at the inline end, and the first thumbnail at the inline start.
  const buttons = (await inside("Button")).map(({ name, middle }) => ({ name, ...middle }));
  const ended = (x) => (mirrored ? width - x : x) > width / 2;
  const [controls, thumbnails] = [false, true].map((low) =>
    buttons.filter(({ y }) => y > height / 2 === low),
  );
  assert.deepEqual(
    controls.map(({ x }) => ended(x)),
    [true, true],
    "where the controls are",
  );
  assert.match(thumbnails.find(({ x }) => !ended(x)).name, /picture-1/);
  assert.match(thumbnails.findLast(({ x }) => ended(x)).name, /picture-4/);

  // Held, the pictures are where the finger has them, the next one beside this one.
  await finger.down(at(300, middle));
  await finger.move(at(150, middle));
  await drawn("held", FITTED, mirrored ? X + 150 : X - 150);
  const [beside] = await app.colours({ x: 0, y: middle - 5, width, height: 10 }, [
    [mirrored ? 0.1 : 0.9, 0.5],
  ]);
  assert.deepEqual(beside, COLOURS[1], "what is drawn beside the picture held");
  await app.shot("between-two");
  // Let go of at rest short of half way, it goes back.
  await finger.let_go();
  await settled("let go of short of half way");
  await shows(1);

  // Past half way at rest, and thrown, it goes on.
  await finger.drag(at(350, middle), at(100, middle));
  await shows(2);
  await settled("brought past half way");
  await finger.throw(at(300, middle), at(230, middle), 64);
  await shows(3);
  await settled("thrown");
  await finger.throw(at(100, middle), at(170, middle), 64);
  await shows(2);
  await settled("thrown back");
  await finger.throw(at(100, middle), at(170, middle), 64);
  await shows(1);

  // Past the first there is nothing, and it gives less than the finger asks.
  await finger.down(at(100, middle));
  await finger.move(at(300, middle));
  await app.until(async () => Math.abs((await picture()).x - 16) > 40, "the first to give");
  const { x } = await picture();
  assert.ok(Math.abs(x - 16) < 110, `pulled 200 past the first it went ${x - 16}`);
  await finger.let_go();
  await settled("sprung back");
  await shows(1);

  // Two fingers parting from 100 to 200 apart draw it twice as large, about their middle.
  const about = { x: X + 60, y: middle - 20 };
  const apart = (span) => [
    { x: about.x - span / 2, y: about.y },
    { x: about.x + span / 2, y: about.y },
  ];
  const [one, two] = apart(100);
  await finger.down(one, 0);
  await finger.down(two, 1);
  for (const span of [120, 140, 160, 180, 200]) {
    await finger.place(...apart(span));
  }
  // What was under their middle still is, 60 right of the picture's own; up and down, where it
  // is not yet as tall as the stage, it only gives a little.
  await drawn("pinched", FITTED * 2, X - 60);
  await app.until(
    async () => !(await inside("Button")).some(({ name }) => /picture-/.test(name)),
    "the thumbnails to be put away beside a zoomed picture",
  );
  await app.shot("pinched");
  const zoom = await app.page.evaluate(() => window.visualViewport.scale);
  assert.equal(zoom, 1, "the page was zoomed with the picture");
  await finger.up(0);
  // The finger left goes on from where it is.
  await finger.place(undefined, { x: about.x + 100, y: about.y });
  await drawn("one lifted", FITTED * 2, X - 60);
  await finger.let_go();
  await drawn("let go of", FITTED * 2, X - 60, middle);
  // A tap on it leaves it there.
  await finger.tap({ x: X, y: middle });
  await finger.wait(400);
  assert.ok(await gallery(), "a tap on the picture left the gallery");

  // One finger pans it, from where its slop ended, and no further than its side.
  await finger.down({ x: 100, y: middle });
  await finger.place({ x: 110, y: middle });
  await finger.place({ x: 150, y: middle });
  await drawn("panned", FITTED * 2, X - 20, middle);
  await finger.let_go();
  // Past its side it draws the next picture in, and thrown, goes on to it, which is fitted.
  await finger.throw(at(350, middle), at(60, middle), 128);
  await shows(2);
  await settled("carried on into the next");

  // A double-tap zooms in on the point tapped, as far as keeps the stage covered, and back.
  await finger.tap({ x: X + 50, y: middle });
  await finger.tap({ x: X + 50, y: middle });
  await drawn("tapped twice", FITTED * 2.5, X - 75);
  await finger.wait(400);
  await finger.tap({ x: X, y: middle });
  await finger.tap({ x: X, y: middle });
  await settled("tapped twice more");
  await app.until(
    async () => (await inside("Button")).some(({ name }) => /picture-1/.test(name)),
    "the thumbnails to be back beside a fitted picture",
  );

  // Pinched smaller than it fits, it springs back.
  await finger.down({ x: 100, y: middle }, 0);
  await finger.down({ x: 300, y: middle }, 1);
  await finger.place({ x: 160, y: middle }, { x: 240, y: middle });
  await app.until(async () => (await picture()).width < FITTED - 60, "it to shrink");
  await finger.up(0);
  await finger.up();
  await settled("let go of smaller than it fits");

  await finger.tap({ x: X, y: 150 });
  await app.until(async () => (await gallery()) === undefined, "the gallery to close");
}

/** What is pressed keeps clear of a notch and a home indicator, over which the window is dark. */
async function keeps_clear(app) {
  const finger = await Finger.on(app);
  const insets = { top: 47, bottom: 34, left: 0, right: 0 };
  await finger.session.send("Emulation.setSafeAreaInsetsOverride", { insets });
  await finger.press(/picture-2\.png/, "Button");
  const close = await finger.resting("Close gallery", "Button");
  const { bounds } = (await app.tree()).nodes.find(({ role }) => role === "Dialog");
  assert.deepEqual([bounds.y, bounds.height], [0, height], "the dark over the whole window");
  assert.ok(close.y - 16 >= insets.top, `Close is at ${close.y}, under the notch`);
  const buttons = (await app.tree()).all(/picture-4\.png/, "Button");
  const lowest = Math.max(...buttons.map(({ bounds }) => bounds.y + bounds.height));
  assert.ok(lowest <= height - insets.bottom, `a thumbnail reaches ${lowest}`);
  assert.ok(lowest > height - insets.bottom - 16, `the thumbnails end at ${lowest}`);
  await app.shot("clear-of-the-notch");
  await finger.press("Close gallery", "Button");
  await app.gone("Close gallery", "Button");
  await finger.session.send("Emulation.setSafeAreaInsetsOverride", { insets: {} });
}

const shown_in_message = ({ role, name, bounds }) =>
  /Image|Button/.test(role) && /picture-1\.png/.test(name ?? "") && bounds.width > 0;

export default async function the_gallery_under_fingers({ signed_in }) {
  const wide = await signed_in();
  const ask = api_of(wide);
  await post(wide);
  const channel = new URL(wide.page.url()).pathname.split("/").at(-1);
  await wide.until(async () => {
    const { data } = await ask("GET", `/channels/${channel}/messages?limit=1`);
    return data[0]?.attachments.length === COLOURS.length;
  }, "the message to be posted");
  await wide.close();

  const app = await signed_in(new URL(wide.page.url()).pathname, PHONE);
  const api = api_of(app);
  await under_fingers(app, false);
  await keeps_clear(app);

  const moving = await signed_in(new URL(app.page.url()).pathname, {
    ...PHONE,
    reducedMotion: "no-preference",
  });
  await under_fingers(moving, false);

  const speak = (language) => api("PATCH", "/users/@me/preferences", { language });
  await speak("ar-XB");
  await app.gone(/^Message #random/);
  await under_fingers(app, true);
  await speak("automatic");
  for (const each of [app, moving]) {
    assert.deepEqual(each.errors, []);
  }
}
