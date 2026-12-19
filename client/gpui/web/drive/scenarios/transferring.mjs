// A file sent from one browser in a call to another, twice: straight between them, written where
// the receiver chose as it arrives, as in a browser with a dialog for that; and through the voice
// server's relay, held for the Save button, as in one without.

import assert from "node:assert/strict";
import { createHash, randomBytes } from "node:crypto";
import { readFile } from "node:fs/promises";
import { audited } from "../audit.mjs";
import { noting, with_devices } from "../calls.mjs";

const NAME = "holiday.bin";

const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");

/** Answers the browser's save dialog, which no driver can press, with a real file of the page's
 *  own storage. */
const choosing = () => {
  window.showSaveFilePicker = async ({ suggestedName }) => {
    window.chosen = suggestedName;
    const root = await navigator.storage.getDirectory();
    return root.getFileHandle(suggestedName, { create: true });
  };
};

/** As Firefox and Safari. */
const no_dialog = () => {
  delete window.showSaveFilePicker;
  delete Window.prototype.showSaveFilePicker;
};

/** Accepts the offer shown, received `how`, once the dialog asking has come to rest: one still
 *  opening takes no press. */
async function receive(app, how) {
  await app.click("Receive…", "Button");
  let before;
  await app.until(async () => {
    const { y } = (await app.find(how, "RadioButton")).middle;
    const rests = y === before;
    before = y;
    await app.page.waitForTimeout(300);
    return rests;
  }, "the dialog to rest");
  await app.click(how, "RadioButton");
}

export default async function transferring({ signed_in, open, launch_own, directory, other }) {
  const browser = await launch_own(with_devices(directory));
  const sender = await signed_in("/", { init: noting }, browser);
  const receiver = await open({ init: [noting, choosing] }, browser);
  await receiver.sign_in(other);
  for (const app of [sender, receiver]) {
    await app.click("lobby", "Link");
    await app.find("Voice connected", "Status");
  }

  const sent = randomBytes(5_000_000);
  await sender.click("Offer a file", "Button");
  const chooser = sender.page.waitForEvent("filechooser");
  await sender.click("Choose a file", "Button");
  await (
    await chooser
  ).setFiles({ name: NAME, mimeType: "application/octet-stream", buffer: sent });
  await sender.find(NAME, "Group");
  await sender.click("Allow direct transfers", "RadioButton");
  assert.deepEqual(await audited(sender, "offering"), []);
  await sender.click("Offer", "Button");
  await sender.find("Withdraw", "Button");

  await receive(receiver, "Direct transfer preferred");
  await receiver.find("You'll choose where to save it before it starts.");
  assert.deepEqual(await audited(receiver, "receiving"), []);
  await receiver.click("Receive", "Button");
  await receiver.find("Saved", "Label");
  await receiver.find("Preferred: direct · Actual: direct", "Label");
  await sender.find("Done", "Label");
  assert.deepEqual(await audited(receiver, "saved"), []);
  const [name, written] = await receiver.page.evaluate(async () => {
    const root = await navigator.storage.getDirectory();
    const file = await (await root.getFileHandle(window.chosen)).getFile();
    const digest = await crypto.subtle.digest("SHA-256", await file.arrayBuffer());
    const hex = [...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, "0"));
    return [window.chosen, hex.join("")];
  });
  assert.equal(name, NAME);
  assert.equal(written, sha(sent));

  // Dismissed, the offer still stands, and may be taken again.
  await receiver.click("Dismiss", "Button");
  await receiver.page.evaluate(no_dialog);
  await receive(receiver, "Relay transfer only");
  assert.equal(
    (await receiver.read()).all("You'll choose where to save it before it starts.").length,
    0,
  );
  const unasked = [];
  receiver.page.on("download", (download) => unasked.push(download));
  await receiver.click("Receive", "Button");
  await receiver.find("Save", "Button");
  await receiver.find("Done", "Label");
  await receiver.find("Preferred: relay only · Actual: through the relay", "Label");
  assert.deepEqual(unasked, [], "nothing is downloaded before the user saves it");
  assert.deepEqual(await audited(receiver, "held"), []);
  const saving = receiver.page.waitForEvent("download");
  await receiver.click("Save", "Button");
  const saved = await saving;
  assert.equal(saved.suggestedFilename(), NAME);
  assert.equal(sha(await readFile(await saved.path())), sha(sent));

  await receiver.click("Dismiss", "Button");
  await receiver.gone("Save", "Button");
  await sender.click("Withdraw", "Button");
  await receiver.find("Nothing offered yet.", "Label");
  assert.deepEqual(sender.errors, []);
  assert.deepEqual(receiver.errors, []);
}
