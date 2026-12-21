// Drives the GPUI client's web build in headless Chromium. The app draws on one canvas, so its
// controls are found in the accessibility tree it hands the driver (a build made with
// `build.py --automation`), and then pressed and typed into as a person would, through the page's
// own pointer and keys. What a screen reader is handed of that tree, and may do through it, is
// checked apart (`mirrored.mjs` and the scenarios that import it).

import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { join } from "node:path";

// Playwright as the web client's end-to-end tests have it (`@playwright/test` depends on it).
const app = createRequire(new URL("../../../packages/app/package.json", import.meta.url));
const { chromium } = createRequire(app.resolve("@playwright/test"))("playwright");

/** How long something the deployment or a frame must bring may take. */
const SETTLE_MS = 60_000;

/** What every account the driver signs in as has (`app/examples/support/mod.rs`). */
export const PASSWORD = "correct horse battery staple";

/** Opens a browser drawing WebGL on the processor, so it needs no GPU and no display. */
export function launch({ args = [], ...options } = {}) {
  return chromium.launch({
    args: ["--enable-unsafe-swiftshader", "--use-angle=swiftshader", ...args],
    ...options,
  });
}

/** The arguments that have Chromium draw through each, on the processor; without Vulkan it loses a
 *  WebGPU device as the page's first frame is shown. */
export const BACKENDS = {
  webgl: [],
  webgpu: [
    "--enable-unsafe-webgpu",
    "--use-webgpu-adapter=swiftshader",
    "--enable-features=Vulkan",
    "--use-vulkan=swiftshader",
  ],
};

/** A name of those words, in the language shown: the right-to-left one sets marks around each. */
export function said(words) {
  return new RegExp(`^\\P{L}*${words.split(" ").join("\\P{L}+")}\\P{L}*$`, "u");
}

/** One node of the app's accessibility tree, its bounds in the page's own pixels. */
class Node {
  constructor(tree, key) {
    const raw = tree.raw.nodes[key];
    this.key = key;
    this.raw = raw;
    this.id = raw.accesskit_id;
    this.role = raw.aria.role;
    this.aria = raw.aria;
    this.children = raw.children ?? [];
    const [x0, y0, x1, y1] = (raw.bounds ?? [0, 0, 0, 0]).map((at) => at / tree.scale);
    this.bounds = { x: x0, y: y0, width: x1 - x0, height: y1 - y0 };
  }

  /** What a screen reader says it is: its label, or a piece of text's own words. */
  get name() {
    return this.aria.label ?? (this.role === "Label" ? this.aria.value : undefined);
  }

  get middle() {
    const { x, y, width, height } = this.bounds;
    return { x: x + width / 2, y: y + height / 2 };
  }
}

/** The app's accessibility tree, as of the last frame drawn. */
class Tree {
  constructor(raw) {
    this.raw = raw;
    this.scale = raw.frame.scale_factor;
    this.nodes = Object.keys(raw.nodes).map((key) => new Node(this, key));
    this.focused = this.nodes.find((node) => node.key === raw.gpui_focus);
  }

  /** The nodes named `name` (text whole, or a pattern), of `role` where one is given. The words
   *  beside a control that name it too come after it. */
  all(name, role) {
    const found = this.nodes.filter(
      (node) =>
        (role === undefined || node.role === role) &&
        (name instanceof RegExp ? name.test(node.name ?? "") : node.name === name),
    );
    const words = (node) => node.role === "Label";
    return [...found.filter((node) => !words(node)), ...found.filter(words)];
  }

  /** Every name, for saying what is there when something is not. */
  get names() {
    return this.nodes.filter((node) => node.name).map((node) => `${node.role} ${node.name}`);
  }
}

/** The app in one page, its screenshots saved in `directory`. */
export class App {
  /** Opens a page in a context of its own; `init`, a function or several, runs in it before the
   *  page's own scripts. */
  static async open(browser, origin, directory, { init, ...context } = {}) {
    mkdirSync(directory, { recursive: true });
    const opened = await browser.newContext({
      viewport: { width: 1100, height: 720 },
      // What moves is drawn where it comes to rest.
      reducedMotion: "reduce",
      locale: "en-US",
      ...context,
    });
    for (const script of [init].flat().filter(Boolean)) {
      await opened.addInitScript(script);
    }
    const app = new App(opened, await opened.newPage(), origin, directory);
    return app;
  }

  constructor(context, page, origin, directory) {
    Object.assign(this, { context, page, origin, directory });
    /** What the page logged as an error, and what it threw. */
    this.errors = [];
    /** When the app began each read of everything: as a page loads, and again whenever a
     *  connection missed more than can be replayed. */
    this.reads = [];
    page.on("request", (request) => {
      if (decodeURIComponent(new URL(request.url()).pathname) === "/api/v1/users/@me/communities") {
        this.reads.push(Date.now());
      }
    });
    this.shots = 0;
    page.on("pageerror", (error) => this.errors.push(`thrown: ${error.message}`));
    page.on("console", (message) => {
      // A request the deployment answers with a device puzzle first, which the app solves and then
      // asks again.
      const puzzle =
        /status of 401/.test(message.text()) && message.location().url.includes("/api/v1/auth/");
      if (message.type() === "error" && !puzzle) {
        this.errors.push(`${message.text()} (${message.location().url})`);
      }
    });
  }

