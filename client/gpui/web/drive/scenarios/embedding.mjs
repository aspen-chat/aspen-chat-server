// A video link's player in the web build: the provider's own page, in a frame under the canvas that
// shows through it. Drawn through WebGL and through WebGPU, it is covered by what the app draws over
// it, moves with the messages, is cut where they are, and is given the pointer, the wheel, and the
// keyboard where it shows and nowhere else; it is asked for once, when it is played, and goes on as
// it was until its channel is left.

import assert from "node:assert/strict";
import { audited } from "../audit.mjs";
import { BACKENDS } from "../driver.mjs";
import { given } from "../frames.mjs";
import { Finger } from "../touch.mjs";

const LATEST = /^Morning! Is everyone around.*\(59\)$/;
const VIDEO = {
  url: "https://www.youtube.com/watch?v=aspen",
  title: "A walk among aspens",
  description: null,
  siteName: "YouTube",
  imageUrl: null,
  imageWidth: null,
  imageHeight: null,
  themeColor: null,
  video: { src: "https://www.youtube-nocookie.com/embed/aspen", width: 640, height: 360 },
};

/** A provider's page: a button at its left edge and one at its right, one that asks for the full
 *  screen low down, and its middle of one colour, with what it was given. The buttons keep clear
 *  of its top 40 px, of its middle row, and of each other in a player as narrow as 320 px wide and
 *  180 high, where what is read of it is read. */
const PLAYER = `<!doctype html><title>player</title>
<style>
  html, body { margin: 0; height: 100%; background: rgb(0, 200, 0); }
  button { position: absolute; width: 90px; height: 40px; border: 0; }
  button:hover { background: rgb(0, 0, 250); }
  #first { left: 0; top: 40px }
  #whole { left: 100px; bottom: 10px }
  #last { right: 0; bottom: 40px }
  #list { position: absolute; left: 0; bottom: 0; width: 90px; height: 50px; overflow: auto }
  #list > div { height: 100px }
</style>
<button id="first">First</button>
<button id="whole">Whole</button>
<button id="last">Last</button>
<div id="list" tabindex="-1"><div></div></div>
<script>
  window.seen = { id: Math.random(), presses: 0, keys: "", at: undefined };
  addEventListener("pointerdown", () => (seen.presses += 1));
  addEventListener("keydown", ({ key }) => (seen.keys += key));
  addEventListener("focusin", ({ target }) => (seen.at = target.id));
  whole.onclick = () => document.documentElement.requestFullscreen();
</script>`;
const GREEN = [0, 200, 0];
const BLUE = [0, 0, 250];

/** The record a message is in a deployment that found a player for its link, everywhere in `value`:
 *  the server asks the provider itself, which no check may. */
function with_players(value) {
  if (Array.isArray(value)) {
    value.forEach(with_players);
  } else if (value && typeof value === "object") {
    if (value.linkPreviews && LATEST.test(value.content)) {
      value.content = `Watch ${VIDEO.url}`;
      value.linkPreviews = [VIDEO];
    } else {
      Object.values(value).forEach(with_players);
    }
  }
  return value;
}

/** Has `page` read every message with its player, by a request and by the stream alike, and answers
 *  how often the provider's page has been asked for. */
async function giving_players(page) {
  const asked = { times: 0 };
  await page.route("https://www.youtube-nocookie.com/**", (route) => {
    asked.times += 1;
    return route.fulfill({ contentType: "text/html", body: PLAYER });
  });
  await page.route(/\/channels\/[^/]+\/messages\?/, async (route) => {
    const answer = await route.fetch();
    await route.fulfill({ response: answer, json: with_players(await answer.json()) });
  });
  await page.routeWebSocket(/\/api\/v1\/events/, (socket) => {
    const server = socket.connectToServer();
    server.onMessage((text) => socket.send(JSON.stringify(with_players(JSON.parse(text)))));
  });
  return asked;
}

/** The name the app's keyboard is at. */
const focused = async (app) => (await app.tree()).focused?.name;

const unlike = ([drawn], colour) =>
  drawn.some((part, index) => Math.abs(part - colour[index]) > 10);

