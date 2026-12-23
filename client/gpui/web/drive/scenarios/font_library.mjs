// The reader's font library in a browser: a file added is listed and drawn when chosen, a file that
// is no font is refused with its reason, and both the library and the choice are there after a
// reload, in the database and under the keys the TypeScript client keeps them in. A library that
// cannot be read keeps the choice for the next load, which draws it once the library reads again;
// a family none of whose files can be drawn falls back to Aspen's own and is forgotten.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { basename } from "node:path";
import { fileURLToPath } from "node:url";

const FONT = fileURLToPath(
  new URL("../../../fonts/intelonemono/IntelOneMono[wght].ttf", import.meta.url),
);

/** What the TypeScript client's database (`theme/fontLibrary.ts`) holds. */
function kept(app) {
  return app.page.evaluate(async () => {
    const settled = (request) =>
      new Promise((resolve, reject) => {
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
      });
    const database = await settled(indexedDB.open("aspen-fonts", 1));
    const transaction = database.transaction(["faces", "files"]);
    const faces = await settled(transaction.objectStore("faces").getAll());
    const files = await Promise.all(
      faces.map((face) => settled(transaction.objectStore("files").get(face.id))),
    );
    database.close();
    return {
      faces: faces.map(({ family, fileName, weight, style }) => [family, fileName, weight, style]),
      sizes: files.map((file) => file instanceof ArrayBuffer && file.byteLength),
      text: localStorage.getItem("aspen.font.text"),
    };
  });
}

/**
 * Changes the TypeScript client's database as `change` names: `unreadable` adds a record of no face,
 * which keeps the library from being read whole, `readable` takes it away again, and `undrawable`
 * leaves the first face listed with a file that is no font.
 */
function damage(app, change) {
  return app.page.evaluate(async (change) => {
    const settled = (request) =>
      new Promise((resolve, reject) => {
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
      });
    const database = await settled(indexedDB.open("aspen-fonts", 1));
    const transaction = database.transaction(["faces", "files"], "readwrite");
    const faces = transaction.objectStore("faces");
    const files = transaction.objectStore("files");
    const [face] = await settled(faces.getAll());
    if (change === "unreadable") {
      await settled(faces.put({ id: "unreadable" }));
    } else if (change === "readable") {
      await settled(faces.delete("unreadable"));
    } else if (change === "undrawable") {
      await settled(files.put(new TextEncoder().encode("no font").buffer, face.id));
    } else {
      throw new Error(`no such change: ${change}`);
    }
    await new Promise((resolve, reject) => {
      transaction.oncomplete = resolve;
      transaction.onerror = () => reject(transaction.error);
    });
    database.close();
  }, change);
}

/** The family remembered for text, under the TypeScript client's key. */
function choice(app) {
  return app.page.evaluate(() => localStorage.getItem("aspen.font.text"));
}

/** Reloads the page, and opens Settings' Fonts at `name`. */
async function reloaded(app, name, role) {
  await app.page.reload({ waitUntil: "load" });
  await app.find("Settings", "Button");
  await settings_at(app, name, role);
}

/** Opens Settings' Fonts and brings `name` into view. */
async function settings_at(app, name, role) {
  await app.click("Settings", "Button");
  await app.section("Fonts");
  const { x, y } = (await app.find("Fonts", "TabPanel")).middle;
  await app.page.mouse.move(x, y);
  await app.until(async () => {
    const [node] = (await app.tree()).all(name, role);
    if (node && node.middle.y < app.page.viewportSize().height - 150) {
      return true;
    }
    await app.page.mouse.wheel(0, 200);
    return false;
  }, `${name} in view`);
}

export default async function font_library({ open, name }) {
  const app = await open();
  await app.sign_in(name);
  await settings_at(app, "Add font files", "Button");
  const choosing = app.page.waitForEvent("filechooser");
  await app.click("Add font files", "Button");
  await (
    await choosing
  ).setFiles([
    { name: basename(FONT), mimeType: "font/ttf", buffer: readFileSync(FONT) },
    { name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("no font") },
  ]);
  await app.find("Intel One Mono");
  await app.find(/^notes\.txt isn't a font file Aspen can read/);
  const [face] = (await kept(app)).faces;
  assert.deepEqual(face, ["Intel One Mono", "IntelOneMono[wght].ttf", [300, 700], "normal"]);

  await app.click("Text", "Button");
  await app.click("Intel One Mono", "MenuItem");
  await app.chosen("Text", "Intel One Mono");
  await app.shot("text-in-the-readers-font");

  await app.page.reload({ waitUntil: "load" });
  await app.find("Settings", "Button");
  assert.equal((await kept(app)).text, "Intel One Mono");
  await settings_at(app, "Add font files", "Button");
  await app.chosen("Text", "Intel One Mono");
  await app.shot("after-a-reload");
  await app.page.keyboard.press("Escape");

  // A library that cannot be read draws Aspen's own and keeps the choice for the next load.
  await damage(app, "unreadable");
  await reloaded(app, /^Your fonts couldn't be read/);
  await app.chosen("Text", /^Inclusive Sans/);
  assert.equal(await choice(app), "Intel One Mono");
  await app.shot("library-unreadable");
  await app.page.keyboard.press("Escape");
  await damage(app, "readable");
  await reloaded(app, "Add font files", "Button");
  await app.chosen("Text", "Intel One Mono");
  await app.page.keyboard.press("Escape");

  // A family none of whose files can be drawn falls back to Aspen's own and is forgotten.
  await damage(app, "undrawable");
  await reloaded(app, "Remove Intel One Mono", "Button");
  await app.chosen("Text", /^Inclusive Sans/);
  assert.equal(await choice(app), null);
  await app.shot("family-undrawable");

  await app.click("Remove Intel One Mono", "Button");
  await app.find("You haven't added any fonts.");
  await app.chosen("Text", /^Inclusive Sans/);
  assert.deepEqual(await kept(app), { faces: [], sizes: [], text: null });
  assert.deepEqual(app.errors, []);
}