  /** Loads the page at `path` and waits for its first frame. */
  async goto(path = "/") {
    await this.page.goto(this.origin + path, { waitUntil: "load" });
    await this.until(async () => (await this.read()) !== undefined, "the app's first frame");
  }

  async read() {
    const json = await this.page.evaluate(async () => {
      const module = await import(new URL("/aspen_web.js", window.location.href).href);
      if (!module.accessibility_tree) {
        throw new Error("this web build was made without `build.py --automation`");
      }
      try {
        return module.accessibility_tree();
      } catch (error) {
        // Before `start.js` has started the module, it has no memory to ask.
        if (error instanceof TypeError) {
          return undefined;
        }
        throw error;
      }
    });
    return json === undefined ? undefined : new Tree(JSON.parse(json));
  }

  /** The app's accessibility tree now. */
  async tree() {
    const tree = await this.read();
    if (!tree) {
      throw new Error("the app has drawn nothing");
    }
    return tree;
  }

  /** Waits until `done` answers something truthy, and returns it. `what` is that, or a function
   *  that says it once the wait has failed. */
  async until(done, what, limit = SETTLE_MS) {
    const deadline = Date.now() + limit;
    for (;;) {
      const answer = await done();
      if (answer) {
        return answer;
      }
      if (Date.now() > deadline) {
        await this.shot("timed-out").catch(() => undefined);
        const tree = await this.read().catch(() => undefined);
        throw new Error(
          `timed out waiting for ${typeof what === "function" ? what() : what}\n${this.pressed(tree)}\nshown: ${tree?.names.join("; ")}\nerrors: ${this.errors.join("\n")}`,
        );
      }
      await this.page.waitForTimeout(100);
    }
  }

  /** The one node named `name` (the first, where several are), once it is drawn. */
  find(name, role) {
    return this.until(
      async () => (await this.read())?.all(name, role)[0],
      `${role ?? "something"} named ${name}`,
    );
  }

  /** Waits for what is named `name` to be there and not disabled, and returns it: a control whose
   *  setting the deployment has yet to answer ignores a press. */
  able(name, role) {
    return this.until(
      async () => {
        const node = (await this.read())?.all(name, role)[0];
        return node?.aria.disabled === true ? undefined : node;
      },
      `${role ?? "something"} named ${name} that can be pressed`,
    );
  }

  /** Waits until the dropdown named `name` says that `value`, or what it matches, is chosen. */
  chosen(name, value) {
    return this.until(async () => {
      const said = (await this.read())?.all(name, "Button")[0]?.aria.description;
      return value instanceof RegExp ? value.test(said ?? "") : said === value;
    }, `${value} to be chosen of ${name}`);
  }

  /** Waits until nothing is named `name`. */
  gone(name, role) {
    return this.until(
      async () => (await this.read())?.all(name, role).length === 0,
      `${role ?? "what is"} named ${name} to go`,
    );
  }

  /** Presses the middle of what is named `name`, the pointer moved onto it first. */
  async click(name, role, options) {
    await this.able(name, role);
    const { x, y } = (await this.able(name, role)).middle;
    await this.page.mouse.move(x, y);
    await this.page.mouse.click(x, y, options);
    this.last = { name, role, x, y, at: Date.now() };
  }

  /** What is named `name` once it has stood in one place for `ms`: a menu opened for the first time
   *  is laid out again as its emoji's font arrives, and may turn to its trigger's other side. */
  async still(name, role, ms = 300) {
    let last = await this.find(name, role);
    let since = Date.now();
    return this.until(async () => {
      const now = await this.find(name, role);
      if (now.middle.x !== last.middle.x || now.middle.y !== last.middle.y) {
        since = Date.now();
      }
      last = now;
      return Date.now() - since >= ms ? now : undefined;
    }, `${name} to stand still`);
  }

  /** The last press, and where what it was meant for is in `tree`: a row that moved between being
   *  found and being pressed was missed, and one still there did not answer, or was away just then,
   *  as it may be while everything is read again. */
  pressed(tree) {
    if (!this.last) {
      return "nothing pressed";
    }
    const { name, role, x, y, at } = this.last;
    const now = tree?.all(name, role)[0]?.middle;
    const place = now ? `${Math.round(now.x)},${Math.round(now.y)}` : "nowhere";
    const ago = (then) => `${((Date.now() - then) / 1000).toFixed(1)} s ago`;
    return `last pressed: ${name} at ${Math.round(x)},${Math.round(y)}, ${ago(at)}; now at ${place}; everything read ${this.reads.map(ago).join(", ")}`;
  }

