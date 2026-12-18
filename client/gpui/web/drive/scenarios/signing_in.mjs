// Signing in by the form, with the pointer and the keyboard, and coming back to the same account
// after a reload.

import assert from "node:assert/strict";

export default async function signing_in({ open, name }) {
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