/** Checks that the player is drawn to each edge of `bounds` and no further. */
async function edged(app, { x, y, width, height }, when) {
  const wide = { x: x - 4, y: y - 4, width: width + 8, height: height + 8 };
  const across = (at) => (at + 4) / wide.width;
  const down = (at) => (at + 4) / wide.height;
  const middle = [across(width / 2), down(height / 2)];
  const inside = [
    [across(1.5), middle[1]],
    [across(width - 1.5), middle[1]],
    [middle[0], down(1.5)],
    [middle[0], down(height - 1.5)],
  ];
  const outside = [
    [across(-1.5), middle[1]],
    [across(width + 1.5), middle[1]],
    [middle[0], down(-1.5)],
    [middle[0], down(height + 1.5)],
  ];
  const drawn = (await app.colours(wide, [...inside, ...outside])).map(
    (colour) => !unlike([colour], GREEN),
  );
  assert.deepEqual(drawn, [true, true, true, true, false, false, false, false], when);
}

/** Checks every frame the browser shows while `moving` goes on: the player fills its place in each,
 *  with nothing between it and the border the app draws around it. */
async function in_step(app, moving) {
  const session = await app.context.newCDPSession(app.page);
  const shown = [];
  let refused;
  const framed = ({ data, sessionId }) => {
    shown.push(data);
    session.send("Page.screencastFrameAck", { sessionId }).catch((error) => {
      refused ??= error;
    });
  };
  session.on("Page.screencastFrame", framed);
  await session.send("Page.startScreencast", { format: "png" });
  let failed;
  try {
    await moving();
  } catch (error) {
    failed = error;
  }
  // However `moving` went, the screencast ends here, before the scenario goes on to close the page.
  // A frame can still come once it is asked to stop, and is not acknowledged: the acknowledgement
  // would reach a session already detached, which refuses it.
  session.off("Page.screencastFrame", framed);
  for (const ending of [() => session.send("Page.stopScreencast"), () => session.detach()]) {
    await ending().catch((error) => {
      failed ??= error;
    });
  }
  failed ??= refused;
  if (failed) {
    throw failed;
  }
  const { x, width } = (await app.find(VIDEO.title, "Iframe")).bounds;
  const read = await app.page.evaluate(
    async ([shown, across]) => {
      const read = [];
      for (const png of shown) {
        const bytes = Uint8Array.from(atob(png), (char) => char.charCodeAt(0));
        const bitmap = await createImageBitmap(new Blob([bytes]));
        const context = new OffscreenCanvas(1, bitmap.height).getContext("2d");
        context.drawImage(bitmap, -across, 0);
        const { data } = context.getImageData(0, 0, 1, bitmap.height);
        const at = (y) => [...data.slice(4 * y, 4 * y + 3)];
        const green = (y) => at(y).join() === "0,200,0";
        const top = Array.from({ length: bitmap.height }, (_, y) => y).find(green);
        read.push({ top, above: at(top - 1) });
      }
      return read;
    },
    [shown, x + width / 2],
  );
  const places = new Set(read.map(({ top }) => top));
  assert.ok(places.size >= 4, `the player was shown at ${[...places]}, which is not moving`);
  const edges = new Set(read.map(({ above }) => above.join()));
  assert.equal(edges.size, 1, `something else shows over the player as it moves: ${[...edges]}`);
}

