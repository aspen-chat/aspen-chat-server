// About Aspen in a browser: the app's version with the commit it was built from, its source, and
// the attributions of what the build ships, fetched only once their page is opened.

import assert from "node:assert/strict";

export default async function about({ open, name }) {
  const app = await open();
  const lists = [];
  app.page.on("request", (request) => {
    if (new URL(request.url()).pathname.startsWith("/assets/attributions")) {
      lists.push(request.url());
    }
  });
  await app.sign_in(name);
  await app.click("Settings", "Button");
  await app.click("About Aspen", "Button");
  await app.find("Open source attributions", "Link");
  await app.shot("about");

  // A page is announced once its site has answered, so the project's is answered for here.
  await app.context.route("https://github.com/**", (route) =>
    route.fulfill({ contentType: "text/plain", body: "the source" }),
  );
  const source = app.page.context().waitForEvent("page");
  await app.click("Source code", "Link");
  assert.match((await source).url(), /\/aspen-chat-server(\/tree\/[0-9a-f]{12})?$/);
  await (await source).close();

  assert.deepEqual(lists, [], "the attributions were fetched before their page was opened");
  await app.click("Open source attributions", "Link");
  await app.find(/^@fontsource-variable/, "ListItem");
  assert.equal(lists.length, 1);
  await app.shot("attributions");
  for (const [asked, shipped] of [
    ["gpui", "gpui 0.3.0"],
    ["noto-sans-arabic", /^@fontsource-variable\/noto-sans-arabic /],
    ["noto color", /^Noto Color Emoji /],
    ["sound", "Aspen Sound Effects Pack"],
  ]) {
    await app.fill("Find a package", asked);
    await app.find(shipped, "ListItem");
  }
  await app.fill("Find a package", "cef-dll-sys");
  await app.gone(/./, "ListItem");
  assert.deepEqual(app.errors, []);
}
