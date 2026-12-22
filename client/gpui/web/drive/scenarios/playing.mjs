// The sounds and videos of a message, played where they are by the browser's own elements, which
// the app draws the controls and the pictures of: nothing of a video is asked for before it is
// played, and of a sound only what tells its length; a covered one asks for nothing, and one the
// browser cannot play is the file to save. A video's picture is drawn through WebGL and through
// WebGPU, under whatever the app draws over it, in its message and, with no break, over the whole
// window. What is played plays through the speaker the voice chat does, and stops with the channel it
// is in. A sound's player is as wide as its name needs from 24rem up to the message's width, and its
// replay arrow turns against the direction of reading.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { audited } from "../audit.mjs";
import { without_speaker_choice } from "../calls.mjs";
import { BACKENDS, said } from "../driver.mjs";

const fixture = (name) => readFileSync(new URL(name, import.meta.url));
const sound = (name) => fixture(`../../../media/tests/fixtures/${name}`);

/** Three seconds, the first red, the second green, and the third blue, the upper left corner white
 *  throughout, with a tone: FFmpeg's `color` (c80000, 00c800, and 0000c8, 640 by 360) under
 *  `drawbox=w=160:h=90:color=white:t=fill`, by `concat`, as VP9 and Opus. */
const CLIP = fixture("../fixtures/three-colours.webm");

/** Three seconds of green, 128 by 640, with a tone: FFmpeg's `color` (00c800) and `sine`, as VP9 and
 *  Opus. A message draws it 64 pixels wide. */
const TALL = fixture("../fixtures/tall.webm");

const FILES = [
  ["tone.opus", "audio/ogg", sound("tone.opus")],
  // A recording made as it was streamed, whose file does not say its length.
  ["unknown.webm", "audio/webm", sound("unknown-length.webm")],
  ["broken.mp3", "audio/mpeg", Buffer.from("not a sound at all")],
  ["secret.flac", "audio/flac", sound("tone.flac")],
  ["clip.webm", "video/webm", CLIP],
];

/** Notes each element the page plays a file with, which is in no document. */
const noting = () => {
  window.played = [];
  const { get, set } = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "src");
  Object.defineProperty(HTMLMediaElement.prototype, "src", {
    get,
    set(address) {
      window.played.push(this);
      set.call(this, address);
    },
  });
};

/** What the elements noted say of themselves, the last made last. */
const elements = (app) =>
  app.page.evaluate(() =>
    window.played.map((element) => ({
      tag: element.tagName,
      preload: element.preload,
      paused: element.paused,
      time: element.currentTime,
      volume: element.volume,
      muted: element.muted,
      sink: element.sinkId,
      held: element.hasAttribute("src"),
    })),
  );

const last = async (app) => (await elements(app)).at(-1);

/** Notes what the page asks storage for as a file to play. */
function asking(app) {
  const asked = [];
  app.page.on("request", (request) => {
    if (request.resourceType() === "media") {
      asked.push(request.url());
    }
  });
  return asked;
}

/** Posts every file of `files` in one message to `random`, the one named `secret` covered. */
async function post(app, files, words) {
  const choosing = app.page.waitForEvent("filechooser");
  await app.click("Attach a file", "Button");
  await (
    await choosing
  ).setFiles(files.map(([name, mimeType, buffer]) => ({ name, mimeType, buffer })));
  await app.find(`Remove ${files.at(-1)[0]}`, "Button");
  if (files.some(([name]) => name === "secret.flac")) {
    await app.click("Mark secret.flac as a spoiler", "Button");
  }
  await app.click("Message", "MultilineTextInput");
  await app.page.keyboard.insertText(words);
  await app.page.keyboard.press("Enter");
}

const value = async (app, name) => (await app.find(name, "Slider")).aria.value;

/** Waits until the slider named `name` reads `wanted`. */
const reads = (app, name, wanted) =>
  app.until(async () => (await value(app, name)) === wanted, `${name} at ${wanted}`, 10_000);

/** Whether the position of the player of `title` can be moved. */
const scrubs = async (app, title) => {
  const { aria } = await app.find(`Position in ${title}`, "Slider");
  return aria.on_action?.includes("SetValue") === true;
};

/** The cells a side of the grid `arrow` reads a button by. */
const GRID = 16;

/** Which cells of a grid over the middle of the button named `name` are ink, drawn unlike its
 *  ground (the colour most of the grid is), row by row. */
