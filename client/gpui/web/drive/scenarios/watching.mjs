// Cameras in a call between two people in two browsers, drawn through WebGL and through WebGPU:
// each sees the other's as it is and their own as a mirror shows it, moving, under
// what is drawn over it, cut where the screen scrolls, and full screen; a
// frame is copied only for a picture in view, and its texture let go with it. The camera moves to
// the one chosen, and one refused, missing, or broken says so.

import assert from "node:assert/strict";
import { audited } from "../audit.mjs";
import { noting, with_devices } from "../calls.mjs";
import {
  MIRRORED,
  QUARTERS,
  copied,
  named,
  noting_videos,
  shows,
  with_picture,
} from "../videos.mjs";

/** The arguments that have Chromium draw through each, on the processor; without Vulkan it loses a
 *  WebGPU device as the page's first frame is shown. */
const BACKENDS = {
  webgl: [],
  webgpu: [
    "--enable-unsafe-webgpu",
    "--use-webgpu-adapter=swiftshader",
    "--enable-features=Vulkan",
    "--use-vulkan=swiftshader",
  ],
};

const camera_of = (app, name) => app.find(`${name}'s camera`, "Image");

/** The cameras the page has open, by their names. */
const open_cameras = (app) =>
  app.page.evaluate(() =>
    window.noted.captures
      .filter((track) => track.kind === "video" && track.readyState === "live")
      .map(({ label }) => label),
  );

/** Joins the lobby's call in `app`. */
async function join(app) {
  await app.click("lobby", "Link");
  await app.find("Voice connected", "Status");
}

