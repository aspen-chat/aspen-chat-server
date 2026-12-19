// A machine that cannot draw every frame of a video: here one with no GPU, whose processor draws a
// full HD window that shows someone's full HD screen at 60 frames a second. Frames drop from the
// picture, never from what the user does: none is given to the GPU while it still draws the last,
// and a key press is heard at once.

import assert from "node:assert/strict";
import { noting, with_devices } from "../calls.mjs";
import { copied, noting_videos } from "../videos.mjs";

/** The longest anything may keep the page from what the user does, in milliseconds. */
const HEARD_MS = 50;

/** Shares a moving picture, 1920 by 1080, 60 times a second. */
const moving = () => {
  MediaDevices.prototype.getDisplayMedia = async () => {
    const canvas = document.createElement("canvas");
    canvas.width = 1920;
    canvas.height = 1080;
    const drawing = canvas.getContext("2d");
    let frame = 0;
    const draw = () => {
      frame += 1;
      drawing.fillStyle = `hsl(${frame % 360} 60% 50%)`;
      drawing.fillRect(0, 0, canvas.width, canvas.height);
      requestAnimationFrame(draw);
    };
    draw();
    return canvas.captureStream(60);
  };
};

/** Notes how long after each key press the page hears of it. */
const noting_keys = () => {
  window.heard = [];
  addEventListener("keydown", (event) => window.heard.push(performance.now() - event.timeStamp), {
    capture: true,
  });
};

export default async function keeping_up({ signed_in, open, launch_own, directory, other }) {
  const browser = await launch_own(with_devices(directory));
  const owner = await signed_in(
    "/",
    { viewport: { width: 1920, height: 1080 }, init: [noting, noting_videos, noting_keys] },
    browser,
  );
  const guest = await open({ init: [noting, moving] }, browser);
  await guest.sign_in(other);
  for (const app of [owner, guest]) {
    await app.click("lobby", "Link");
    await app.find("Voice connected", "Status");
    // Someone heard is drawn speaking, which paints the window whatever its videos do.
    await app.click("Mute", "Button");
  }
  await guest.click("Share screen", "Button");
  await owner.find(`${other}'s screen`, "Image");
  await owner.until(async () => (await copied(owner)).frames > 30, "the screen to move");
  await owner.page.waitForTimeout(2_000);

  const before = await copied(owner);
  await owner.page.waitForTimeout(5_000);
  const after = await copied(owner);
  const drawn = after.frames - before.frames;
  assert.ok(drawn > 10, `${drawn} frames in 5 s`);
  assert.equal(after.queued - before.queued, 0, `of ${drawn} frames, given behind another`);

  for (let press = 0; press < 20; press += 1) {
    await owner.page.keyboard.press("Tab");
    await owner.page.waitForTimeout(100);
  }
  const heard = (await owner.page.evaluate(() => window.heard)).toSorted((a, b) => a - b);
  assert.equal(heard.length, 20);
  assert.ok(heard[10] < HEARD_MS, `keys are heard ${heard.map(Math.round).join(", ")} ms late`);
  assert.deepEqual([...owner.errors, ...guest.errors], []);
}
