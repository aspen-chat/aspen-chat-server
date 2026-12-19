// A DM's call in two browsers: the one it rings hears the ringtone and is shown who calls, until
// it answers; the one calling hears the dial tone until it is answered; and then each hears the
// other.

import assert from "node:assert/strict";
import { audited } from "../audit.mjs";
import { hears, noting, open_microphones, with_devices } from "../calls.mjs";

/** The looped sounds the page plays now, by how long one round of each lasts. */
const looped = (app) =>
  app.page.evaluate(() =>
    window.noted.sounds
      .filter((sound) => sound.looped && sound.playing)
      .map((sound) => sound.seconds),
  );

const rings = (app, what) =>
  app.until(async () => (await looped(app)).length === 1, `${what} to play`);

const silent = (app, what) =>
  app.until(async () => (await looped(app)).length === 0, `${what} to stop`);

/** Opens the DM `app`'s user has with `name`, from their profile. */
async function open_dm(app, name) {
  await app.press(`Show profile of ${name}`, "Button");
  await app.click("Message", "Button");
  await app.find("Start a call", "Button");
}

export default async function ringing({ signed_in, open, launch_own, directory, name, other }) {
  const browser = await launch_own(with_devices(directory));
  const callee = await signed_in("/", { init: noting }, browser);
  await callee.find("lobby", "Link");
  const caller = await open({ init: noting }, browser);
  await caller.sign_in(other);
  await caller.find("lobby", "Link");

  await open_dm(caller, name);
  await caller.click("Start a call", "Button");
  await callee.find(new RegExp(`${other} is calling`));
  await rings(callee, "the ringtone");
  await rings(caller, "the dial tone");
  assert.notDeepEqual(await looped(callee), await looped(caller));
  assert.deepEqual(await audited(callee, "called"), []);
  assert.deepEqual(await audited(caller, "calling"), []);

  // Declined, nothing rings, and the callee was never asked for a microphone.
  await callee.click("Decline", "Button");
  await silent(callee, "the ringtone");
  await silent(caller, "the dial tone");
  assert.deepEqual(await open_microphones(callee), []);

  // Rung again from the same call, and answered.
  await caller.click("Leave call", "Button");
  await caller.find("Start a call", "Button");
  await caller.click("Start a call", "Button");
  await callee.click("Accept", "Button");
  await silent(callee, "the ringtone");
  await callee.find("Voice connected", "Status");
  await silent(caller, "the dial tone");
  await hears(callee);
  await hears(caller);
  await callee.shot("answered");

  assert.deepEqual(callee.errors, []);
  assert.deepEqual(caller.errors, []);
}