async function playing({ signed_in, launch_own }, backend) {
  const browser = await launch_own({ args: BACKENDS[backend] });
  const app = await signed_in(null, { viewport: { width: 1000, height: 800 } }, browser);
  const { mouse, keyboard } = app.page;
  const asked = await giving_players(app.page);
  await app.goto("/");
  await app.find(`Play ${VIDEO.title}`, "Button");
  assert.equal(asked.times, 0, "a provider is asked for something nobody played");
  await app.click(`Play ${VIDEO.title}`, "Button");
  const frame = async () => (await app.find(VIDEO.title, "Iframe")).bounds;
  const player = () => app.page.frame({ url: VIDEO.video.src });
  const seen = () => player().evaluate(() => window.seen);
  const shows = async (colour, at, what) => {
    let drawn;
    await app.until(
      async () => {
        [drawn] = await app.colours(await frame(), [at]);
        return drawn.every((part, index) => Math.abs(part - colour[index]) <= 3);
      },
      () => `${what} to be ${colour}, not ${drawn}`,
      5_000,
    );
  };
  await frame();
  await shows(GREEN, [0.5, 0.5], "the player's middle");
  const { id } = await seen();
  await given(app, "player");
  // Round where the card is, square where its words go on below.
  const corners = [
    [0.001, 0.002],
    [0.999, 0.002],
    [0.001, 0.998],
    [0.999, 0.998],
  ];
  const drawn = await app.colours(await frame(), corners);
  assert.deepEqual(
    drawn.map((colour) => colour.join() === GREEN.join()),
    [false, false, true, true],
  );
  assert.deepEqual(await audited(app, `${backend}-playing`), []);

  // The pointer is the page's where it shows, and the app's as soon as it is elsewhere.
  const { x, y, width, height } = await frame();
  const first = [x + 45, y + 60];
  const last = [x + width - 45, y + height - 60];
  await mouse.move(...first);
  await shows(BLUE, [5 / width, 65 / height], "the player's button under the pointer");
  const cursor = () =>
    app.page.evaluate(
      ([x, y]) => getComputedStyle(document.elementFromPoint(x, y)).cursor,
      [90, 151],
    );
  const random = await app.find("random", "Link");
  const beside = [[0.9, 0.5]];
  const [unhovered] = await app.colours(random.bounds, beside);
  await mouse.move(random.middle.x, random.middle.y);
  await app.until(
    async () => String((await app.colours(random.bounds, beside))[0]) !== String(unhovered),
    "a link to light up under a pointer come from the player",
    5_000,
  );
  assert.equal(await cursor(), "pointer");
  await shows([239, 239, 239], [5 / width, 65 / height], "the player's button left");

  // So is the keyboard, once pressed there, and the app knows.
  await app.click("Message", "MultilineTextInput");
  assert.equal(await focused(app), "Message");
  await mouse.click(...first);
  await app.until(async () => (await focused(app)) === VIDEO.title, "the app to know of the press");
  await keyboard.type("k");
  let now = await seen();
  assert.deepEqual([now.presses, now.keys, now.at], [1, "k", "first"]);
  await app.click("Message", "MultilineTextInput");
  await keyboard.type("hello");
  await app.until(
    async () => (await app.find("Message", "MultilineTextInput")).aria.value === "hello",
    "the message to be typed",
  );
  assert.equal((await seen()).keys, "k");
  await keyboard.press("ControlOrMeta+a");
  await keyboard.press("Backspace");

  // Tab goes through the player in its place, both ways.
  await mouse.click(...last);
  await app.until(async () => (await seen()).at === "last", "the last button to be pressed");
  await keyboard.press("Tab");
  // To the card's title under it, a link named by its words.
  const at_title = async () => {
    const { focused: link, nodes } = await app.tree();
    const words = nodes.filter(({ key }) => link?.children.includes(key));
    return link?.role === "Link" && words.some(({ name }) => name === VIDEO.title);
  };
  await app.until(at_title, "Tab to leave the player");
  await keyboard.press("Tab");
  await app.until(async () => (await focused(app)) === "Remove your 👍", "Tab to leave the card");
  await keyboard.press("Shift+Tab");
  await app.until(at_title, "Shift+Tab to reach the card's title");
  await player().evaluate(() => (window.seen.at = undefined));
  await keyboard.press("Shift+Tab");
  for (const button of ["last", "whole", "first"]) {
    await app.until(async () => (await seen()).at === button, `Shift+Tab to reach ${button}`);
    await keyboard.press("Shift+Tab");
  }
  await app.until(
    async () => (await focused(app)) !== VIDEO.title,
    "Shift+Tab to leave the player",
  );
  await player().evaluate(() => (window.seen.at = undefined));
  await keyboard.press("Tab");
  await app.until(async () => (await seen()).at === "first", "Tab to reach the player");
  assert.equal(await focused(app), VIDEO.title);

  // A menu over the player covers it, its shadow falls on it, and it takes the press. It opens
  // from a press on the message above the player, downward; where the window has too little room
  // below that for it to reach over the player's top, it opens instead from a press on the card
  // below the player (its provider's name), upward over it. The player is sampled above its
  // buttons, which start 40 px down, where it is green whatever the menu's width puts beside it.
  const band = y + 20;
  const covers = ({ y: top, height: tall }) => top < band && top + tall > band;
  let opening = [x + 30, y - 17];
  await mouse.click(...opening, { button: "right" });
  if (!covers((await app.find(/./, "Menu")).bounds)) {
    await keyboard.press("Escape");
    await app.gone("Copy text", "MenuItem");
    opening = [x + 30, y + height + 40];
    await mouse.click(...opening, { button: "right" });
  }
  const item = await app.find("Copy text", "MenuItem");
  assert.ok(covers((await app.find(/./, "Menu")).bounds), "the menu does not cover the player");
  const { presses } = await seen();
  assert.ok(unlike(await app.colours(item.bounds, [[0.95, 0.5]]), GREEN), "the menu is under it");
  await app.until(
    async () => {
      const menu = (await app.find(/./, "Menu")).bounds;
      const beside = { x: menu.x + menu.width, y: band, width: 4, height: 4 };
      const [[red, green]] = await app.colours(beside, [[0.1, 0.5]]);
      return red < 5 && green > 100 && green < 198;
    },
    "the menu's shadow on it",
    5_000,
  );
  await app.shot(`${backend}-menu`);
  await mouse.click(item.middle.x, item.middle.y);
  await app.gone("Copy text", "MenuItem");
  assert.equal((await seen()).presses, presses, "the menu's press reached the player");
  // A press beside a menu only closes it, and while it is open the page is given nothing else.
  await mouse.click(...opening, { button: "right" });
  await app.find("Copy text", "MenuItem");
  await mouse.move(x + 5, y + height - 30);
  await mouse.wheel(0, 50);
  // The last button's right end, clear of a menu that opened at the player's left.
  const clear = [x + width - 10, y + height - 60];
  const open = (await app.find(/./, "Menu")).bounds;
  assert.ok(clear[0] > open.x + open.width, "the press beside the menu falls on it");
  await mouse.click(...clear);
  await app.gone("Copy text", "MenuItem");
  assert.equal(
    (await seen()).presses,
    presses,
    "the press that closed the menu reached the player",
  );
  const scrolled_to = await player().evaluate(() => window.list.scrollTop);
  assert.equal(scrolled_to, 0, "the wheel reached the player under a menu");
  assert.equal((await frame()).y, y, "the messages scrolled under a menu");
  await mouse.click(...last);
  await app.until(async () => (await seen()).presses === presses + 1, "the next press to reach it");

  // So does what a dialog dims, and the dialog itself.
  await app.click("Invite people", "Button");
  await app.find(/./, "Dialog");
  await app.page.waitForTimeout(500);
  await app.shot(`${backend}-dialog`);
  const [[, dimmed]] = await app.colours({ x, y, width, height }, [[0.99, 0.9]]);
  assert.ok(dimmed < 198 && dimmed > 100, `the dialog does not dim it: ${dimmed}`);
  // Where the dialog's card lies over the player, nothing of the player shows, dimmed or not,
  // whatever of the card's (its ground, words, or fields) is drawn there. The card is read as the
  // box around what the dialog holds, since the dialog's own node covers the dimmed window too.
  const tree = await app.tree();
  const held = [];
  for (let reached = tree.all(/./, "Dialog")[0].children; reached.length > 0;) {
    const found = tree.nodes.filter(({ key }) => reached.includes(key));
    held.push(...found);
    reached = found.flatMap(({ children }) => children);
  }
  const boxes = held.map(({ bounds }) => bounds).filter(({ width, height }) => width && height);
  const card = {
    x: Math.min(...boxes.map((b) => b.x)),
    y: Math.min(...boxes.map((b) => b.y)),
  };
  card.width = Math.max(...boxes.map((b) => b.x + b.width)) - card.x;
  card.height = Math.max(...boxes.map((b) => b.y + b.height)) - card.y;
  const left = Math.max(x, card.x) + 4;
  const top = Math.max(y, card.y) + 4;
  const shared = {
    x: left,
    y: top,
    width: Math.min(x + width, card.x + card.width) - 4 - left,
    height: Math.min(y + height, card.y + card.height) - 4 - top,
  };
  assert.ok(
    shared.width > 40 && shared.height > 40,
    `the dialog covers too little of the player to tell: ${JSON.stringify([shared, card])}`,
  );
  const cells = Array.from({ length: 12 }, (_, at) => (at + 0.5) / 12);
  const showing = (
    await app.colours(
      shared,
      cells.flatMap((down) => cells.map((across) => [across, down])),
    )
  ).filter(([red, green, blue]) => green - red > 60 && green - blue > 60);
  assert.deepEqual(showing, [], "the player shows through the dialog");
  await mouse.click(x + width - 5, y + height / 2);
  await app.gone(/./, "Dialog");
  assert.equal(
    (await seen()).presses,
    presses + 1,
    "the press that left the dialog reached the player",
  );

  // Scrolling over it scrolls the page it shows first, then the messages; it moves with them.
  await mouse.move(x + 5, y + height - 30);
  await mouse.wheel(0, 50);
  await app.until(
    () => player().evaluate(() => window.list.scrollTop === 50),
    "the page to scroll",
  );
  assert.equal((await frame()).y, y);
  await mouse.move(x + width / 2, y + height / 2);
  const typed = (await app.find("Message", "MultilineTextInput")).bounds;
  const below = async () => (await frame()).y + height > typed.y + 20;
  // As many turns as it takes, from where it starts, to carry it below the messages' end, where
  // they cut it, with its top still in view.
  await in_step(app, async () => {
    for (let turn = 0; turn < 16 && !(await below()); turn++) {
      await mouse.wheel(0, -45);
      await app.page.waitForTimeout(40);
    }
  });
  await app.until(below, "the messages to scroll");
  const low = await frame();
  assert.ok(low.y + low.height > typed.y, "the player does not reach below the messages");
  const under = { ...typed, width: 40 };
  assert.ok(unlike(await app.colours(under, [[0.9, 0.1]]), GREEN), "it shows below the messages");
  await app.shot(`${backend}-scrolled`);
  const { presses: scrolled } = await seen();
  await mouse.click(under.x + 20, under.y + under.height / 2);
  await app.until(async () => (await focused(app)) === "Message", "the field to take the press");
  assert.equal((await seen()).presses, scrolled, "the player took a press below the messages");

  // Out of view and back, as it was. Its message, which focus was last in, is still drawn there,
  // for Tab to come back to.
  await mouse.move(x + width / 2, 200);
  await mouse.wheel(0, -1500);
  await app.until(async () => (await frame()).y > typed.y, "the player to leave the view");
  assert.ok(unlike(await app.colours(under, [[0.9, 0.1]]), GREEN), "it shows below the messages");
  assert.equal((await seen()).id, id);
  await mouse.wheel(0, 3000);
  await app.until(async () => Math.abs((await frame()).y - y) < 1, "the player to come back");
  await shows(GREEN, [0.5, 0.5], "the player come back");

  // In another size of window.
  await app.page.setViewportSize({ width: 820, height: 700 });
  // Narrower or wider: at this width the member list makes way, and the messages take its room.
  await app.until(async () => (await frame()).width !== width, "the player to fit");
  await app.page.waitForTimeout(300);
  await edged(app, await frame(), "in a smaller window");
  await app.page.setViewportSize({ width: 1000, height: 800 });
  await app.until(async () => (await frame()).width === width, "the player's own width");

  // Full screen: the player alone, and the app right afterwards.
  await app.page.waitForTimeout(300);
  await mouse.click(x + 145, y + height - 30);
  await app.until(
    () => app.page.evaluate(() => document.fullscreenElement?.tagName === "IFRAME"),
    "the player to be full screen",
  );
  await app.page.waitForTimeout(500);
  await app.shot(`${backend}-full-screen`);
  const screen = await app.page.evaluate(() => ({
    x: 0,
    y: 0,
    width: innerWidth,
    height: innerHeight,
  }));
  const ends = [
    [0.01, 0.01],
    [0.99, 0.01],
    [0.01, 0.5],
    [0.99, 0.5],
  ];
  assert.deepEqual(
    await app.colours(screen, ends),
    ends.map(() => GREEN),
  );
  await app.page.evaluate(() => document.exitFullscreen());
  await app.page.waitForTimeout(500);
  assert.deepEqual(await frame(), { x, y, width, height });
  await edged(app, await frame(), "after the full screen");
  await app.shot(`${backend}-back`);

  // Leaving the channel ends it, as leaving the page it is on would.
  assert.equal((await seen()).id, id, "the player was loaded again");
  assert.equal(asked.times, 1);
  await app.click("random", "Link");
  await app.gone(VIDEO.title, "Iframe");
  await app.until(() => app.page.frames().length === 1, "the player to be let go");
  await app.click("general", "Link");
  await app.find(`Play ${VIDEO.title}`, "Button");
  assert.deepEqual(app.errors, []);
  await app.close();
}
/** Draws one finger from a place down by `by`: what is beneath decides who scrolls, as no wheel
 *  would. */
