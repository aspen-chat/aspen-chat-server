// Copying text and pictures, and saving a file: text through the Clipboard API, and the older way
// on a page that has none or is refused; a picture as a PNG, offered only where it can be copied;
// and a download of the original under its own name.

import assert from "node:assert/strict";

const WORDS = "Words to copy, ünd mehr 👍";

/** Opens the menu of what is named `name` with a right click, and presses `item`. */
async function choose(app, name, role, item) {
  await app.click(name, role, { button: "right" });
  await app.unmoved(item, "MenuItem");
  await app.click(item, "MenuItem");
}

/** The text on the clipboard, read past whatever the page was given of it. */
const copied = (app) => app.page.evaluate(() => window.real_clipboard.readText());

/** What each page starts with: the clipboard the page is given, and the one it is read through. */
const CLIPBOARDS = {
  whole: () => {
    window.real_clipboard = navigator.clipboard;
  },
  missing: () => {
    window.real_clipboard = navigator.clipboard;
    Object.defineProperty(navigator, "clipboard", { value: undefined });
  },
  refusing: () => {
    const real = navigator.clipboard;
    window.real_clipboard = real;
    const refuse = () => Promise.reject(new DOMException("refused", "NotAllowedError"));
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: refuse, write: refuse },
    });
  },
};

async function random_channel(signed_in, clipboard) {
  const app = await signed_in("/", {
    init: CLIPBOARDS[clipboard],
    permissions: ["clipboard-read", "clipboard-write"],
  });
  await app.click("random", "Link");
  await app.find("random", "Heading");
  return app;
}

export default async function copying({ signed_in }) {
  const app = await random_channel(signed_in, "whole");
  const jpeg = Buffer.from(
    await app.page.evaluate(() => {
      const canvas = document.createElement("canvas");
      [canvas.width, canvas.height] = [320, 200];
      const context = canvas.getContext("2d");
      context.fillStyle = "#285";
      context.fillRect(0, 0, 320, 200);
      return canvas.toDataURL("image/jpeg").split(",")[1];
    }),
    "base64",
  );
  const choosing = app.page.waitForEvent("filechooser");
  await app.click("Attach a file", "Button");
  await (await choosing).setFiles([{ name: "green.jpg", mimeType: "image/jpeg", buffer: jpeg }]);
  await app.find(/green\.jpg/);
  await app.click("Message", "MultilineTextInput");
  await app.page.keyboard.insertText(WORDS);
  await app.page.keyboard.press("Enter");
  // Until its file has uploaded, the message stands in a row of its own, which has no such menu
  // and stands elsewhere; only the sent one shows the picture itself.
  await app.find("Image: green.jpg", "Button");
  await app.shot("sent");

  await choose(app, WORDS, "Label", "Copy text");
  await app.until(async () => (await copied(app)) === WORDS, "the text on the clipboard");

  await choose(app, "Image: green.jpg", "Button", "Copy picture");
  const picture = await app.until(
    () =>
      app.page.evaluate(async () => {
        const [item] = await window.real_clipboard.read();
        if (!item.types.includes("image/png")) {
          return undefined;
        }
        const bitmap = await createImageBitmap(await item.getType("image/png"));
        return { types: item.types, width: bitmap.width, height: bitmap.height };
      }),
    "the picture on the clipboard",
  );
  assert.deepEqual(picture, { types: ["image/png"], width: 320, height: 200 });
  await app.shot("picture-copied");

  const saving = app.page.waitForEvent("download");
  await choose(app, "Image: green.jpg", "Button", "Download image");
  const saved = await saving;
  assert.equal(saved.suggestedFilename(), "green.jpg");
  const chunks = [];
  for await (const chunk of await saved.createReadStream()) {
    chunks.push(chunk);
  }
  assert.ok(Buffer.concat(chunks).equals(jpeg), "the file saved is not the one sent");
  assert.deepEqual(app.errors, []);

  for (const clipboard of ["missing", "refusing"]) {
    const without = await random_channel(signed_in, clipboard);
    await without.page.evaluate(() => window.real_clipboard.writeText("nothing yet"));
    await choose(without, WORDS, "Label", "Copy text");
    await without.until(
      async () => (await copied(without)) === WORDS,
      `the text on the clipboard where the Clipboard API is ${clipboard}`,
    );
    // The keyboard types into the app again.
    await without.click("Message", "MultilineTextInput");
    await without.page.keyboard.type("typed");
    await without.click("Image: green.jpg", "Button", { button: "right" });
    await without.find("Download image", "MenuItem");
    const offered = (await without.tree()).all("Copy picture", "MenuItem").length;
    assert.equal(offered, clipboard === "missing" ? 0 : 1);
    await without.shot(clipboard);
    if (clipboard === "refusing") {
      // Said in a notification, which the accessibility tree does not hold.
      await without.click("Copy picture", "MenuItem");
      await without.page.waitForTimeout(1000);
      await without.shot("picture-refused");
    }
    assert.deepEqual(without.errors, []);
  }
}
