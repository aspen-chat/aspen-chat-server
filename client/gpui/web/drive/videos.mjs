// What the scenarios of calls' videos share: a camera that shows a known picture, what is drawn of
// it, and what the page does with the frames.

import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";

const WIDTH = 640;
const HEIGHT = 480;

/** The picture's quarters as a person sees them, left to right and top to bottom. */
export const QUARTERS = ["red", "green", "blue", "yellow"];

/** The same as a mirror shows them. */
export const MIRRORED = ["green", "red", "yellow", "blue"];

/** Each quarter in BT.601's limited range, as a camera gives it. */
const YUV = {
  red: [81, 90, 240],
  green: [145, 54, 34],
  blue: [41, 240, 110],
  yellow: [210, 16, 146],
  white: [235, 128, 128],
  black: [16, 128, 128],
};

/** How much of the picture's width and height, about its middle, turns from white to black and
 *  back every half second. */
const BLINKING = 0.25;

/** Writes the picture to `path`: its quarters each of one colour, and a block in the middle that
 *  blinks. */
function write_picture(path) {
  const within = (at, length) => Math.abs((at + 0.5) / length - 0.5) < BLINKING / 2;
  const frame = (middle) => {
    const plane = (width, height, part) => {
      const bytes = Buffer.alloc(width * height);
      for (let y = 0; y < height; y++) {
        for (let x = 0; x < width; x++) {
          const quarter = QUARTERS[2 * Number(y >= height / 2) + Number(x >= width / 2)];
          const colour = within(x, width) && within(y, height) ? middle : quarter;
          bytes[y * width + x] = YUV[colour][part];
        }
      }
      return bytes;
    };
    return Buffer.concat([
      Buffer.from("FRAME\n"),
      plane(WIDTH, HEIGHT, 0),
      plane(WIDTH / 2, HEIGHT / 2, 1),
      plane(WIDTH / 2, HEIGHT / 2, 2),
    ]);
  };
  const [white, black] = [frame("white"), frame("black")];
  writeFileSync(
    path,
    Buffer.concat([
      Buffer.from(`YUV4MPEG2 W${WIDTH} H${HEIGHT} F30:1 Ip A1:1 C420jpeg\n`),
      ...Array(15).fill(white),
      ...Array(15).fill(black),
    ]),
  );
}

/** The argument with which Chromium's fake camera shows the picture, written in `directory`. */
export function with_picture(directory) {
  const picture = join(directory, "picture.y4m");
  write_picture(picture);
  return `--use-file-for-fake-video-capture=${picture}`;
}

/** Notes, before the page's own scripts run, what it does with videos: the textures it copies their
 *  frames to, through WebGL or WebGPU, and how many it copies; and on WebGL, how many of them while
 *  the GPU had yet to draw what the page last gave it. */
export const noting_videos = () => {
  window.videos = { copied: 0, queued: 0, textures: new Set() };
  let given = null;
  const bound = new WeakMap();
  const { bindTexture, texImage2D, deleteTexture, fenceSync, deleteSync } =
    WebGL2RenderingContext.prototype;
  Object.assign(WebGL2RenderingContext.prototype, {
    bindTexture(target, texture) {
      bound.set(this, texture);
      return bindTexture.call(this, target, texture);
    },
    texImage2D(...args) {
      if (args.at(-1) instanceof HTMLVideoElement) {
        window.videos.copied += 1;
        window.videos.textures.add(bound.get(this));
        if (given && this.getSyncParameter(given, this.SYNC_STATUS) !== this.SIGNALED) {
          window.videos.queued += 1;
        }
      }
      return texImage2D.apply(this, args);
    },
    deleteTexture(texture) {
      window.videos.textures.delete(texture);
      return deleteTexture.call(this, texture);
    },
    fenceSync(...args) {
      return (given = fenceSync.apply(this, args));
    },
    deleteSync(sync) {
      given = given === sync ? null : given;
      return deleteSync.call(this, sync);
    },
  });
  if (window.GPUQueue) {
    const copy = GPUQueue.prototype.copyExternalImageToTexture;
    GPUQueue.prototype.copyExternalImageToTexture = function (from, to, size) {
      if (from.source instanceof HTMLVideoElement) {
        window.videos.copied += 1;
        window.videos.textures.add(to.texture);
      }
      return copy.call(this, from, to, size);
    };
    const { destroy } = GPUTexture.prototype;
    GPUTexture.prototype.destroy = function () {
      window.videos.textures.delete(this);
      return destroy.call(this);
    };
  }
};

/** How many frames the page has copied, how many of them behind another the GPU was drawing, and how
 *  many textures it keeps of videos. */
export const copied = (app) =>
  app.page.evaluate(() => ({
    frames: window.videos.copied,
    queued: window.videos.queued,
    textures: window.videos.textures.size,
  }));

/** Which of the picture's colours `[red, green, blue]` is, or `undefined` for none. WebGPU turns a
 *  camera's BT.601 colours into sRGB's, which WebGL takes as they are, so its green has a quarter
 *  of red in it. */
export function named(colour) {
  const pure = {
    red: [255, 0, 0],
    green: [0, 255, 0],
    blue: [0, 0, 255],
    yellow: [255, 255, 0],
    white: [255, 255, 255],
    black: [0, 0, 0],
  };
  const near = Object.entries(pure).filter(([, levels]) =>
    levels.every((level, index) => Math.abs(level - colour[index]) < 80),
  );
  return near[0]?.[0];
}

/** Checks that the picture within `bounds`, of `app`, has `quarters`, read near the corners of the
 *  whole, and that its middle blinks. */
export async function shows(app, bounds, quarters, what) {
  const points = [
    [0.2, 0.2],
    [0.8, 0.2],
    [0.2, 0.8],
    [0.8, 0.8],
  ];
  let drawn;
  const read = async () => {
    drawn = await app.colours(bounds, points);
    return drawn.map(named);
  };
  await app.until(
    async () => JSON.stringify(await read()) === JSON.stringify(quarters),
    () => `${what} to show ${quarters.join(", ")}, not ${JSON.stringify(drawn)}`,
    15_000,
  );
  const seen = new Set();
  await app.until(
    async () => {
      seen.add(named((await app.colours(bounds, [[0.5, 0.5]]))[0]));
      return seen.has("white") && seen.has("black");
    },
    `${what} to move`,
    15_000,
  );
  assert.deepEqual(await read(), quarters);
}
