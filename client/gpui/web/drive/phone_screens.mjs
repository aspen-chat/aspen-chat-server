// Every screen, dialog, sheet, and menu a phone shows of the app, opened one after the other, for
// what must hold on each of them.

import { Finger, PHONE } from "./touch.mjs";

/** The last message, which says so once it is saved. */
const LATEST = /^Morning! Is everyone around.*\(59\)( Saved)?$/;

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

/** Waits until what `app` shows has stopped changing, as it does once its tab's reads are in. */
async function settled(app) {
  let before;
  const same = async () => {
    const { nodes } = await app.tree();
    const now = JSON.stringify(nodes.map(({ role, name, bounds }) => [role, name, bounds]));
    const still = now === before;
    before = now;
    await app.page.waitForTimeout(500);
    return still;
  };
  await app.until(same, "the screen to settle");
}

/** Opens each in turn, as `signed_in` (a scenario's) opens a page, and calls `at` with the page
 *  and the screen's name while it is up. The dashboard's are among them where `operator` is given
 *  to make `name` an administrator. Answers the pages it opened. */
export async function screens({ signed_in, operator, name }, at, context = {}) {
  const app = await signed_in("/", { ...PHONE, ...context });
  const finger = await Finger.on(app);
  const shown = async (name, role, what) => {
    await app.find(name, role);
    await at(app, what);
  };
  const escape = async (name, role) => {
    await app.page.keyboard.press("Escape");
    await app.gone(name, role);
  };

  await shown(/^general/, "Link", "channels");
  await app.press("Options for general", "Button");
  await shown("Channel mana", "MenuItem", "channel-menu");
  await app.press("Channel mana", "MenuItem");
  await shown("Mana earned back a second", undefined, "channel-mana");
  await escape("Mana earned back a second");

  await app.press("Add new…", "Button");
  await shown(/./, "Dialog", "add-new");
  await escape(/./, "Dialog");
  await app.press("Invite people", "Button");
  await shown(/./, "Dialog", "invite");
  await escape(/./, "Dialog");
  await app.press("Community settings", "Button");
  for (const tab of ["Overview", "Layout", "Roles", "Members", "Plugins", "Emoji"]) {
    await app.press(tab, "Tab");
    await app.until(async () => (await app.find(tab, "Tab")).aria.selected, `${tab} to open`);
    await at(app, `community-${tab.toLowerCase()}`);
  }
  await escape("Emoji", "Tab");

  await app.press(/^general/, "Link");
  await finger.resting(LATEST);
  await at(app, "conversation");
  await finger.hold(await finger.resting(LATEST));
  await finger.up();
  await shown("Message actions", "Dialog", "message-actions");
  await escape("Message actions", "Dialog");
  await app.press("Add a reaction", "Button");
  await shown(/^grinning face$/, undefined, "reaction-picker");
  await finger.press(/^grinning face$/);
  await app.gone(/./, "Dialog");
  await finger.hold(await finger.resting(LATEST));
  await finger.up();
  await app.press("View reactions", "Button");
  await shown("Reactions", "Dialog", "reactions");
  await escape("Reactions", "Dialog");
  // Pinned and saved, or the lists of both would have nothing to measure.
  for (const [wanted, undone] of [
    ["Pin message", "Unpin message"],
    ["Save message", "Remove from saved"],
  ]) {
    await finger.hold(await finger.resting(LATEST));
    await finger.up();
    const offered = new RegExp(`^(${wanted}|${undone})$`);
    // Done already where a scenario ran before on the same account.
    if ((await app.find(offered, "Button")).name === wanted) {
      await app.press(wanted, "Button");
      await app.gone("Message actions", "Dialog");
    } else {
      await escape("Message actions", "Dialog");
    }
  }
  await app.press("Insert an emoji", "Button");
  await shown(/^grinning face$/, undefined, "emoji");
  await app.press("Insert an emoji", "Button");
  await app.gone(/^grinning face$/);
  await app.press(/^Add a file or a poll/, "Button");
  await shown(/poll/i, "MenuItem", "attach");
  await app.press(/poll/i, "MenuItem");
  await shown("New poll", "Dialog", "new-poll");
  await escape("New poll", "Dialog");
  await app.press("Show members", "Button");
  await shown("Members", "Dialog", "members");
  await escape("Members", "Dialog");
  await app.press("Pinned messages", "Button");
  await shown("Unpin message", "Button", "pins");
  await escape(/./, "Dialog");
  await app.press("Search messages", "Button");
  await shown("Words", undefined, "search");
  await escape("Words");
  await app.press(/^Show profile of /, "Button");
  await shown(/^Profile of /, undefined, "profile");
  await escape(/^Profile of /);
  await finger.hold(await finger.resting(LATEST));
  await finger.up();
  await app.press("Reply in thread", "Button");
  await shown("Close thread", "Button", "thread");
  await app.press("Close thread", "Button");
  await finger.resting(LATEST);
  await app.press("Back to channels", "Button");

  await app.press("Edit profile", "Button");
  await shown("Your profile", "Dialog", "edit-profile");
  await escape("Your profile", "Dialog");
  await app.press(/^Change your status/, "Button");
  await shown(/./, "MenuItem", "status");
  await escape(/./, "MenuItem");
  await app.press("Create or join a community", "Button");
  await shown(/./, "Dialog", "add-community");
  await escape(/./, "Dialog");
  await app.press(/^Activity/, "Link");
  await shown(/./, "Tab", "activity");
  await app.press("Saved messages", "Link");
  await shown("Remove from saved", "Button", "saved");
  // The scenarios share an account, and the others know the message by its words alone.
  await app.press("Remove from saved", "Button");
  await app.gone("Remove from saved", "Button");
  await app.page.goBack();
  await app.page.goBack();
  await app.press("Direct messages", "Link");
  await shown("New message", "Button", "dms");
  await app.press("New message", "Button");
  await shown(/./, "Dialog", "new-message");
  await escape(/./, "Dialog");

  await app.press("Settings", "Button");
  await shown("Settings", "TabList", "settings");
  const { nodes } = await app.tree();
  for (const { name } of nodes.filter((node) => node.role === "Tab")) {
    await app.section(name);
    await at(app, `settings-${name}`);
  }
  await app.section("Account");
  await app.press("Sign-in and security", "Button");
  await shown("Type a code instead", undefined, "security");
  await escape("Type a code instead");
  // Bots are a developer's.
  await app.section("Developer");
  const developer = async () => (await app.find("Developer mode", "CheckBox")).aria.toggled;
  if ((await developer()) !== "True") {
    await app.press("Developer mode", "CheckBox");
    await app.until(async () => (await developer()) === "True", "developer mode to be set");
  }
  await app.press("Your bots", "Button");
  await shown("Make bot", "Button", "bots");
  await escape("Make bot", "Button");
  await app.press("Developer mode", "CheckBox");
  await app.settings_list();
  await app.press("About Aspen", "Button");
  await shown("Open source attributions", "Link", "about");
  await app.press("Open source attributions", "Link");
  await shown("Find a package", undefined, "attributions");
  if (!operator) {
    console.log("fitting: without ASPEN_OPERATOR, the dashboard is left out");
    return [app];
  }

  // An open page asks for the reports between the role being given and being allowed them.
  await app.close();
  operator("admin", "grant", name);
  operator("admin", "allow", "reviewReports");
  operator("admin", "allow", "manageReportCategories");
  const dashboard = await signed_in(null, { ...PHONE, ...context });
  for (const tab of DASHBOARD) {
    await dashboard.goto(`/admin/${tab}`);
    await dashboard.until(
      async () => (await dashboard.tree()).all(/./, "Link").some(({ aria }) => aria.selected),
      `${tab} to open`,
    );
    await settled(dashboard);
    await at(dashboard, `dashboard-${tab}`);
  }
  return [app, dashboard];
}