async function arrow(app, name) {
  const { bounds } = await app.find(name, "Button");
  const across = Array.from({ length: GRID }, (_, at) => 0.2 + (0.6 * (at + 0.5)) / GRID);
  const drawn = await app.colours(
    bounds,
    across.flatMap((y) => across.map((x) => [x, y])),
  );
  const counts = new Map();
  for (const colour of drawn) {
    counts.set(String(colour), (counts.get(String(colour)) ?? 0) + 1);
  }
  const [[most]] = [...counts].sort(([, a], [, b]) => b - a);
  const ground = most.split(",").map(Number);
  return drawn.map(
    (colour) => colour.reduce((sum, v, at) => sum + Math.abs(v - ground[at]), 0) > 90,
  );
}

/** `ink` as `arrow` reads it, turned left for right. */
const mirror = (ink) => ink.map((_, at) => ink[at - (at % GRID) + (GRID - 1 - (at % GRID))]);

/** How many cells two readings of `arrow` differ in. */
const unlike = (a, b) => a.filter((cell, at) => cell !== b[at]).length;

async function sounds({ signed_in }) {
  const app = await signed_in("/", { init: noting, viewport: { width: 1100, height: 1000 } });
  const { keyboard, mouse } = app.page;
  const asked = asking(app);
  await app.click("random", "Link");
  await app.find("random", "Heading");
  await post(app, FILES, "Files to play");
  await app.find("Play clip.webm", "Button");
  await reads(app, "Position in tone.opus", "0:00 of 0:02");
  await app.find("Reveal spoiler", "Button");
  await app.find("broken.mp3", "Button");
  await app.gone("Play broken.mp3", "Button");
  // The sounds alone, each for its length; neither what is covered nor the video.
  assert.equal(asked.length, 3, `asked for ${asked.join(", ")}`);
  assert.deepEqual(
    (await elements(app)).map(({ tag, preload }) => [tag, preload]),
    Array(3).fill(["AUDIO", "metadata"]),
  );
  assert.ok(!(await scrubs(app, "unknown.webm")), "a sound of unknown length is scrubbed");
  await app.shot("rest");
  assert.deepEqual(await audited(app, "rest"), []);

  const tone = () => elements(app).then(([tone]) => tone);
  await app.click("Play tone.opus", "Button");
  await app.find("Pause tone.opus", "Button");
  await app.until(async () => (await tone()).time > 0.3, "the sound to play", 5_000);
  await app.click("Pause tone.opus", "Button");
  await app.find("Play tone.opus", "Button");
  const { time } = await tone();
  assert.ok(time < 1.9, "it was paused only once it had ended");
  await app.page.waitForTimeout(300);
  assert.equal((await tone()).time, time);
  await app.click("Play tone.opus", "Button");
  // To its end, where it stays until it is played again.
  await app.find("Replay tone.opus", "Button");
  await reads(app, "Position in tone.opus", "0:02 of 0:02");
  await app.shot("ended");
  // Away from the button, which shows its ground lit while it is pointed at.
  await mouse.move(5, 5);
  await app.page.waitForTimeout(300);
  const turning = await arrow(app, "Replay tone.opus");
  await app.click("Replay tone.opus", "Button");
  await app.until(async () => (await tone()).time < 1, "the sound to start over", 5_000);
  await app.find("Replay tone.opus", "Button");

  // A press of a key moves it a tenth of a second, and a drag moves it once it is let go.
  const position = (await app.find("Position in tone.opus", "Slider")).bounds;
  const across = position.y + position.height / 2;
  await mouse.move(position.x + position.width - 2, across);
  await mouse.down();
  await mouse.move(position.x + position.width / 2, across, { steps: 4 });
  await reads(app, "Position in tone.opus", "0:01 of 0:02");
  assert.ok((await tone()).time > 1.9, "it moved while the thumb was held");
  await mouse.up();
  await app.until(async () => Math.abs((await tone()).time - 1) < 0.15, "the sound to move", 5_000);
  await app.find("Play tone.opus", "Button");
  const before = (await tone()).time;
  await keyboard.press("ArrowRight");
  await app.until(
    async () => Math.abs((await tone()).time - before - 0.1) < 0.02,
    "a key to move it a step",
    5_000,
  );

  // Muted and heard again, turned down, and the next one played as loud.
  await app.click("Mute tone.opus", "Button");
  await app.find("Unmute tone.opus", "Button");
  assert.equal((await tone()).muted, true);
  await reads(app, "Volume of tone.opus", "0%");
  await app.click("Unmute tone.opus", "Button");
  await app.find("Mute tone.opus", "Button");
  const volume = (await app.find("Volume of tone.opus", "Slider")).bounds;
  await mouse.click(volume.x + volume.width / 2, volume.y + volume.height / 2);
  await keyboard.press("ArrowLeft");
  const { volume: chosen, muted } = await tone();
  assert.ok(!muted && chosen > 0.3 && chosen < 0.6, `the volume is ${chosen}`);
  await app.click("Reveal spoiler", "Button");
  await app.find("Play secret.flac", "Button");
  assert.equal(asked.length, 4);
  assert.equal((await last(app)).volume, chosen);
  await app.shot("revealed");

  // Its end is found by playing to it.
  await app.click("Play unknown.webm", "Button");
  await app.find("Replay unknown.webm", "Button");
  await reads(app, "Position in unknown.webm", "0:02 of 0:02");
  assert.ok(await scrubs(app, "unknown.webm"), "a sound whose end is known is not scrubbed");
  assert.deepEqual(
    app.errors.filter((error) => !/broken/.test(error)),
    [],
  );
  return turning;
}

