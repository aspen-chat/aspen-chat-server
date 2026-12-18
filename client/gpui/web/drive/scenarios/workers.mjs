// The page's long work done in workers (`client/gpui/worker`): the device puzzle across several,
// each ended with it, and pictures in one, stills turned as their orientation says and animations
// whole. Where no worker starts, the page does the same work itself.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

/** An animation, which the worker decodes itself rather than through the browser. */
const gif = readFileSync(new URL("../fixtures/two-frames.gif", import.meta.url));

/** Notes each worker the page starts, what it is asked, and whether it has been ended. */
const noting = () => {
  window.workers = [];
  const Real = window.Worker;
  window.Worker = class extends Real {
    constructor(...made) {
      super(...made);
      this.noted = { asked: [], answered: 0, ended: false };
      window.workers.push(this.noted);
      this.addEventListener("message", ({ data }) => {
        this.noted.answered += data.id === undefined ? 0 : 1;
      });
    }
    postMessage(question, ...rest) {
      this.noted.asked.push(question.job);
      super.postMessage(question, ...rest);
    }
    terminate() {
      this.noted.ended = true;
      super.terminate();
    }
  };
};

/** A JPEG of four quarters, red, green, blue, and white, turned a quarter by its orientation. */
async function turned(app) {
  const plain = Buffer.from(
    await app.page.evaluate(() => {
      const canvas = document.createElement("canvas");
      [canvas.width, canvas.height] = [600, 400];
      const context = canvas.getContext("2d");
      for (const [at, colour] of ["#f00", "#0f0", "#00f", "#fff"].entries()) {
        context.fillStyle = colour;
        context.fillRect((at % 2) * 300, Math.floor(at / 2) * 200, 300, 200);
      }
      return canvas.toDataURL("image/jpeg", 0.95).split(",")[1];
    }),
    "base64",
  );
  // EXIF with one entry: Orientation, 6, which shows the picture turned a quarter clockwise.
  const exif = Buffer.from(
    "457869660000" + "4d4d002a00000008" + "0001" + "011200030000000100060000" + "00000000",
    "hex",
  );
  const length = Buffer.from([0xff, 0xe1, 0, exif.length + 2]);
  return Buffer.concat([plain.subarray(0, 2), length, exif, plain.subarray(2)]);
}

async function attach(app, name, mimeType, buffer) {
  const choosing = app.page.waitForEvent("filechooser");
  await app.click("Attach a file", "Button");
  await (await choosing).setFiles([{ name, mimeType, buffer }]);
  await app.find(new RegExp(name.replace(".", "\\.")));
}

/** The colours in the middle of the quarters of the picture whose button is `name`, as drawn. */
async function quarters(app, name) {
  const { bounds } = await app.find(name, "Button");
  const shot = (await app.page.screenshot({ clip: bounds })).toString("base64");
  return app.page.evaluate(async (png) => {
    const bytes = Uint8Array.from(atob(png), (char) => char.charCodeAt(0));
    const bitmap = await createImageBitmap(new Blob([bytes]));
    const context = new OffscreenCanvas(bitmap.width, bitmap.height).getContext("2d");
    context.drawImage(bitmap, 0, 0);
    const at = (x, y) =>
      [...context.getImageData(bitmap.width * x, bitmap.height * y, 1, 1).data]
        .slice(0, 3)
        .map((level) => Math.round(level / 255))
        .join("");
    return [at(0.25, 0.25), at(0.75, 0.25), at(0.25, 0.75), at(0.75, 0.75)];
  }, shot);
}

async function pictures(app, name) {
  await app.sign_in(name);
  await app.click("random", "ListBoxOption");
  await app.find("random", "Heading");
  await attach(app, "turned.jpg", "image/jpeg", await turned(app));
  await attach(app, "moving.gif", "image/gif", gif);
  await app.click("Message", "MultilineTextInput");
  await app.page.keyboard.press("Enter");
  // Turned clockwise, the quarter at the bottom left (blue) is at the top left, and so on round.
  await app.until(
    async () =>
      (await quarters(app, "Image: turned.jpg").catch(() => [])).join() === "001,100,111,010",
    "the picture turned as its orientation says",
  );
  await app.find("Image: moving.gif", "Button");
  await app.shot("pictures");
}

export default async function workers({ open, name }) {
  const app = await open({ init: noting });
  await pictures(app, name);
  const started = await app.page.evaluate(() => window.workers);
  const puzzles = started.filter(({ asked }) => asked.includes("puzzle"));
  const cores = await app.page.evaluate(() => navigator.hardwareConcurrency);
  assert.equal(puzzles.length, Math.min(8, cores));
  for (const worker of puzzles) {
    assert.deepEqual(worker.asked, ["puzzle"]);
    assert.ok(worker.ended, "a worker outlived its puzzle");
  }
  const rest = started.filter((worker) => !puzzles.includes(worker));
  assert.equal(rest.length, 1, "one worker decodes every picture");
  assert.ok(rest[0].asked.filter((job) => job === "picture").length >= 2, rest[0].asked.join());
  assert.equal(rest[0].answered, rest[0].asked.length);
  await app.until(
    () => app.page.evaluate(() => window.workers.every(({ ended }) => ended)),
    "the worker to end once idle",
  );
  assert.deepEqual(app.errors, []);

  const alone = await open({ init: noting });
  await alone.page.route("**/assets/worker-*/**", (route) => route.abort());
  await pictures(alone, name);
  const answered = await alone.page.evaluate(() =>
    window.workers.map(({ answered: count }) => count),
  );
  assert.ok(answered.length > 0, "no worker was tried");
  assert.ok(answered.every((count) => count === 0));
}