async function swiped(app, x, y, by) {
  const finger = await Finger.on(app);
  await finger.down({ x, y });
  await finger.move({ x, y: y + by }, 160);
  await finger.up();
}

/** The player under a finger: a tap is its own, and a swipe across it moves the messages. */
async function touched({ signed_in, launch_own }) {
  const browser = await launch_own();
  const viewport = { width: 420, height: 800 };
  const app = await signed_in(null, { viewport, hasTouch: true, isMobile: true }, browser);
  await giving_players(app.page);
  await app.goto("/");
  const tap = async (name, role) => {
    const { x, y } = (await app.find(name, role)).middle;
    await app.page.touchscreen.tap(x, y);
  };
  await tap(/^general/, "Link");
  await tap(`Play ${VIDEO.title}`, "Button");
  const { x, y, width, height } = (await app.find(VIDEO.title, "Iframe")).bounds;
  const player = app.page.frame({ url: VIDEO.video.src });
  await player.waitForSelector("#first");
  await app.page.touchscreen.tap(x + 45, y + 60);
  await app.until(
    () => player.evaluate(() => window.seen.at === "first"),
    "the player to be tapped",
  );
  await swiped(app, x + width / 2, y + height / 2, 120);
  await app.until(
    async () => (await app.find(VIDEO.title, "Iframe")).bounds.y > y + 60,
    "the messages to follow the finger",
  );
  assert.deepEqual(app.errors, []);
  await app.close();
}

