// What the page says when the app cannot go on: it panics, its module cannot be fetched, or the
// browser gives it nothing to draw with. The words are the reader's language's, the button has the
// focus and reloads, and nothing of the failed app stays connected.

import assert from "node:assert/strict";
import { App, launch } from "../driver.mjs";

/** The failure page's parts, once it is shown. */
async function failure(app) {
  const page = app.page.getByRole("main");
  await page.waitFor();
  return {
    heading: await page.getByRole("heading").innerText(),
    cause: await page.getByRole("paragraph").innerText(),
    button: page.getByRole("button"),
  };
}

/** Has the app panic, as a defect in it would. */
function panic(app) {
  return app.page.evaluate(async () => {
    const module = await import(new URL("/aspen_web.js", window.location.href).href);
    try {
      module.panic_in_drawing();
    } catch {
      // The trap the panic ended in.
    }
  });
}

export default async function failing({ origin, open, signed_in }) {
  const app = await signed_in();
  const sockets = [];
  app.page.on("websocket", (socket) => sockets.push(socket));
  await app.goto("/");
  await app.click("random");
  await app.find("random", "Heading");
  const address = () => new URL(app.page.url()).pathname;
  const at = address();
  assert.match(at, /\/channels\//);
  await app.until(() => sockets.some((socket) => !socket.isClosed()), "the event stream");

  await panic(app);
  let shown = await failure(app);
  assert.equal(shown.heading, "Something went wrong");
  assert.match(shown.cause, /^Aspen stopped working\. Reload/);
  assert.equal(await app.page.title(), "Something went wrong");
  assert.equal(await app.page.locator("canvas, textarea").count(), 0, "the app is still drawn");
  assert.equal(
    await shown.button.evaluate((button) => button === document.activeElement),
    true,
    "the button does not have the focus",
  );
  await app.shot("panicked");
  console.log(await app.page_tree());
  await app.until(() => sockets.every((socket) => socket.isClosed()), "the event stream to close");
  assert.ok(app.errors.some((error) => error.includes("the driver asked for a panic")));

  // Enter presses it, and the app comes back to the same place.
  await Promise.all([app.page.waitForEvent("load"), app.page.keyboard.press("Enter")]);
  await app.find("random", "Heading");
  assert.equal(address(), at);

  // In the language the app shows, running its way, in its colours.
  const mirrored = await open({ colorScheme: "dark" });
  await mirrored.goto("/");
  await mirrored.page.evaluate(() => window.localStorage.setItem("aspen.language", "ar-XB"));
  await mirrored.goto("/");
  assert.equal(await mirrored.page.locator("html").getAttribute("lang"), "ar-XB");
  await panic(mirrored);
  shown = await failure(mirrored);
  // Each word is set right to left by the marks around it.
  assert.notEqual(shown.heading, "Something went wrong");
  assert.equal(await mirrored.page.getByRole("main").getAttribute("dir"), "rtl");
  await mirrored.shot("right-to-left");

  // Before the app has run, in the browser's language.
  const spanish = await open({ locale: "es-MX" });
  await spanish.page.route("**/aspen_web_bg.wasm", (route) => route.abort());
  await spanish.page.goto(origin);
  shown = await failure(spanish);
  assert.equal(shown.heading, "Algo salió mal");
  assert.match(shown.cause, /^No se pudo cargar Aspen\./);
  assert.equal(await shown.button.innerText(), "Recargar");
  assert.equal(await spanish.page.locator("html").getAttribute("lang"), "es");
  await spanish.shot("not-loaded");

  const blind = await launch({ args: ["--disable-gpu", "--disable-3d-apis"] });
  try {
    const undrawn = await App.open(blind, origin, app.directory, { colorScheme: "dark" });
    await undrawn.page.goto(origin);
    shown = await failure(undrawn);
    assert.match(shown.cause, /neither WebGPU nor WebGL 2/);
    undrawn.shots = 50;
    await undrawn.shot("no-graphics");
  } finally {
    await blind.close();
  }
}
