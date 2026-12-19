// A plugin's view of a channel, and a mail the dashboard previews: pages the app shows through its
// canvas in frames of their own. The view is the example calendar's, built from this checkout and
// installed on the deployment, and it works over the port the app hands it, which no other frame's
// messages can stand for.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { audited } from "../audit.mjs";
import { api_of } from "../calls.mjs";
import { given } from "../frames.mjs";

const repository = new URL("../../../../../", import.meta.url);
const PLUGIN = "com.aspen-chat.calendar";
const VIEW = "calendar, shown by the Calendar plugin";

/** Builds the calendar, and has the deployment run it everywhere. */
function install(operator) {
  const directory = fileURLToPath(new URL("plugins/calendar/", repository));
  const env = { ...process.env };
  delete env.CARGO_TARGET_DIR;
  const built = spawnSync("cargo", ["build", "--release", "--target", "wasm32-wasip2"], {
    cwd: directory,
    stdio: "inherit",
    env,
  });
  assert.equal(built.status, 0, "the calendar did not build (rustup target add wasm32-wasip2?)");
  operator("plugins", "install", `${directory}aspen-plugin.json`, "--mode", "everywhere", "--yes");
  operator("plugins", "enable", PLUGIN);
}

async function calendar({ signed_in }) {
  const app = await signed_in(null, { viewport: { width: 1000, height: 800 } });
  const api = api_of(app);
  await app.goto("/");
  await app.find("Message", "MultilineTextInput");
  const [, community] = /\/communities\/([^/]+)/.exec(new URL(app.page.url()).pathname);
  await app.until(
    async () => (await api("GET", "/plugins")).data.some(({ id }) => id === PLUGIN),
    "the deployment to run the calendar",
  );
  const { id: channel } = await api("POST", "/channels", {
    community,
    name: "calendar",
    sortIndex: 9,
    ty: "plugin",
    pluginType: `${PLUGIN}:calendar`,
  });
  await app.click("calendar", "Link");
  await app.find(VIEW, "Iframe");
  const view = () => app.page.frames().find((frame) => frame.url().includes(PLUGIN));
  const says = (words) =>
    app.until(
      async () =>
        (
          await view()
            ?.evaluate(() => document.body.innerText)
            .catch(() => "")
        )?.includes(words),
      `the calendar to say ${words}`,
    );
  await says("No events yet.");
  await given(app, "pluginView");
  // It is in no origin, so nothing of the deployment's is its own to read.
  assert.equal(await view().evaluate(() => window.origin), "null");
  assert.deepEqual(await audited(app, "view"), []);

  // It is worked with as any page is: pressed, typed into, and tabbed through.
  const { x, y } = (await app.find(VIEW, "Iframe")).bounds;
  await app.page.mouse.click(x + 200, y + 134);
  await app.page.keyboard.type("Launch party");
  await app.page.keyboard.press("Tab");
  await app.page.keyboard.type("01012030");
  await app.page.keyboard.press("Tab");
  await app.page.keyboard.type("0600PM");
  await app.page.keyboard.press("Enter");
  await says("Launch party");
  const route = `/plugins/${PLUGIN}/routes/calendars/${channel}/events`;
  const held = await api("GET", route);
  assert.deepEqual(
    held.map(({ title }) => title),
    ["Launch party"],
  );

  // It hears of what happens elsewhere, and of the colours the app takes up.
  await api("POST", route, { title: "Rehearsal", start: "2029-12-31T18:00:00Z" });
  await says("Rehearsal");
  const surface = () =>
    view().evaluate(() =>
      getComputedStyle(document.documentElement).getPropertyValue("--aspen-surface"),
    );
  const light = await surface();
  await app.page.emulateMedia({ colorScheme: "dark" });
  await app.until(async () => (await surface()) !== light, "the calendar to turn dark");
  await app.shot("dark");
  await app.page.emulateMedia({ colorScheme: "light" });
  await app.until(async () => (await surface()) === light, "the calendar to turn light");

  // Its port is the only way to the app: the same request posted to the window, by another frame or
  // by the view itself, asks for nothing.
  let asked = 0;
  app.page.on("request", (request) => (asked += Number(request.url().includes("/routes/"))));
  const request = (path) => ({ aspen: 1, type: "request", id: 900, method: "GET", path });
  await app.page.evaluate(() => {
    const frame = document.createElement("iframe");
    frame.name = "stranger";
    frame.src = "about:blank";
    document.body.append(frame);
  });
  const stranger = app.page.frame("stranger");
  for (const frame of [stranger, view()]) {
    await frame.evaluate(
      (message) => top.postMessage(message, "*"),
      request(`calendars/${channel}/events`),
    );
  }
  await app.page.waitForTimeout(1_000);
  assert.equal(asked, 0, "what is posted to the window is taken for the view's");
  /* global aspen -- the bridge, in the view's own page */
  await view().evaluate((path) => aspen.request("GET", path), `calendars/${channel}/events`);
  assert.equal(asked, 1, "what the view asks for over its port is not asked for");
  await app.page.evaluate(() => document.querySelector("iframe[name=stranger]").remove());

  // Gone to another page, it is taken out, and nothing it says is heard until it is loaded again.
  await view().evaluate(() => void (location.href = "about:blank"));
  await app.find(/^Calendar's view went to another page/);
  assert.equal(app.page.frames().length, 1);
  assert.deepEqual(await audited(app, "left"), []);
  await app.click("Load the view again", "Button");
  await app.find(VIEW, "Iframe");
  await says("Launch party");

  // It goes with its channel.
  await app.click("general", "Link");
  await app.until(() => app.page.frames().length === 1, "the view to be let go");
  assert.deepEqual(app.errors, []);
  await app.close();
}

/** A mail written in the dashboard, shown as it will be sent. */
async function mail({ signed_in, operator, name }) {
  operator("admin", "grant", name);
  operator("admin", "allow", "sendNewsletters");
  const app = await signed_in("/admin/newsletter", { viewport: { width: 1000, height: 1000 } });
  await app.click("New post", "Button");
  await app.fill("Subject", "What is new");
  await app.click("Text", "MultilineTextInput");
  await app.page.keyboard.type("This is **bold** <script>document.title = 'ran'</script>");
  await app.shot("writing");
  await app.click("Save draft", "Button");
  const { bounds } = await app.find("Preview", "Iframe");
  await app.shot("mail");
  await given(app, "mail");
  const { srcdoc } = await app.page.evaluate(() => ({
    srcdoc: document.querySelector("iframe").srcdoc,
  }));
  assert.match(srcdoc, /<body style="[^"]+"><p>This is <strong>bold<\/strong> &lt;script&gt;/);
  // A mail is on white whatever the app is on, round at its corners.
  const [paper, corner] = await app.colours(bounds, [
    [0.5, 0.9],
    [0.001, 0.002],
  ]);
  assert.deepEqual(paper, [255, 255, 255]);
  assert.notDeepEqual(corner, paper);
  assert.deepEqual(await audited(app, "mail"), []);
  assert.deepEqual(app.errors, []);
}

export default async function plugin_view(scenario) {
  if (!scenario.operator) {
    console.log("plugin_view: without ASPEN_OPERATOR, nothing is checked");
    return;
  }
  install(scenario.operator);
  await calendar(scenario);
  await mail(scenario);
}