/** A player as wide as its name needs, from 24rem, up to the message's width: in a column wide
 *  enough for each name, then in one too narrow for the longer two, whose names give way to the
 *  controls beside them. */
async function widths({ signed_in }) {
  const app = await signed_in("/", { viewport: { width: 1800, height: 1000 } });
  await app.click("random", "Link");
  await app.find("random", "Heading");
  const names = [
    "short.opus",
    "a-tone-heard-at-the-start-of-the-day.opus",
    "a-recording-whose-name-runs-on-well-past-the-room-a-player-is-given-in-a-message.opus",
    "another-recording-whose-name-runs-on-further-still-past-the-room-a-player-is-given-in-any-message.opus",
  ];
  await post(
    app,
    names.map((name) => [name, "audio/ogg", sound("tone.opus")]),
    "Named at length",
  );
  for (const name of names) {
    await reads(app, `Position in ${name}`, "0:00 of 0:02");
  }
  const measured = () =>
    Promise.all(names.map(async (name) => (await app.find(name, "Group")).bounds.width));
  const [short, middling, long, longer] = await measured();
  assert.ok(Math.abs(short - 24 * 16) < 1, `a short name's player is ${short} wide, not 24rem`);
  assert.ok(
    short < middling && middling < long && long < longer,
    `players ${[short, middling, long, longer]} wide do not grow with their names`,
  );
  await app.page.setViewportSize({ width: 1100, height: 1000 });
  await app.until(
    async () => (await measured())[3] < longer,
    "the longest name's player to fit the narrower column",
  );
  const narrow = await measured();
  assert.ok(Math.abs(narrow[0] - short) < 1, `${narrow[0]} wide in a narrower column`);
  assert.ok(
    Math.abs(narrow[2] - narrow[3]) < 1 && narrow[3] < longer,
    `the longer two are ${narrow.slice(2)} wide, not the message's width`,
  );
  for (const name of names) {
    const { x, width } = (await app.find(name, "Group")).bounds;
    for (const [control, role] of [
      [`Mute ${name}`, "Button"],
      [`Volume of ${name}`, "Slider"],
    ]) {
      const { bounds } = await app.find(control, role);
      assert.ok(bounds.x + bounds.width <= x + width + 0.5, `${control} lies outside its player`);
    }
  }
  await app.shot("widths");
}

/** The replay arrow turning clockwise right to left, against the reading direction, as `turning`
 *  (the arrow left to right) turns counter-clockwise. */
async function mirrored({ signed_in }, turning) {
  const app = await signed_in("/", { locale: "ar-XB", viewport: { width: 1100, height: 1000 } });
  await app.click(said("random"), "Link");
  // A sound of the newest message, in view.
  const title = "short.opus";
  await app.click(said(`Play ${title}`), "Button");
  await app.find(said(`Replay ${title}`), "Button");
  await app.page.mouse.move(5, 5);
  await app.page.waitForTimeout(300);
  await app.shot("mirrored-ended");
  const turned = await arrow(app, said(`Replay ${title}`));
  // The arrow is no mirror of itself, so that turning it shows.
  assert.ok(unlike(turning, mirror(turning)) >= 16, "the replay arrow reads alike both ways");
  assert.ok(
    unlike(turned, mirror(turning)) * 3 < unlike(turned, turning),
    "right to left, the replay arrow turns as it does left to right",
  );
}

