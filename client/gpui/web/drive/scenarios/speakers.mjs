// The speaker notification sounds play through: listed once the browser may name its devices,
// chosen in Settings, kept over a reload, and played to, in a browser whose context is sent to the
// device and in one where only an element can be; a browser that can do neither says so.

import assert from "node:assert/strict";
import { without_speaker_choice } from "../calls.mjs";
import { launch } from "../driver.mjs";

/** Notes where each sound is sent: the sinks of the contexts made, and of the elements. */
const noting = () => {
  window.sinks = [];
  const Context = window.AudioContext;
  window.AudioContext = class extends Context {
    constructor(options) {
      super(options);
      window.sinks.push({ context: options?.sinkId ?? "" });
    }
  };
  const { setSinkId } = HTMLMediaElement.prototype;
  HTMLMediaElement.prototype.setSinkId = function (id) {
    window.sinks.push({ element: id });
    return setSinkId.call(this, id);
  };
};

/** As Firefox, whose contexts take no device. */
const elements_alone = () => {
  delete AudioContext.prototype.setSinkId;
};

/** The choice's button, which says what is chosen after its name. */
const CHOICE = /^Notification sounds, /;

/** Opens Settings at the choice of speaker. */
async function at_the_choice(app) {
  await app.click("Settings", "Button");
  await app.fill("Search settings", "notification sounds");
  const found = "Notification sounds, Audio and video";
  await app.click(found, "Button");
  await app.gone(found, "Button");
  return app.find(CHOICE, "Button");
}

/** Opens the choice, and answers what it offers. */
async function offered(app) {
  await app.click(CHOICE, "Button");
  await app.find("System default", "MenuItem");
  return (await app.tree()).nodes
    .filter((node) => node.role === "MenuItem")
    .map((node) => node.name);
}

/** Cuts the event stream off until it has been gone long enough to be heard, and answers where
 *  the sound was sent. */
async function heard(app, stream) {
  await app.page.evaluate(() => (window.sinks.length = 0));
  stream.cut();
  const sinks = await app.until(
    () => app.page.evaluate(() => window.sinks.length > 0 && window.sinks),
    "a sound",
  );
  await app.page.waitForTimeout(500);
  return sinks && app.page.evaluate(() => window.sinks);
}

/** The event stream of `app`'s pages, which can be cut off for good. */
async function stream_of(app) {
  let cut = false;
  const open = new Set();
  await app.page.routeWebSocket(/\/api\/v1\/events/, (socket) => {
    if (cut) {
      socket.close();
      return;
    }
    socket.connectToServer();
    open.add(socket);
  });
  return {
    cut() {
      cut = true;
      for (const socket of open) {
        socket.close();
      }
    },
  };
}

export default async function speakers({ signed_in }) {
  // Nothing is named before the user is asked, and what came of asking takes the button's place.
  const locked = await signed_in("/");
  await at_the_choice(locked);
  assert.deepEqual(await offered(locked), ["Same as voice chat", "System default"]);
  await locked.page.keyboard.press("Escape");
  await locked.gone("System default", "MenuItem");
  await locked.fill("Search settings", "microphone");
  await locked.click("Microphone, Audio and video", "Button");
  await locked.shot("locked");
  await locked.click("Allow microphone", "Button");
  await locked.gone("Allow microphone", "Button");
  await locked.shot("asked");
  assert.deepEqual(locked.errors, []);

  // A browser with devices of its own that lets every page use them.
  const browser = await launch({
    args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream"],
  });
  try {
    for (const [way, also] of [
      ["context", undefined],
      ["element", elements_alone],
    ]) {
      const app = await signed_in(null, { init: [also, noting] }, browser);
      const stream = await stream_of(app);
      await app.goto("/");
      await at_the_choice(app);
      const names = await offered(app);
      const chosen = names.find((name) => /^Fake Audio Output/.test(name));
      assert.ok(chosen, `no speaker among ${names.join(", ")}`);
      await app.shot(`${way}-offered`);
      await app.click(chosen, "MenuItem");
      const kept = await app.until(
        () =>
          app.page.evaluate(
            (name) =>
              Object.values(localStorage)
                .map((value) => {
                  try {
                    return JSON.parse(value);
                  } catch {
                    return undefined;
                  }
                })
                .find((value) => value?.label === name),
            chosen,
          ),
        "the choice to be kept",
      );
      const sinks = await heard(app, stream);
      assert.deepEqual(
        sinks,
        way === "context" ? [{ context: kept.id }] : [{ context: "" }, { element: kept.id }],
      );
    }

    const safari = await signed_in("/", { init: without_speaker_choice }, browser);
    await at_the_choice(safari);
    assert.deepEqual(await offered(safari), ["Same as voice chat", "System default"]);
    await safari.shot("no-choice");
    assert.deepEqual(safari.errors, []);
  } finally {
    await browser.close();
  }
}
