// A call on a phone held upright, with someone in a browser on a computer: the call bar in two
// rows of four columns, what is reached for during the call above the rest; the call's files in a
// dialog from the bar, which counts what is offered; and the call as pages a finger swipes
// between, each shared screen a page and the people a grid, with a dot for each page and a status
// naming it, only the page shown and its neighbours drawn, and the marks of what each person does
// on their tile, over their camera where it fills it.

import assert from "node:assert/strict";
import { audited } from "../audit.mjs";
import { noting, with_devices } from "../calls.mjs";
import { Finger, PHONE } from "../touch.mjs";
import { named } from "../videos.mjs";

const PAGE = /^Page \d+ of \d+$/;

/** The page the status names. */
const page = async (app) => (await app.tree()).all(PAGE, "Status")[0]?.name;

const shows = (app, name) => app.until(async () => (await page(app)) === name, name);

/** Whether `inner` lies within `outer`, to a pixel. */
const within = (inner, outer) =>
  inner.x >= outer.x - 1 &&
  inner.y >= outer.y - 1 &&
  inner.x + inner.width <= outer.x + outer.width + 1 &&
  inner.y + inner.height <= outer.y + outer.height + 1;

const near = (a, b, what) => assert.ok(Math.abs(a - b) <= 1, `${what}: ${a} and ${b}`);

/** Offers the file `name` from `app`'s call. */
async function offer(app, name) {
  await app.click("Offer a file", "Button");
  const chooser = app.page.waitForEvent("filechooser");
  await app.click("Choose a file", "Button");
  await (await chooser).setFiles({ name, mimeType: "text/plain", buffer: Buffer.from("notes") });
  await app.find(name, "Group");
  await app.click("Allow direct transfers", "RadioButton");
  await app.click("Offer", "Button");
  await app.find("Withdraw", "Button");
}

