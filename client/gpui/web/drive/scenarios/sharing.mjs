// Shared screens in a call between two people in two browsers: the picture and its sound reach the
// other, and the one who shares sees what they share; it is drawn within its frame's rounded
// corners and full screen, beside another's, until it is stopped here or with the browser's own
// control. While the browser's picker is open the control says the user is choosing, and nothing says
// anything is shared. A picker that is declined says nothing, a capture that fails says so, and a
// browser that captures no screen offers none.

import assert from "node:assert/strict";
import { audited } from "../audit.mjs";
import { hears, hears_nobody, noting, played, with_devices } from "../calls.mjs";
import { copied, named, noting_videos } from "../videos.mjs";

/** The border of a picture's frame, which shows nothing, and the radius of the corners within it, in
 *  the page's pixels. */
const BORDER = 2;
const RADIUS = 6;

/** The screens, and the sound of them, that the page captures now. */
const captured = (app) =>
  app.page.evaluate(() =>
    window.noted.captures
      .filter((track) => track.readyState === "live" && track.getSettings().displaySurface)
      .map((track) => track.getSettings().width),
  );

async function join(app) {
  await app.click("lobby", "Link");
  await app.find("Voice connected", "Status");
}

/** Waits until the picture named `name` is drawn and changes, and answers where it is. */
async function moving(app, name) {
  const { bounds } = await app.find(name, "Image");
  const points = [0.1, 0.3, 0.5, 0.7, 0.9].flatMap((x) => [0.2, 0.5, 0.8].map((y) => [x, y]));
  const { frames } = await copied(app);
  await app.until(async () => {
    const colours = await app.colours(bounds, points);
    return colours.some((colour) => named(colour) !== "black");
  }, `${name} to be drawn`);
  await app.until(async () => (await copied(app)).frames > frames + 5, `${name} to move`);
  return bounds;
}

/** As a browser in which `getDisplayMedia` fails so. */
const failing_with = (name) => `
  MediaDevices.prototype.getDisplayMedia = async () => {
    throw new DOMException("", ${JSON.stringify(name)});
  };
`;

/** As a browser whose picker stays open until `window.decline` closes it. */
const picking = () => {
  MediaDevices.prototype.getDisplayMedia = () =>
    new Promise((_, reject) => {
      window.decline = () => reject(new DOMException("", "NotAllowedError"));
    });
};

/** As a phone's browser. */
const without_capture = () => {
  delete MediaDevices.prototype.getDisplayMedia;
};