/** The player where a page's pixel is not one of the screen's, at edges that fall between them. */
async function scaled({ signed_in, launch_own }, backend) {
  for (const scale of [1.25, 1.5]) {
    const args = [`--force-device-scale-factor=${scale}`, "--window-size=1000,800"];
    const browser = await launch_own({ args: [...BACKENDS[backend], ...args] });
    // As the browser itself has it: what Playwright would put in its stead scales no canvas.
    const app = await signed_in(null, { viewport: null }, browser);
    await giving_players(app.page);
    await app.goto("/");
    assert.equal(await app.page.evaluate(() => devicePixelRatio), scale);
    await app.click(`Play ${VIDEO.title}`, "Button");
    for (const by of [0, -37, -23]) {
      const { bounds, middle } = await app.find(VIDEO.title, "Iframe");
      await app.page.mouse.move(middle.x, middle.y);
      await app.page.mouse.wheel(0, by);
      await app.page.waitForTimeout(700);
      const now = (await app.find(VIDEO.title, "Iframe")).bounds;
      assert.ok(by === 0 || now.y > bounds.y, "nothing scrolled");
      await app.shot(`${backend}-${scale}-${by}`);
      await edged(app, now, `at ${scale}, scrolled by ${by}`);
    }
    await app.close();
  }
}

export default async function embedding(scenario) {
  await touched(scenario);
  for (const backend of Object.keys(BACKENDS)) {
    await playing(scenario, backend);
    await scaled(scenario, backend);
  }
}
