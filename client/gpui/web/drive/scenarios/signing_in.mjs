// Signing in by the form, with the pointer and the keyboard, and coming back to the same account
// after a reload; and the form standing still under the deployment's welcome, however late that
// comes.

import assert from "node:assert/strict";

/** The read of the deployment's profile. */
const PROFILE = "**/api/v1/deployment";

const WELCOME = /^Welcome to /;

/** A page is served with its deployment's profile, so the welcome waits for no read. */
async function welcomed_at_once(open) {
  const app = await open();
  // Never answered.
  await app.page.route(PROFILE, () => undefined);
  await app.goto("/");
  await app.click("Yes");
  await app.find("Username");
  assert.equal((await app.tree()).all(WELCOME).length, 1, "the welcome waited to be read");
  assert.deepEqual(app.errors, []);
}

/** Where the page was served without it, as the apps are, the room the welcome takes is kept until
 *  the profile is read. */
async function form_stands_still(open) {
  const app = await open();
  let answer;
  const asked = new Promise((resolve) => (answer = resolve));
  await app.page.route(PROFILE, async (route) => {
    await asked;
    await route.continue();
  });
  await app.page.route("**/", async (route) => {
    const served = await route.fetch();
    const body = (await served.text()).replace('id="aspen-deployment-profile"', "");
    await route.fulfill({ response: served, body });
  });
  await app.goto("/");
  await app.click("Yes");
  const before = (await app.find("Username")).bounds;
  assert.equal((await app.tree()).all(WELCOME).length, 0, "the profile was not held back");
  await app.shot("welcome-on-its-way");
  answer();
  await app.find(WELCOME);
  assert.deepEqual((await app.find("Username")).bounds, before, "the form moved");
  await app.shot("welcome");
  assert.deepEqual(app.errors, []);
}

export default async function signing_in({ open, name }) {
  await welcomed_at_once(open);
  await form_stands_still(open);
  const app = await open();
  await app.goto("/");
  await app.shot("age-question");
  await app.sign_in(name);
  await app.find("Settings", "Button");
  await app.find(/^Morning!/);
  await app.shot("signed-in");
  await app.page.reload({ waitUntil: "load" });
  await app.find("Settings", "Button");
  assert.equal((await app.tree()).all("Username").length, 0, "a reload asked to sign in again");
  console.log(`the page itself, to assistive technology: ${JSON.stringify(await app.page_tree())}`);
  assert.deepEqual(app.errors, []);
}