/** The shares of the picture its upper left corner and its middle are at. */
const PLACES = [
  [0.05, 0.1],
  [0.5, 0.5],
];

/** Takes the video at `bounds` over the whole window and back, by its button, by a double click of
 *  its picture, and by the browser's own way out, its one element playing on throughout, slowly so
 *  it does not end. */
async function filling_the_window(app, backend, { x, y, width, height }) {
  const { mouse, keyboard } = app.page;
  const window_full = () => app.page.evaluate(() => document.fullscreenElement !== null);
  const filled = (is) =>
    app.until(async () => (await window_full()) === is, `the window ${is ? "" : "not "}to be full`);
  const made = (await elements(app)).length;
  let reached = 0;
  const plays_on = async (when) => {
    await app.until(async () => (await last(app)).time > reached, `the video to play on ${when}`);
    const { time, paused } = await last(app);
    assert.ok(!paused && time - reached < 1, `it went from ${reached} to ${time} ${when}`);
    assert.equal((await elements(app)).length, made, `another was made to play it ${when}`);
    reached = time;
  };
  await app.click("Play clip.webm", "Button");
  await app.page.evaluate(() => (window.played.at(-1).playbackRate = 0.1));
  reached = (await last(app)).time;

  await app.click("Full screen", "Button");
  await filled(true);
  await app.find("Exit full screen", "Button");
  await plays_on("full screen");
  // The whole window's width, under its controls and nothing else of the app's.
  const whole = { x: 0, y: 0, ...app.page.viewportSize() };
  const across = [
    [0.01, 0.5],
    [0.5, 0.5],
    [0.99, 0.5],
  ];
  const shown = await app.colours(whole, across);
  assert.deepEqual(
    shown.map(([red, green, blue]) => green > 150 && red < 50 && blue < 50),
    [true, true, true],
    `it does not fill the window: ${shown}`,
  );
  assert.deepEqual(await audited(app, `${backend}-full-screen`), []);
  // Its controls go once nothing stirs, and come back with the pointer, as they were.
  const { bounds: position } = await app.find("Position in clip.webm", "Slider");
  const controlled = async () => {
    // The part of it already played, which is white.
    const [colour] = await app.colours(position, [[0.25, 0.5]]);
    return colour.every((part) => part > 200);
  };
  const pointed = () => app.page.evaluate(() => getComputedStyle(document.body).cursor !== "none");
  await app.until(controlled, "its controls to show");
  assert.ok(await pointed(), "the pointer is hidden while its controls show");
  await app.until(async () => !(await controlled()), "its controls to go", 10_000);
  await app.until(async () => !(await pointed()), "the pointer to go with them", 2_000);
  await app.find("Exit full screen", "Button");
  await mouse.move(whole.width / 2, whole.height / 3);
  await app.until(controlled, "its controls to come back", 2_000);
  assert.ok(await pointed(), "the pointer did not come back");
  await app.shot(`${backend}-full-screen-controls`);
  await app.click("Exit full screen", "Button");
  await filled(false);
  await app.find("Full screen", "Button");
  await plays_on("back in its message");
  assert.equal((await app.tree()).focused?.name, "Full screen", "its button has the keyboard back");

  // A press of its picture pauses it, and two take it there and back.
  const middle = [x + width / 2, y + height / 4];
  const { bounds: button } = await app.find("Full screen", "Button");
  await mouse.click(...middle);
  await app.find("Play clip.webm", "Button");
  await app.page.waitForTimeout(600);
  await mouse.click(...middle);
  await app.find("Pause clip.webm", "Button");
  await app.page.waitForTimeout(600);
  await mouse.dblclick(...middle);
  await filled(true);
  await app.find("Exit full screen", "Button");
  await plays_on("by a double click");
  await keyboard.press("Escape");
  await filled(false);
  await app.find("Full screen", "Button");
  await plays_on("after Escape");
  assert.deepEqual((await app.find("Full screen", "Button")).bounds, button, "the list moved");
  await app.click("Full screen", "Button");
  await filled(true);
  await app.page.evaluate(() => document.exitFullscreen());
  await filled(false);
  await app.find("Full screen", "Button");
  await plays_on("after the browser's own way out");
}