/** The pictures of the two, in both browsers, drawn through `backend`. */
async function drawn({ signed_in, open, launch_own, directory, name, other }, backend) {
  const browser = await launch_own(
    with_devices(directory, { args: [with_picture(directory), ...BACKENDS[backend]] }),
  );
  const init = [noting, noting_videos];
  const owner = await signed_in("/", { init }, browser);
  const guest = await open({ init }, browser);
  await guest.sign_in(other);
  for (const app of [owner, guest]) {
    const offered = await app.page.evaluate(async () => !!(await navigator.gpu?.requestAdapter()));
    assert.equal(offered, backend === "webgpu");
    await join(app);
  }

  // The guest's, as they see it and as the owner does.
  await guest.click("Turn on camera", "Button");
  await shows(guest, (await camera_of(guest, other)).bounds, MIRRORED, "the guest's preview");
  const seen = await camera_of(owner, other);
  await shows(owner, seen.bounds, QUARTERS, "the guest's camera");
  assert.deepEqual(await audited(owner, `${backend}-watching`), []);
  assert.ok(
    Math.abs(seen.bounds.width / seen.bounds.height - 4 / 3) < 0.02,
    `a picture 4 by 3 is drawn ${seen.bounds.width} by ${seen.bounds.height}`,
  );

  // The button in its corner is drawn over it.
  const button = await owner.find("Full screen", "Button");
  const [over] = await owner.colours(button.bounds, [[0.15, 0.5]]);
  assert.notEqual(named(over), "green", "the button is under the picture");

  // A menu opened over it covers it, while it goes on under the menu.
  const { x, y, width, height } = seen.bounds;
  await owner.page.mouse.click(x + width / 4, y + height / 4, { button: "right" });
  const menu = await owner.find("Mute for me", "MenuItem");
  const before = await copied(owner);
  await owner.until(
    async () => (await copied(owner)).frames > before.frames + 5,
    "frames under an open menu",
  );
  await owner.shot(`${backend}-menu`);
  const [under] = await owner.colours(menu.bounds, [[0.95, 0.5]]);
  assert.ok(!QUARTERS.includes(named(under)), `the menu shows ${under} of what it covers`);
  await owner.page.keyboard.press("Escape");
  await owner.gone("Mute for me", "MenuItem");

  // Full screen: whole, at its own shape, between black; and back out with the browser.
  await owner.click("Full screen", "Button");
  await owner.until(
    () => owner.page.evaluate(() => document.fullscreenElement === document.documentElement),
    "the page to be full screen",
  );
  const leave = await owner.find("Exit full screen", "Button");
  assert.ok(leave.bounds.width > 0);
  const window_size = await owner.page.evaluate(() => [innerWidth, innerHeight]);
  const wide = (window_size[1] * 4) / 3;
  const left = (window_size[0] - wide) / 2;
  await shows(
    owner,
    { x: left, y: 0, width: wide, height: window_size[1] },
    QUARTERS,
    "the full screen",
  );
  const beside = { x: 0, y: 0, width: left, height: window_size[1] };
  const [bare, edge] = await owner.colours(beside, [
    [0.5, 0.5],
    [1 - 2 / left, 0.5],
  ]);
  assert.deepEqual([named(bare), named(edge)], ["black", "black"]);
  assert.deepEqual(await audited(owner, `${backend}-full-screen`), []);
  await owner.page.evaluate(() => document.exitFullscreen());
  await owner.gone("Exit full screen", "Button");
  await shows(owner, (await camera_of(owner, other)).bounds, QUARTERS, "the camera in its tile");

  // Cut where the call's screen scrolls: what is above it is as it was, and the picture under it
  // is the part that should be.
  await owner.page.setViewportSize({ width: 1100, height: 420 });
  await owner.page.waitForTimeout(500);
  const tile = (await camera_of(owner, other)).bounds;
  const header = { x: tile.x, y: 0, width: tile.width, height: 40 };
  const across = [0.1, 0.3, 0.5, 0.7, 0.9].map((at) => [at, 0.5]);
  const unscrolled = await owner.colours(header, across);
  await owner.page.mouse.move(tile.x + 30, tile.y + 60);
  await owner.page.mouse.wheel(0, 2_000);
  await owner.until(
    async () => (await camera_of(owner, other)).bounds.y < tile.y - 20,
    "the call's screen to scroll",
  );
  await owner.page.waitForTimeout(500);
  const scrolled = (await camera_of(owner, other)).bounds;
  await owner.shot(`${backend}-scrolled`);
  assert.deepEqual(await owner.colours(header, across), unscrolled);
  const low = [0.2, 0.8].map((at) => [at, 0.5]);
  const bottom = {
    ...scrolled,
    y: scrolled.y + scrolled.height * 0.75,
    height: scrolled.height * 0.1,
  };
  assert.deepEqual((await owner.colours(bottom, low)).map(named), QUARTERS.slice(2));
  await owner.page.setViewportSize({ width: 1100, height: 720 });

  // Nothing is copied for a picture on a screen left, and the call goes on.
  assert.equal((await copied(owner)).textures, 1);
  await owner.click("general", "Link");
  await owner.gone(`${other}'s camera`, "Image");
  await owner.page.waitForTimeout(500);
  const away = await copied(owner);
  await owner.page.waitForTimeout(1_500);
  assert.equal((await copied(owner)).frames, away.frames);
  await owner.click("lobby", "Link");
  await shows(owner, (await camera_of(owner, other)).bounds, QUARTERS, "the camera come back to");

  // Both at once, with room for both, then each let go of with its texture.
  for (const app of [owner, guest]) {
    await app.page.setViewportSize({ width: 1100, height: 1000 });
  }
  await owner.click("Turn on camera", "Button");
  await shows(owner, (await camera_of(owner, name)).bounds, MIRRORED, "the owner's preview");
  await shows(guest, (await camera_of(guest, name)).bounds, QUARTERS, "the owner's camera");
  assert.equal((await copied(owner)).textures, 2);
  await guest.click("Turn off camera", "Button");
  await owner.gone(`${other}'s camera`, "Image");
  await owner.until(async () => (await copied(owner)).textures === 1, "its texture to be let go");
  assert.deepEqual(await open_cameras(guest), []);
  await owner.click("Leave call", "Button");
  await owner.gone("Leave call", "Button");
  assert.deepEqual(await open_cameras(owner), []);
  await owner.until(async () => (await copied(owner)).textures === 0, "every texture to be let go");
  await guest.gone(`${name}'s camera`, "Image");
  // The browser's own words for a moderator's question of a mute that does not stand.
  const unexpected = owner.errors.filter((error) => !error.includes("/voice-mutes/"));
  assert.deepEqual([...unexpected, ...guest.errors], []);
  await owner.close();
  await guest.close();
}