  /**
   * Presses what is named `name` as a screen reader does, through the element that stands for it
   * (`accesskit_dom`), wherever it is: scrolled out of view, or under something.
   */
  async press(name, role) {
    const { id } = await this.able(name, role);
    await this.page.evaluate((id) => document.getElementById(`node-${id}`).click(), id);
  }

  /** Replaces the text of the field named `name`. */
  async fill(name, text) {
    await this.click(name);
    await this.page.keyboard.press("ControlOrMeta+a");
    await this.page.keyboard.type(text);
  }

  /** Shows the list of Settings' sections, with what stands under it, in Settings that are open:
   *  the way back to it where one pane shows a section in its place. */
  async settings_list() {
    const back = "Back to all settings";
    const shown = await this.until(async () => {
      const tree = await this.tree();
      return (
        (tree.all(back, "Button")[0] && back) || (tree.all("Settings", "TabList")[0] && "list")
      );
    }, "Settings");
    if (shown === back) {
      await this.press(back, "Button");
      await this.find("Settings", "TabList");
    }
  }

  /** Shows Settings' section `name`, in Settings that are open. */
  async section(name) {
    await this.settings_list();
    await this.press(name, "Tab");
    await this.find(name, "TabPanel");
  }

  /** Saves the page as a person sees it. */
  async shot(name) {
    const path = join(this.directory, `${String(this.shots++).padStart(2, "0")}-${name}.png`);
    await this.page.screenshot({ path });
    return path;
  }

  /** The colours drawn at `points` of `bounds`, each a share of its width and height, as `[red,
   *  green, blue]` up to 255. */
  async colours(bounds, points) {
    const shot = (await this.page.screenshot({ clip: bounds })).toString("base64");
    return this.page.evaluate(
      async ([png, points]) => {
        const bytes = Uint8Array.from(atob(png), (char) => char.charCodeAt(0));
        const bitmap = await createImageBitmap(new Blob([bytes]));
        const context = new OffscreenCanvas(bitmap.width, bitmap.height).getContext("2d");
        context.drawImage(bitmap, 0, 0);
        return points.map(([x, y]) =>
          [...context.getImageData(bitmap.width * x, bitmap.height * y, 1, 1).data].slice(0, 3),
        );
      },
      [shot, points],
    );
  }

  /** How much of `bounds` is drawn as selected text: pixels of `ground`, and pixels of `ink` with
   *  `ground` on both sides of them along their row within `reach` pixels, which is ink drawn on
   *  the ground whether or not `ink` is also the colour around it. Each colour is `[red, green,
   *  blue]` up to 255, a pixel counting where every channel is within 6 of it. */
  async selection_drawn(bounds, ground, ink, reach = 6) {
    const shot = (await this.page.screenshot({ clip: bounds })).toString("base64");
    return this.page.evaluate(
      async ([png, ground, ink, reach]) => {
        const bytes = Uint8Array.from(atob(png), (char) => char.charCodeAt(0));
        const bitmap = await createImageBitmap(new Blob([bytes]));
        const { width, height } = bitmap;
        const context = new OffscreenCanvas(width, height).getContext("2d");
        context.drawImage(bitmap, 0, 0);
        const { data } = context.getImageData(0, 0, width, height);
        const is = (x, y, colour) =>
          colour.every((channel, i) => Math.abs(channel - data[(y * width + x) * 4 + i]) <= 6);
        const near = (x, y, step) => {
          for (let at = x + step, n = 0; n < reach && at >= 0 && at < width; at += step, n++) {
            if (is(at, y, ground)) {
              return true;
            }
          }
          return false;
        };
        const drawn = { ground: 0, ink: 0 };
        for (let y = 0; y < height; y++) {
          for (let x = 0; x < width; x++) {
            if (is(x, y, ground)) {
              drawn.ground += 1;
            } else if (is(x, y, ink) && near(x, y, -1) && near(x, y, 1)) {
              drawn.ink += 1;
            }
          }
        }
        return drawn;
      },
      [shot, ground, ink, reach],
    );
  }

  /** What a browser hands assistive technology of the page itself. */
  page_tree() {
    return this.page.locator("body").ariaSnapshot();
  }

  /** Signs in as `name` on the page's own deployment, from a page that has signed in to none. */
  async sign_in(name) {
    await this.goto("/");
    await this.click("Yes");
    await this.fill("Username", name);
    await this.fill("Password", PASSWORD);
    await this.page.keyboard.press("Enter");
    await this.gone("Username");
  }

  /** Leaves the call this page is in, if any, and closes it. A page that only closes stays in its
   *  call until the voice server gives it up, and its row goes from the channels of whoever is
   *  looking at some moment after, moving what lies below. */
  async close() {
    const tree = await this.read().catch(() => undefined);
    if (tree?.all("Leave call", "Button").length > 0) {
      await this.press("Leave call", "Button");
      await this.gone("Leave call", "Button");
    }
    await this.context.close();
  }
}