/** A video a message draws 64 pixels wide, every control of which lies on it, apart from the rest. */
async function narrow({ signed_in }) {
  const app = await signed_in("/");
  await app.click("random", "Link");
  await app.find("random", "Heading");
  await post(app, [["tall.webm", "video/webm", TALL]], "A tall one");
  const { bounds: poster } = await app.find("Play tall.webm", "Button");
  assert.ok(poster.width < 70, `it is ${poster.width} wide`);
  await app.click("Play tall.webm", "Button");
  await app.find("Pause tall.webm", "Button");
  await app.shot("narrow");
  // Read at once, as the list may yet be moving to where its newest message stays.
  const { nodes } = await app.tree();
  const { bounds: room } = nodes.find(({ role, name }) => role === "Group" && name === "tall.webm");
  assert.deepEqual([room.width, room.height], [poster.width, poster.height], "its room changed");
  const on = ({ bounds: { x, y, width, height } }) =>
    x >= room.x &&
    y >= room.y &&
    x + width <= room.x + room.width &&
    y + height <= room.y + room.height;
  const operated = nodes.filter(
    ({ role, name }) =>
      (role === "Button" && /^(Pause|Mute) tall\.webm$|^Full screen$/.test(name ?? "")) ||
      (role === "Slider" && /tall\.webm$/.test(name ?? "")),
  );
  const told = operated.map(({ name, bounds }) => `${name} at ${JSON.stringify(bounds)}`);
  assert.deepEqual(operated.map(({ name }) => name).sort(), [
    "Full screen",
    "Pause tall.webm",
    "Position in tall.webm",
  ]);
  assert.ok(operated.every(on), `some lie outside ${JSON.stringify(room)}: ${told}`);
  for (const [at, one] of operated.entries()) {
    for (const other of operated.slice(at + 1)) {
      const [a, b] = [one.bounds, other.bounds];
      const apart =
        a.x + a.width <= b.x ||
        b.x + b.width <= a.x ||
        a.y + a.height <= b.y ||
        b.y + b.height <= a.y;
      assert.ok(apart, `${one.name} lies over ${other.name}: ${told}`);
    }
  }
}

async function videos({ signed_in, launch_own }, backend) {
  const browser = await launch_own({ args: BACKENDS[backend] });
  const app = await signed_in("/", { init: noting }, browser);
  const asked = asking(app);
  await app.click("random", "Link");
  const { bounds } = await app.find("Play clip.webm", "Button");
  assert.ok(!asked.some((address) => address.includes("clip")));
  await app.click("Play clip.webm", "Button");
  await app.find("Pause clip.webm", "Button");
  const video = () => last(app);
  // As the browser itself draws the frame, but for what the app's own drawing rounds.
  const drawn = async () => {
    const own = await app.page.evaluate((places) => {
      const video = window.played.at(-1);
      const canvas = new OffscreenCanvas(video.videoWidth, video.videoHeight);
      const context = canvas.getContext("2d");
      context.drawImage(video, 0, 0);
      return places.map(([x, y]) =>
        [...context.getImageData(canvas.width * x, canvas.height * y, 1, 1).data].slice(0, 3),
      );
    }, PLACES);
    return { own, shown: await app.colours(bounds, PLACES) };
  };
  const alike = ({ own, shown }) =>
    own.flat().every((part, index) => Math.abs(part - shown.flat()[index]) <= 3);
  const brightest = (colour) => colour.indexOf(Math.max(...colour));
  // Until its first picture, which is red, the poster stands there: its second, the green one.
  await app.until(
    async () => brightest((await drawn()).shown[1]) === 0,
    "the first picture to take the poster's place",
  );
  // Each second's colour in its turn, on the frame the browser presents then.
  const seen = new Set();
  await app.until(async () => {
    const { shown } = await drawn();
    seen.add(brightest(shown[1]));
    return (await video()).time >= 3;
  }, "the video to end");
  assert.deepEqual([...seen], [0, 1, 2], "the pictures were not all drawn, in their order");
  await app.find("Replay clip.webm", "Button");
  await app.until(async () => alike(await drawn()), "the last picture to stay", 5_000);
  await app.shot(`${backend}-ended`);
  assert.deepEqual(await audited(app, `${backend}-video`), []);

  // Moved while it is not playing, the picture is the one it moved to.
  const position = (await app.find("Position in clip.webm", "Slider")).bounds;
  await app.page.mouse.click(position.x + position.width / 2, position.y + position.height / 2);
  await app.until(
    async () => {
      const told = await drawn();
      return brightest(told.shown[1]) === 1 && alike(told);
    },
    "the picture it was moved to",
    5_000,
  );
  // Under a menu, as any picture is.
  const { x, y, width, height } = bounds;
  await app.page.mouse.click(x + width / 2, y + height / 4, { button: "right" });
  const menu = (await app.find(/./, "Menu")).bounds;
  await app.page.waitForTimeout(300);
  await app.shot(`${backend}-menu`);
  const over = await app.colours(
    { ...menu, x: menu.x + menu.width - 12, width: 8, height: Math.min(menu.height, height / 2) },
    [[0.5, 0.5]],
  );
  assert.ok(brightest(over[0]) !== 1 || over[0][0] > 200, `the menu is under it: ${over}`);
  await app.page.keyboard.press("Escape");
  await app.gone(/./, "Menu");

  await filling_the_window(app, backend, bounds);

  // It stops with its channel, and the browser lets go of it.
  await app.until(async () => !(await video()).paused, "the video to play on", 5_000);
  await app.click("general", "Link");
  await app.until(async () => !(await video()).held, "the video to be let go", 5_000);
  assert.equal((await video()).paused, true);
  assert.deepEqual(
    app.errors.filter((error) => !/broken/.test(error)),
    [],
  );
}