/** As a browser whose user, or whose devices, let no camera open. */
const failing_with = (name) => `{
  const { getUserMedia } = MediaDevices.prototype;
  MediaDevices.prototype.getUserMedia = async function (wanted) {
    if (wanted.video) {
      throw new DOMException("", ${JSON.stringify(name)});
    }
    return getUserMedia.call(this, wanted);
  };
}`;

/** As a browser that has not asked its user for the camera yet, and whose user refuses it once
 *  asked. Headless Chromium grants every device or supports none. */
const allowing_no_camera = () => {
  const { getUserMedia, enumerateDevices } = MediaDevices.prototype;
  const { query } = Permissions.prototype;
  let state = "prompt";
  Permissions.prototype.query = async function (asked) {
    return asked.name === "camera"
      ? Object.assign(new EventTarget(), { state })
      : query.call(this, asked);
  };
  MediaDevices.prototype.enumerateDevices = async function () {
    const listed = await enumerateDevices.call(this);
    return listed.map((device) =>
      device.kind === "videoinput" ? { kind: "videoinput", deviceId: "", label: "" } : device,
    );
  };
  MediaDevices.prototype.getUserMedia = async function (wanted) {
    if (wanted.video) {
      state = "denied";
      throw new DOMException("", "NotAllowedError");
    }
    return getUserMedia.call(this, wanted);
  };
};

/** Cameras that are chosen among, fail, and are not allowed yet. */
async function chosen({ signed_in, launch_own, directory, name }) {
  const browser = await launch_own(with_devices(directory, { cameras: 2 }));
  const app = await signed_in("/", { init: [noting, noting_videos] }, browser);
  await join(app);
  await app.click("Turn on camera", "Button");
  await camera_of(app, name);
  const [before] = await open_cameras(app);
  await app.click("Camera settings", "Button");
  await app.find("System default", "MenuItem");
  await app.find(/^fake_device_/, "MenuItem");
  const others = (await app.tree()).nodes
    .filter((node) => node.role === "MenuItem" && /^fake_device_/.test(node.name ?? ""))
    .map((node) => node.name);
  assert.deepEqual(await audited(app, "cameras"), []);
  const next = others.find((camera) => camera !== before);
  assert.ok(next, `no camera but ${before} among ${others.join(", ")}`);
  await app.click(next, "MenuItem");
  await app.until(async () => {
    const now = await open_cameras(app);
    return now.length === 1 && now[0] === next;
  }, `${next} alone to be open`);
  const { frames } = await copied(app);
  await app.until(async () => (await copied(app)).frames > frames + 5, "its frames to be drawn");
  assert.deepEqual(app.errors, []);
  await app.close();

  for (const [failure, words] of [
    ["NotAllowedError", /^Aspen isn't allowed to use your camera/],
    ["NotFoundError", /^No camera found/],
    ["NotReadableError", /^None of your cameras would start/],
  ]) {
    const app = await signed_in("/", { init: [noting, failing_with(failure)] }, browser);
    await join(app);
    await app.click("Turn on camera", "Button");
    await app.find(words);
    await app.find("Turn on camera", "Button");
    await app.find("Voice connected", "Status");
    assert.deepEqual(await audited(app, failure), []);
    assert.deepEqual(app.errors, []);
    await app.close();
  }

  // One that lets the page use the microphone alone names no camera, says why, and asks.
  const locked = await signed_in("/", { init: [noting, allowing_no_camera] }, browser);
  await join(locked);
  await locked.click("Camera settings", "Button");
  await locked.find("Your cameras are listed once Aspen may use the camera.");
  assert.deepEqual(await audited(locked, "cameras-locked"), []);
  await locked.click("Allow camera", "MenuItem");
  await locked.gone("Allow camera", "MenuItem");
  await locked.click("Camera settings", "Button");
  await locked.find(/^Camera access was refused/);
  await locked.page.keyboard.press("Escape");
  assert.deepEqual(locked.errors, []);
}

export default async function watching(scenario) {
  for (const backend of Object.keys(BACKENDS)) {
    await drawn(scenario, backend);
  }
  await chosen(scenario);
}