export default async function paging({ signed_in, open, launch_own, directory, other }) {
  const browser = await launch_own(with_devices(directory));
  const phone = await signed_in("/", { init: noting, ...PHONE }, browser);
  const guest = await open({ init: noting }, browser);
  await guest.sign_in(other);
  const finger = await Finger.on(phone);
  await finger.press("lobby", "Link");
  await phone.find("Voice connected", "Status");
  await guest.click("lobby", "Link");
  await guest.find("Voice connected", "Status");

  // The header leaves its room to the channel's name: sharing is the call bar's alone.
  assert.equal((await phone.tree()).all("Share screen", "Button").length, 1);

  // The bar: mute, deafen, and leave above the camera, share, and the files, a column each.
  const bar = (await phone.find("Your call", "Region")).bounds;
  const button = (name) =>
    phone.until(
      async () =>
        (await phone.tree())
          .all(name, "Button")
          .map(({ bounds }) => bounds)
          .find((bounds) => within(bounds, bar)),
      `${name} in the call bar`,
    );
  const top = await Promise.all(["Mute", "Deafen", "Leave call"].map(button));
  const bottom = await Promise.all(["Turn on camera", "Share screen", "Files"].map(button));
  for (const row of [top, bottom]) {
    for (const cell of row) {
      near(cell.y, row[0].y, "a row's buttons stand in a line");
      near(cell.width, top[0].width, "every cell is as wide");
    }
  }
  assert.ok(bottom[0].y >= top[0].y + top[0].height, "the second row is under the first");
  for (const [column, above] of top.entries()) {
    near(bottom[column].x, above.x, `column ${column} stands in a line`);
  }
  assert.ok(top[0].width < PHONE.viewport.width / 4, "four columns to a row");
  assert.deepEqual(await audited(phone, "bar"), []);

  // The files are the bar's, in a dialog, and not on the call's screen.
  await phone.gone("Offer a file", "Button");
  await finger.press("Files", "Button");
  await phone.find("Files", "Dialog");
  await phone.find("Offer a file", "Button");
  assert.deepEqual(await audited(phone, "files"), []);
  await phone.page.keyboard.press("Escape");
  await phone.gone("Files", "Dialog");
  await offer(guest, "notes.txt");
  await finger.press("Files, 1 offered to you", "Button");
  await phone.find("Receive…", "Button");
  await phone.page.keyboard.press("Escape");
  await guest.click("Withdraw", "Button");
  await phone.find("Files", "Button");

  // On a computer the screen holds them, but in a window so narrow that its call is pages too.
  await guest.page.setViewportSize({ width: 600, height: 720 });
  await guest.find("Pages of the call", "List");
  await guest.gone("Offer a file", "Button");
  await guest.click("Files", "Button");
  await guest.find("Offer a file", "Button");
  await guest.page.keyboard.press("Escape");
  await guest.gone("Files", "Dialog");
  await guest.page.setViewportSize({ width: 1100, height: 720 });
  await guest.find("Offer a file", "Button");

  // A screen shared is a page, the people another.
  await guest.click("Share screen", "Button");
  await shows(phone, "Page 1 of 2");
  const pages = (await phone.find("Pages of the call", "List")).bounds;
  const screen = (await phone.find(`${other}'s screen`, "Image")).bounds;
  assert.ok(within(screen, pages), "the screen is on its page");
  assert.ok(screen.width > pages.width * 0.8, "the screen fills its page's width");
  const points = [0.1, 0.3, 0.5, 0.7, 0.9].flatMap((x) => [0.2, 0.5, 0.8].map((y) => [x, y]));
  await phone.until(
    async () => (await phone.colours(screen, points)).some((colour) => named(colour) !== "black"),
    "the screen to be drawn on its page",
  );
  assert.equal((await phone.tree()).all("Sharing a screen", "Image").length, 1);
  assert.deepEqual(await audited(phone, "screen-page"), []);

  // The pages go as far as the finger has gone.
  const y = pages.y + pages.height / 2;
  await finger.down({ x: 300, y });
  await finger.move({ x: 200, y });
  await phone.until(async () => {
    const { x } = (await phone.find(`${other}'s screen`, "Image")).bounds;
    return Math.abs(screen.x - 100 - x) <= 2;
  }, "the page to be 100 pixels along under the finger");
  await finger.move({ x: 300, y });
  await finger.let_go();
  await phone.until(async () => {
    const { x } = (await phone.find(`${other}'s screen`, "Image")).bounds;
    return Math.abs(screen.x - x) <= 1;
  }, "the page to be back in its place");
  assert.equal(await page(phone), "Page 1 of 2", "a finger that came back");

  // One that goes a little way, slowly, leaves the page where it was; past halfway toward the
  // inline start it shows the next, and the member drawer does not come out with it.
  await finger.drag({ x: 300, y }, { x: 240, y }, 400);
  await phone.page.waitForTimeout(300);
  assert.equal(await page(phone), "Page 1 of 2", "a short slow drag");
  await finger.drag({ x: 340, y }, { x: 60, y }, 300);
  await shows(phone, "Page 2 of 2");
  assert.equal((await phone.tree()).all(/./, "Dialog").length, 0, "the drawer stays away");

  // The people, one above the other, each with the marks of what they do.
  const tiles = (await phone.find("In the call", "List")).bounds;
  const theirs = (await phone.find(other, "ListItem")).bounds;
  assert.ok(within(theirs, tiles) && within(tiles, pages), "the tiles are on the page");
  near(theirs.width, tiles.width, "a tile fills its row");
  assert.ok(theirs.height > tiles.height / 2 - 20, "two tiles fill the page between them");
  await guest.click("Mute", "Button");
  await guest.click("Deafen", "Button");
  for (const mark of ["Muted", "Deafened", "Sharing a screen"]) {
    const { bounds } = await phone.find(mark, "Image");
    assert.ok(within(bounds, theirs), `${mark} is on their tile`);
  }
  assert.deepEqual(await audited(phone, "people-page"), []);

  // Their camera fills their tile, cropped, with their name and marks over its foot.
  await guest.click("Turn on camera", "Button");
  const camera = (await phone.find(`${other}'s camera`, "Image")).bounds;
  const tile = (await phone.find(other, "ListItem")).bounds;
  assert.ok(camera.height > tile.height - 8, "the camera fills its tile's height");
  near(camera.width, tile.width - 4, "the camera fills its tile's width, within the frame");
  const muted = (await phone.find("Muted", "Image")).bounds;
  assert.ok(within(muted, camera), "the marks are over the picture");
  assert.ok(muted.y > camera.y + camera.height / 2, "the marks are at its foot");
  assert.deepEqual(await audited(phone, "camera"), []);

  // A throw toward the inline end, however short, goes back a page.
  await finger.throw({ x: 100, y }, { x: 200, y });
  await shows(phone, "Page 1 of 2");

  // With a third page, the one furthest from the page shown is not drawn.
  await finger.press("Share screen", "Button");
  await phone.until(async () => /of 3$/.test((await page(phone)) ?? ""), "a third page");
  for (;;) {
    const shown = await page(phone);
    if (shown === "Page 1 of 3") {
      break;
    }
    await finger.drag({ x: 60, y }, { x: 340, y }, 300);
    await phone.until(async () => (await page(phone)) !== shown, `the page before ${shown}`);
  }
  await phone.find("Your screen", "Image");
  await phone.find(`${other}'s screen`, "Image");
  await phone.gone(other, "ListItem");
  assert.equal((await phone.tree()).all(/./, "Dialog").length, 0, "the drawer stays away");
  await finger.drag({ x: 340, y }, { x: 60, y }, 300);
  await shows(phone, "Page 2 of 3");
  await phone.find(other, "ListItem");

  await finger.press("Stop sharing", "Button");
  await shows(phone, "Page 2 of 2");

  // The keys turn them where they have focus, and a sideways wheel a page a gesture.
  const { id } = await phone.find("Pages of the call", "List");
  await phone.page.evaluate((id) => document.getElementById(`node-${id}`).focus(), id);
  await phone.until(
    async () => (await phone.tree()).focused?.name === "Pages of the call",
    "the pages to have focus",
  );
  await phone.page.keyboard.press("Home");
  await shows(phone, "Page 1 of 2");
  await phone.page.keyboard.press("ArrowRight");
  await shows(phone, "Page 2 of 2");
  await phone.page.keyboard.press("ArrowLeft");
  await shows(phone, "Page 1 of 2");
  await phone.page.mouse.move(PHONE.viewport.width / 2, y);
  await phone.page.mouse.wheel(150, 0);
  await shows(phone, "Page 2 of 2");
  const rests = () => phone.page.waitForTimeout(500);
  await rests();
  await phone.page.mouse.wheel(-60, 0);
  await rests();
  assert.equal(await page(phone), "Page 2 of 2", "a wheel that went less than a quarter page");
  // Sent together: waiting for a busy page to answer the first would be a rest between them.
  await Promise.all([phone.page.mouse.wheel(-60, 0), phone.page.mouse.wheel(-60, 0)]);
  await shows(phone, "Page 1 of 2");

  // With motion they slide, and come to rest in their places.
  await phone.page.emulateMedia({ reducedMotion: "no-preference" });
  await finger.throw({ x: 200, y }, { x: 100, y });
  await shows(phone, "Page 2 of 2");
  // Its place itself, since a slide that a busy machine draws no frame of looks at rest.
  await phone.until(async () => {
    const tile = (await phone.tree()).all(other, "ListItem")[0];
    return tile && Math.abs(tile.middle.x - (theirs.x + theirs.width / 2)) <= 1;
  }, "the page to be in its place");
  assert.deepEqual(phone.errors, []);
  assert.deepEqual(guest.errors, []);
}
