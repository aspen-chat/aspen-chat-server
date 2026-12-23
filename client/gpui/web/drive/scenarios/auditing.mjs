// Every screen and dialog a screen reader meets in a browser, held to axe's rules and to the tree
// the app built (`audit.mjs`): those the `a11y` example holds to its own rules on Linux, but for
// the ones a page never shows (asking for a deployment's address, the window's own title bar) or
// this deployment does not (email), and a call, which `calling`, `ringing`, and
// `transferring` audit.

import assert from "node:assert/strict";
import { audited } from "../audit.mjs";

/** The dashboard's tabs, as its addresses name them. */
const DASHBOARD = [
  "overview",
  "fleet",
  "invites",
  "roles",
  "reports",
  "reportCategories",
  "users",
  "communities",
  "settings",
  "newsletter",
  "federation",
  "identityProviders",
  "plugins",
  "moderation",
  "transfers",
  "jobs",
];
const LATEST = /^Morning! Is everyone around.*\(59\)$/;

export default async function auditing({ name, operator, open, signed_in }) {
  const found = [];
  const audit = async (app, what) => found.push(...(await audited(app, what)));
  const escape = async (app, gone, role) => {
    await app.page.keyboard.press("Escape");
    await app.gone(gone, role);
  };

  const arriving = await open();
  await arriving.goto("/");
  await arriving.find("Yes", "Button");
  await audit(arriving, "age-gate");
  await arriving.click("Yes");
  await arriving.find("Password");
  await audit(arriving, "sign-in");
  await arriving.press("Create one", "Link");
  await arriving.find("Confirm password");
  await audit(arriving, "register");
  await arriving.press("Sign in", "Link");
  await arriving.gone("Confirm password");
  await arriving.press("Sign in with your phone", "Button");
  await arriving.find(/^This code is a secret/);
  await audit(arriving, "device-link-code");

  const app = await signed_in();
  const { page } = app;
  await app.find(LATEST);
  await audit(app, "conversation");
  // Set rather than pressed, since the account may be one the scenario ran with before.
  const developer_mode = async (on) => {
    const is = async () => (await app.find("Developer mode", "CheckBox")).aria.toggled === "True";
    if ((await is()) !== on) {
      await app.press("Developer mode", "CheckBox");
      await app.until(async () => (await is()) === on, "developer mode to be set");
    }
  };
  const hover = async () => {
    const { x, y } = (await app.find(LATEST)).middle;
    await page.mouse.move(x, y);
  };

  await hover();
  await app.click("More actions", "Button");
  await app.find("Copy text", "MenuItem");
  await audit(app, "message-menu");
  await escape(app, "Copy text", "MenuItem");

  await app.click("Invite people", "Button");
  await app.find(/./, "Dialog");
  await audit(app, "invite-dialog");
  await escape(app, /./, "Dialog");

  await app.click("Settings", "Button");
  await app.find("Settings", "Dialog");
  for (const { name } of (await app.tree()).nodes.filter(({ role }) => role === "Tab")) {
    await app.section(name);
    await audit(app, `settings-${name}`);
  }
  await app.fill("Search settings", "volume");
  await audit(app, "settings-search");
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Backspace");
  await app.section("Account");
  await app.press("Sign-in and security", "Button");
  await app.find("Type a code instead");
  await audit(app, "security");
  await escape(app, "Type a code instead");
  await app.section("Developer");
  await developer_mode(true);
  await app.press("Your bots", "Button");
  await app.find("Make bot", "Button");
  await audit(app, "bots");
  await escape(app, "Make bot", "Button");
  await developer_mode(false);
  await escape(app, "Settings", "Dialog");

  await app.click("Message", "MultilineTextInput");
  await page.keyboard.type("A draft for @e");
  await app.find(/./, "ListBoxOption");
  await audit(app, "suggestions");
  await page.keyboard.press("Escape");
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Backspace");

  await app.click("Insert an emoji", "Button");
  await app.find(/./, "ListBoxOption");
  await audit(app, "emoji-picker");
  await page.keyboard.press("Escape");

  await hover();
  await app.click("More actions", "Button");
  // Pinned already where the scenario ran before on the same account.
  if ((await app.find(/^(Pin|Unpin) message$/, "MenuItem")).name === "Pin message") {
    await app.click("Pin message", "MenuItem");
  } else {
    await escape(app, "Unpin message", "MenuItem");
  }
  await app.click("Pinned messages", "Button");
  await app.find("Unpin message");
  await audit(app, "pins");
  await escape(app, "Unpin message");

  await app.click("Search messages", "Button");
  await app.fill("Words", "release");
  await page.keyboard.press("Enter");
  await app.find("Results");
  await audit(app, "search");
  await escape(app, "Results");

  await app.click("general", "Link", { button: "right" });
  await app.find("Channel mana", "MenuItem");
  await audit(app, "channel-menu");
  await app.click("Channel mana", "MenuItem");
  await app.find("Mana earned back a second");
  await audit(app, "channel-mana");
  await escape(app, "Mana earned back a second");

  await app.click("Community settings", "Button");
  for (const tab of ["Overview", "Layout", "Roles", "Members", "Plugins", "Emoji"]) {
    await app.click(tab, "Tab");
    await app.until(async () => (await app.find(tab, "Tab")).aria.selected, `${tab} to open`);
    await audit(app, `community-${tab.toLowerCase()}`);
  }
  await escape(app, "Emoji", "Tab");

  // The newest message's author: the first are drawn above what is in view.
  const on_someone = async (options) => {
    const { x, y } = (await app.tree()).all(/^Show profile of /, "Button").at(-1).middle;
    await page.mouse.click(x, y, options);
  };
  await on_someone({ button: "right" });
  await app.find("Copy username", "MenuItem");
  await audit(app, "person-menu");
  await escape(app, "Copy username", "MenuItem");
  await on_someone();
  const card = await app.find(/^Profile of /);
  // Its sections' headings are a level under the person's name, which heads it.
  const named = await app.find(card.name.replace(/^Profile of /, ""), "Heading");
  const roles = await app.find("Roles", "Heading");
  assert.deepEqual([named.aria.level, roles.aria.level], [3, 4], "the card's heading levels");
  await audit(app, "profile-card");
  await escape(app, /^Profile of /);

  await app.click(/^Activity/, "Link");
  await app.find(/./, "Tab");
  await audit(app, "activity");
  await app.click("Saved messages", "Link");
  await audit(app, "saved");

  await app.click("Edit profile", "Button");
  await app.fill("Display name", "Not saved");
  await page.keyboard.press("Escape");
  await app.find("Discard changes", "Button");
  await audit(app, "unsaved-question");
  await app.click("Discard changes", "Button");
  await app.gone(/./, "Dialog");

  assert.deepEqual([...arriving.errors, ...app.errors], []);
  if (operator) {
    // An open page asks for the reports between the role being given and being allowed them.
    await app.close();
    operator("admin", "grant", name);
    operator("admin", "allow", "reviewReports");
    operator("admin", "allow", "manageReportCategories");
    const dashboard = await signed_in(null);
    for (const tab of DASHBOARD) {
      await dashboard.goto(`/admin/${tab}`);
      await dashboard.until(
        async () => (await dashboard.tree()).all(/./, "Link").some(({ aria }) => aria.selected),
        `${tab} to open`,
      );
      await audit(dashboard, `dashboard-${tab}`);
      if (tab === "users") {
        // A person's card from the directory, with what the caller may do to them on its end:
        // their deployment roles, which the caller may change, beside the row's.
        const roles = async () => (await dashboard.tree()).all(/^Deployment roles of /, "Button");
        const in_rows = (await roles()).length;
        await dashboard.click(/^Open .*'s profile$/, "Button");
        await dashboard.find(/^Profile of /);
        await dashboard.until(
          async () => (await roles()).length > in_rows,
          "the card's plane of what the caller may do",
        );
        await audit(dashboard, "dashboard-user-card");
        await dashboard.page.keyboard.press("Escape");
        await dashboard.gone(/^Profile of /);
      }
    }
    assert.deepEqual(dashboard.errors, []);
  } else {
    console.log("auditing: without ASPEN_OPERATOR, the dashboard is left out");
  }

  const narrow = await signed_in("/", { viewport: { width: 600, height: 720 } });
  await narrow.find("general", "Link");
  await audit(narrow, "one-pane-index");
  await narrow.click("general", "Link");
  await narrow.find(LATEST);
  await audit(narrow, "one-pane-conversation");

  assert.deepEqual(found, [], "axe finds these wrong");
  assert.deepEqual(narrow.errors, []);
}
