// A dialog that holds enough to fill a phone's screen fills it, edge to edge but for what the
// system draws over the edges, and a small one keeps its margins. Whether a screen is a phone's is
// its pointer's to say, whatever its size: a wide page with only a finger fills, and a narrow one
// with a mouse keeps the margins.

import assert from "node:assert/strict";
import { Finger, PHONE } from "../touch.mjs";

const { width, height } = PHONE.viewport;
const LATEST = /^Morning! Is everyone around.*\(59\)$/;

/** The colours drawn at the corners of the screen, and where the dialog's title begins. */
async function ground(app) {
  const screen = { x: 0, y: 0, width, height };
  const inset = [2 / width, 2 / height];
  const [title, ...corners] = await app.colours(screen, [
    [8 / width, 40 / height],
    ...[inset[0], 1 - inset[0]].flatMap((x) => [inset[1], 1 - inset[1]].map((y) => [x, y])),
  ]);
  return { title, corners };
}

/** Whether the open dialog reaches the page's start edge: the ground beside its X, inside it, is
 *  the colour at the edge level with the X. */
async function reaches_the_edge(app) {
  const close = await app.find("Close", "Button");
  const { width, height } = app.page.viewportSize();
  const y = close.middle.y / height;
  const [edge, inside] = await app.colours({ x: 0, y: 0, width, height }, [
    [1 / width, y],
    [(close.bounds.x - 4) / width, y],
  ]);
  return String(edge) === String(inside);
}

async function put_away(app, dialog) {
  await app.page.keyboard.press("Escape");
  await app.gone(dialog, "Dialog");
}

export default async function filling({ signed_in }) {
  for (const [what, context, fills] of [
    [
      "a wide page with only a finger",
      { viewport: { width: 1280, height: 800 }, hasTouch: true, isMobile: true },
      true,
    ],
    ["a narrow page with a mouse", { viewport: PHONE.viewport }, false],
  ]) {
    const page = await signed_in("/", context);
    await page.press("Settings", "Button");
    await page.find("Settings", "Dialog");
    await page.shot(what.replaceAll(" ", "-"));
    assert.equal(await reaches_the_edge(page), fills, `Settings on ${what}`);
    assert.deepEqual(page.errors, []);
    await page.close();
  }

  const app = await signed_in("/", PHONE);
  const finger = await Finger.on(app);

  /** Has `open` open the dialog named `dialog`, and checks whether it fills the screen. */
  const opened = async (dialog, open, { fills = true, writes } = {}) => {
    await open();
    await app.find(dialog, "Dialog");
    await finger.resting("Close", "Button");
    await app.shot(String(dialog).replaceAll(/\W+/g, "-"));
    const { title, corners } = await ground(app);
    const filled = corners.every((corner) => String(corner) === String(title));
    assert.equal(filled, fills, `${dialog}: ${corners.join("; ")} around ${title}`);
    // A field that holds the focus as the dialog opens raises the phone's keyboard over it, so
    // only what is there to be written in has one that does.
    const { focused } = await app.tree();
    const field = focused?.role === "TextInput" ? focused.name : undefined;
    if (fills) {
      assert.equal(field, writes, `what ${dialog} opened writing in`);
    }
  };
  const pressed = (name) => () => finger.press(name, "Button");
  // Where a settings dialog has to be scrolled to a button, as a screen reader would press it.
  const reached = (name) => () => app.press(name, "Button");

  await opened("Settings", pressed("Settings"));
  // Bots are a developer's.
  await app.section("Developer");
  await app.press("Developer mode", "CheckBox");
  await opened("Your bots", reached("Your bots"));
  await put_away(app, "Your bots");
  await app.settings_list();
  await opened("About Aspen", reached("About Aspen"));
  await put_away(app, "About Aspen");
  await app.section("Account");
  await opened("Sign-in and security", reached("Sign-in and security"));
  await put_away(app, "Sign-in and security");
  await opened("Your profile", reached("Edit profile"), { writes: "Display name" });
  await put_away(app, "Your profile");
  await app.section("Developer");
  await app.press("Developer mode", "CheckBox");
  await put_away(app, "Settings");
  await opened(/ settings$/, pressed("Community settings"));
  await put_away(app, / settings$/);
  await opened(/^Invite people/, pressed("Invite people"), { fills: false });
  await put_away(app, /^Invite people/);

  await finger.press(/^general/, "Link");
  await opened("Search messages", pressed("Search messages"), { writes: "Words" });
  await put_away(app, "Search messages");
  const asked = async () => {
    await finger.press(/^Add a file or a poll/, "Button");
    await finger.press(/poll/i, "MenuItem");
  };
  await opened("New poll", asked, { writes: "Question" });
  await put_away(app, "New poll");
  await opened("Reactions", async () => {
    await finger.hold(await finger.resting(LATEST));
    await finger.up();
    await finger.press("View reactions", "Button");
  });
  await put_away(app, "Reactions");

  // Beneath a notch and above a home indicator, which cover what is drawn there.
  const [notch, indicator] = [47, 34];
  await finger.session.send("Emulation.setSafeAreaInsetsOverride", {
    insets: { top: notch, bottom: indicator },
  });
  await finger.press("Search messages", "Button");
  await finger.resting("Close", "Button");
  await app.shot("beneath-a-notch");
  const at = (y) => [0.5, y / height];
  const [covered, first, last, under] = await app.colours({ x: 0, y: 0, width, height }, [
    at(notch - 2),
    at(notch + 2),
    at(height - indicator - 2),
    at(height - indicator + 2),
  ]);
  assert.deepEqual(first, last);
  assert.notDeepEqual(covered, first);
  assert.notDeepEqual(under, last);
  assert.deepEqual(app.errors, []);
}