export default async function sharing({ signed_in, open, launch_own, directory, name, other }) {
  const browser = await launch_own(with_devices(directory));
  const init = [noting, noting_videos];
  const owner = await signed_in("/", { init }, browser);
  const guest = await open({ init }, browser);
  await guest.sign_in(other);
  await join(owner);
  await join(guest);

  // The guest's screen, at its own size, and its sound, which is not their voice.
  await guest.click("Mute", "Button");
  await hears_nobody(owner);
  await guest.click("Share screen", "Button");
  await moving(guest, "Your screen");
  assert.deepEqual(await captured(guest), [3840]);
  const seen = await moving(owner, `${other}'s screen`);
  await owner.until(async () => (await played(owner)) > 0, "the sound of the guest's screen");
  assert.equal(await guest.page.evaluate(() => window.noted.captures.length), 3);
  assert.deepEqual(await audited(owner, "watching"), []);
  assert.deepEqual(await audited(guest, "sharing"), []);

  // The picture, 16 by 9 within a frame a little wider, is cut by its frame's corners; a step
  // further in it stands.
  const tall = seen.height - 2 * BORDER;
  const wide = (tall * 16) / 9;
  const picture = {
    x: seen.x + (seen.width - wide) / 2,
    y: seen.y + BORDER,
    width: wide,
    height: tall,
  };
  const corners = (inset) =>
    [
      [inset, inset],
      [wide - inset, inset],
      [inset, tall - inset],
      [wide - inset, tall - inset],
    ].map(([left, top]) => [left / wide, top / tall]);
  const cut = await owner.colours(picture, corners(0.5));
  const whole = await owner.colours(picture, corners(RADIUS));
  assert.deepEqual(cut.map(named), Array(4).fill("black"), JSON.stringify(cut));
  assert.ok(!whole.map(named).includes("black"), `the picture is cut at ${JSON.stringify(whole)}`);

  // Full screen by F, as where the picture has focus, and back by Escape.
  await owner.page.mouse.click(seen.x + seen.width / 2, seen.y + seen.height / 2);
  await owner.page.keyboard.press("f");
  await owner.find("Exit full screen", "Button");
  await moving(owner, `${other}'s screen`);
  await owner.page.keyboard.press("Escape");
  await owner.gone("Exit full screen", "Button");

  // Both at once, each to be shown large.
  await owner.click("Share screen", "Button");
  const thumbnail = await owner.find("Your screen", "Button");
  await owner.click("Your screen", "Button");
  await owner.until(async () => {
    const shown = (await owner.tree()).all("Your screen", "Image");
    return shown.some(({ bounds }) => bounds.width > 2 * thumbnail.bounds.width);
  }, "the owner's own screen to be shown large");
  assert.deepEqual(await audited(owner, "both"), []);
  await owner.click("Stop sharing", "Button");
  await owner.gone("Your screen", "Image");
  assert.deepEqual(await captured(owner), []);
  await guest.gone(`${name}'s screen`, "Image");

  // The browser's own control, which ends the capture itself.
  await guest.page.evaluate(() => {
    const picture = window.noted.captures.findLast((track) => track.getSettings().displaySurface);
    picture.stop();
    picture.dispatchEvent(new Event("ended"));
  });
  await guest.find("Share screen", "Button");
  await owner.gone(`${other}'s screen`, "Image");
  assert.deepEqual(
    await guest.page.evaluate(() =>
      window.noted.captures.filter((track) => track.readyState === "live").map((t) => t.kind),
    ),
    ["audio"],
    "only the microphone stays open",
  );
  await owner.until(async () => (await copied(owner)).textures === 0, "every texture to be let go");
  await guest.click("Unmute", "Button");
  await hears(owner);

  // Leaving ends a share.
  await guest.click("Share screen", "Button");
  await owner.find(`${other}'s screen`, "Image");
  await guest.click("Leave call", "Button");
  await guest.gone("Leave call", "Button");
  assert.deepEqual(await captured(guest), []);
  await owner.gone(`${other}'s screen`, "Image");
  assert.deepEqual([...owner.errors, ...guest.errors], []);
  await guest.close();
  await owner.close();

  const undecided = await signed_in("/", { init: picking }, browser);
  await join(undecided);
  await undecided.click("Share screen", "Button");
  const { aria } = await undecided.find("Choosing what to share…", "Button");
  assert.deepEqual([aria.busy, aria.disabled, aria.toggled], [true, true, undefined]);
  assert.deepEqual((await undecided.tree()).all("Stop sharing"), []);
  assert.deepEqual((await undecided.tree()).all("Your screen"), []);
  assert.deepEqual(await audited(undecided, "choosing"), []);
  await undecided.page.evaluate(() => window.decline());
  await undecided.find("Share screen", "Button");
  await undecided.gone("Choosing what to share…", "Button");
  assert.deepEqual(undecided.errors, []);
  await undecided.close();

  for (const [failure, words] of [
    ["NotAllowedError", undefined],
    ["NotSupportedError", "This device can't share its screen."],
    ["AbortError", "Your screen couldn't be shared. Try again."],
  ]) {
    const app = await signed_in("/", { init: failing_with(failure) }, browser);
    await join(app);
    await app.click("Share screen", "Button");
    if (words) {
      await app.find(words);
    }
    await app.page.waitForTimeout(500);
    assert.deepEqual(await audited(app, failure), []);
    await app.find("Share screen", "Button");
    const shown = (await app.tree()).nodes.filter((node) => /shar/i.test(node.name ?? ""));
    assert.equal(
      shown.some((node) => /can't share|couldn't be shared/.test(node.name)),
      words !== undefined,
    );
    assert.deepEqual(
      app.errors.filter((error) => !error.includes("the screen could not be shared")),
      [],
    );
    await app.close();
  }

  const phone = await signed_in("/", { init: without_capture }, browser);
  await join(phone);
  await phone.find("Turn on camera", "Button");
  assert.deepEqual((await phone.tree()).all("Share screen"), []);
  assert.deepEqual(phone.errors, []);
}
