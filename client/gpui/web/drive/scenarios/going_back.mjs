// The browser's Back and Forward: each place the reader goes to is an entry of the page's history,
// what the app settles on by itself is none, and what was open over a place on a phone goes with it.

import assert from "node:assert/strict";
import { png } from "../history.mjs";
import { Finger, PHONE } from "../touch.mjs";

const COMMUNITY = /^\/communities\/[^/]+$/;
const CHANNEL = /^\/communities\/[^/]+\/channels\/[^/]+$/;
const LATEST = /^Morning! Is everyone around.*\(59\)$/;

/** The page's address and how many entries its tab's history holds. */
function place(app) {
  return app.page.evaluate(() => ({
    path: window.location.pathname,
    entries: window.history.length,
  }));
}

/** Waits for the address to be `path`, and answers it and the entries. */
async function at(app, path) {
  const there = (now) => (path instanceof RegExp ? path.test(now) : now === path);
  let now;
  await app.until(
    async () => there((now = await place(app)).path),
    () => `the address to be ${path}, not ${now.path}`,
  );
  return now;
}

/** Posts a picture to `random`, from a wide window. */
async function post_a_picture(signed_in) {
  const app = await signed_in("/");
  await app.click(/^random/, "Link");
  await app.find("random", "Heading");
  const choosing = app.page.waitForEvent("filechooser");
  await app.click("Attach a file", "Button");
  const buffer = png(600, 400, [200, 40, 40]);
  await (await choosing).setFiles([{ name: "red.png", mimeType: "image/png", buffer }]);
  await app.find("Remove red.png", "Button");
  await app.click("Message", "MultilineTextInput");
  await app.page.keyboard.press("Enter");
  await app.gone("Remove red.png", "Button");
  await app.find(/red\.png/, "Button");
  await app.close();
}

/** On a phone, where a place takes the whole screen. */
async function on_a_phone(signed_in) {
  const app = await signed_in("/", PHONE);
  const finger = await Finger.on(app);
  await app.find(/^general/, "Link");
  const list = await at(app, COMMUNITY);
  // Lost if the page is ever loaded again.
  await app.page.evaluate(() => (window.kept = true));
  const back = async (path) => {
    await app.page.goBack();
    await at(app, path);
    // What the app shows in its place would be in the address a frame or more later.
    await app.page.waitForTimeout(300);
    assert.equal((await place(app)).path, path, "the app did not stay where Back led");
  };
  const open_general = async () => {
    await finger.press(/^general/, "Link");
    await finger.resting(LATEST);
    return at(app, CHANNEL);
  };

  const channel = await open_general();
  assert.equal(channel.entries, list.entries + 1, "opening a channel added no one entry");
  await back(list.path);
  await app.find(/^general/, "Link");
  await app.shot("back-at-the-list");
  await app.page.goForward();
  await at(app, channel.path);
  await finger.resting(LATEST);

  // What is open over the channel goes with it.
  await finger.hold(await finger.resting(LATEST));
  await finger.up();
  await app.find("Message actions", "Dialog");
  await back(list.path);
  await app.gone(/./, "Dialog");
  await open_general();
  await finger.press("Show members", "Button");
  await app.find("Members", "Dialog");
  await back(list.path);
  await app.gone("Members", "Dialog");
  await app.shot("back-from-the-members");
  await finger.press(/^random/, "Link");
  const random = await at(app, CHANNEL);
  await finger.press(/red\.png/, "Button");
  await app.find(/./, "Dialog");
  await app.shot("a-picture");
  await at(app, random.path);
  await back(list.path);
  await app.gone(/./, "Dialog");

  // A thread not begun is a place of its own.
  const open = await open_general();
  await finger.hold(await finger.resting(LATEST));
  await finger.up();
  await finger.press("Reply in thread", "Button");
  const thread = await at(app, /\/messages\/[^/]+\/thread$/);
  assert.equal(thread.entries, open.entries + 1, "a thread opened added no one entry");
  await app.shot("a-thread");
  await back(channel.path);
  await app.gone("Close thread", "Button");
  await finger.resting(LATEST);
  await back(list.path);

  // The pages of the reader's own, and one in place of every screen.
  await finger.press("Activity", "Link");
  await at(app, "/activity");
  await finger.press("Saved messages", "Link");
  await at(app, "/saved");
  await back("/activity");
  await back(list.path);
  await finger.press("Settings", "Button");
  await app.press("About Aspen", "Button");
  await finger.press("Open source attributions", "Link");
  await at(app, "/attributions");
  await app.find("Open source attributions", "Heading");
  await app.shot("attributions");
  await back(list.path);
  await app.gone("Open source attributions");
  await app.find(/^general/, "Link");
  assert.equal(await app.page.evaluate(() => window.kept), true, "the page was loaded again");
  assert.deepEqual(app.errors, []);

  // A reload is at the same place, with the way back it had.
  await open_general();
  await app.page.reload({ waitUntil: "load" });
  await app.find(LATEST);
  assert.equal((await place(app)).path, channel.path);
  await back(list.path);
  await app.find(/^general/, "Link");
}

/** Beside the sidebar, where Back changes what is beside it alone. */
async function beside_the_sidebar(signed_in) {
  const app = await signed_in("/");
  await app.find(LATEST);
  const general = await at(app, CHANNEL);
  await app.click(/^random/, "Link");
  const random = await app.until(async () => {
    const now = await place(app);
    return now.path !== general.path && now;
  }, "the other channel's address");
  assert.equal(random.entries, general.entries + 1, "opening a channel added no one entry");
  await app.click("Settings", "Button");
  await app.find("Settings", "Dialog");
  await app.page.goBack();
  await at(app, general.path);
  await app.find(LATEST);
  await app.find("Settings", "Dialog");
  await app.page.keyboard.press("Escape");
  await app.gone("Settings", "Dialog");
  await app.page.goForward();
  await at(app, random.path);
  await app.gone(LATEST);
  assert.deepEqual(app.errors, []);
}

/** From a document opened over the sign-in screen. */
async function signed_out(open) {
  const app = await open(PHONE);
  await app.goto("/");
  await app.click("Yes");
  await app.find("Username", "TextInput");
  const before = await at(app, "/");
  await app.press("Privacy Policy", "Link");
  assert.equal((await at(app, "/privacy")).entries, before.entries + 1);
  await app.gone("Username", "TextInput");
  await app.page.goBack();
  await at(app, "/");
  await app.find("Username", "TextInput");
  // Signed out, the deployment asks for the device's puzzle before it gives the document.
  const puzzle = `${app.origin}/api/v1/deployment/documents/privacyPolicy`;
  assert.deepEqual(
    app.errors.filter((error) => !(/status of 401/.test(error) && error.endsWith(`(${puzzle})`))),
    [],
  );
}

export default async function going_back({ open, signed_in }) {
  await signed_out(open);
  await post_a_picture(signed_in);
  await on_a_phone(signed_in);
  await beside_the_sidebar(signed_in);
}