/** A video this browser has no decoder for, which is offered as its file once it is played. */
async function unplayable({ signed_in }) {
  const refusing = () => {
    const { play } = HTMLMediaElement.prototype;
    HTMLMediaElement.prototype.play = function () {
      this.src = "data:video/mp4,nothing";
      return play.call(this);
    };
  };
  const app = await signed_in("/", { init: refusing });
  await app.click("random", "Link");
  await app.click("Play clip.webm", "Button");
  await app.find("clip.webm", "Button");
  await app.gone(/^(Play|Pause) clip\.webm$/, "Button");
  await app.shot("unplayable");
}

/** The speaker chosen for voice chat, which a player is at before it starts. */
async function routed({ signed_in, launch_own }) {
  const devices = {
    args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream"],
  };
  const browser = await launch_own(devices);
  const app = await signed_in("/", { init: noting }, browser);
  await app.click("Settings", "Button");
  await app.fill("Search settings", "speaker");
  await app.click("Speaker, Audio and video", "Button");
  await app.gone("Speaker, Audio and video", "Button");
  await app.click("Speaker", "Button");
  await app.click(/^Fake Audio Output/, "MenuItem");
  await app.goto("/");
  await app.click("random", "Link");
  await app.click("Play clip.webm", "Button");
  await app.until(async () => !(await last(app)).paused, "the video to play");
  for (const { tag, sink } of await elements(app)) {
    assert.notEqual(sink, "", `an ${tag} plays through the system's default`);
  }
  assert.deepEqual(
    app.errors.filter((error) => !/broken/.test(error)),
    [],
  );

  // Safari can be told of no speaker, and iOS of no volume.
  const safari = await signed_in("/", { init: [without_speaker_choice, fixed_volume, noting] });
  await safari.click("random", "Link");
  await safari.click("Play tone.opus", "Button");
  await safari.click("Mute tone.opus", "Button");
  await safari.find("Unmute tone.opus", "Button");
  assert.equal((await elements(safari))[0].muted, true);
  await safari.gone(/^Volume of /, "Slider");
  await safari.shot("fixed-volume");
}

/** As on iOS, where an element's volume is the device's. */
const fixed_volume = () => {
  Object.defineProperty(HTMLMediaElement.prototype, "volume", {
    get: () => 1,
    set() {
      // It is the device's alone.
    },
  });
};

export default async function playing(scenario) {
  const turning = await sounds(scenario);
  for (const backend of Object.keys(BACKENDS)) {
    await videos(scenario, backend);
  }
  await unplayable(scenario);
  await routed(scenario);
  await narrow(scenario);
  await widths(scenario);
  await mirrored(scenario, turning);
}
