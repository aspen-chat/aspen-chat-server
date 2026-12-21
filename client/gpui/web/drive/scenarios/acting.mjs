// What a screen reader does to the page reaches the app: a press, a focus, a value set, and the
// keyboard after each, wherever the app's focus was; and the app's focus, as it moves, is the
// document's, with a field's text, caret, and selection in the field typed through.

import assert from "node:assert/strict";
import { mirrored } from "../audit.mjs";

const LATEST = /^Morning! Is everyone around.*\(59\)$/;

/** What has the document's focus: its `id`, and what a screen reader is told of it. */
const focused = (app) =>
  app.page.evaluate(() => {
    const { id, tagName, value, selectionStart, selectionEnd } = document.activeElement;
    const said = (name) => document.activeElement.getAttribute(name) ?? undefined;
    return {
      id,
      tagName,
      value,
      selection: [selectionStart, selectionEnd],
      name: said("aria-label"),
      descendant: said("aria-activedescendant"),
      controls: said("aria-controls"),
    };
  });

/** Moves a screen reader to what is named `name`: the document's focus, and nothing else. */
async function move_to(app, name, role) {
  const { id } = await app.find(name, role);
  await app.page.evaluate((id) => document.getElementById(`node-${id}`).focus(), id);
}

/** Waits until the app's focus is what is named `name`. */
const app_focused = (app, name) =>
  app.until(async () => (await app.tree()).focused?.name === name, `${name} to be focused`);

/** Composes `steps` as an input method does, then commits `text`. */
async function compose(session, steps, text) {
  for (const step of steps) {
    await session.send("Input.imeSetComposition", {
      text: step,
      selectionStart: step.length,
      selectionEnd: step.length,
    });
  }
  await session.send("Input.insertText", { text });
}

export default async function acting({ signed_in }) {
  const app = await signed_in();
  const { page } = app;
  const session = await app.context.newCDPSession(page);
  await app.find(LATEST);

  // A press: the channel opens, as the pointer opens it.
  await app.press("random", "Link");
  await app.gone(LATEST);
  await app.press("general", "Link");
  await app.find(LATEST);

  // A focus the screen reader moves, which the app follows, and the keyboard from there.
  await move_to(app, "Search messages", "Button");
  await app_focused(app, "Search messages");
  const button = await app.find("Search messages", "Button");
  assert.equal((await focused(app)).id, `node-${button.id}`, "the button lost the focus");
  await page.keyboard.press("Enter");
  await app.find("Words");
  await page.keyboard.press("Escape");
  await app.gone("Words");

  // One the app moves, which the document follows: each stop of the Tab key is what is focused.
  for (let stops = 0; stops < 12; stops += 1) {
    await page.keyboard.press("Tab");
    const { tree, at } = await app.until(async () => {
      const [tree, at] = [await app.tree(), await focused(app)];
      const { focused: node } = tree;
      const right = node && (at.id === `node-${node.id}` || at.name === node.name);
      return right && { tree, at };
    }, "the document's focus to follow the app's");
    const typed = /Input$/.test(tree.focused.role);
    assert.equal(/^typed-/.test(at.id), typed, `${tree.focused.role} is focused as ${at.id}`);
  }

  // The message box, moved to from a button, takes an input method's text: Japanese
  // composed and committed, an accent from a dead key, and Korean, syllable by syllable.
  await move_to(app, "Search messages", "Button");
  await app_focused(app, "Search messages");
  await move_to(app, "Message", "MultilineTextInput");
  await app_focused(app, "Message");
  const box = await focused(app);
  assert.deepEqual([box.id, box.tagName, box.name], ["typed-lines", "TEXTAREA", "Message"]);
  await compose(session, ["に", "にほ", "にほん"], "日本");
  await compose(session, ["´"], "é");
  await compose(session, ["ㅎ", "하", "한"], "한");
  const text = "日本é한";
  const holds = (expected) =>
    app.until(async () => {
      const { value } = await focused(app);
      const { aria } = await app.find("Message", "MultilineTextInput");
      return value === expected && aria.value === expected;
    }, `the message box to hold ${expected}`);
  await holds(text);
  assert.equal((await focused(app)).id, "typed-lines", "typing moved the focus");

  // Its caret and its selection, as the keyboard moves them.
  await page.keyboard.press("ArrowLeft");
  await app.until(
    async () => (await focused(app)).selection.join() === "3,3",
    "the caret to move in the field",
  );
  await page.keyboard.press("Shift+ArrowLeft");
  await app.until(
    async () => (await focused(app)).selection.join() === "2,3",
    "the selection to grow in the field",
  );
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Backspace");
  await holds("");

  // A list of suggestions: the field stays focused and names the one that is current.
  await page.keyboard.type("@e");
  const listed = await app.until(async () => {
    const at = await focused(app);
    return at.descendant && at;
  }, "a suggestion to be current");
  assert.equal(listed.id, "typed-lines");
  const current = (await app.tree()).nodes.find(({ id }) => `node-${id}` === listed.descendant);
  assert.equal(current?.role, "ListBoxOption");
  assert.ok(listed.controls, "the field does not say which list it has");
  await mirrored(app, "the suggestions");
  await page.keyboard.press("Escape");
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Backspace");
  await holds("");

  // A link in a message is a stop of the Tab key and is read where it stands.
  const link = await app.until(async () => {
    const found = (await app.tree()).all(/example\.com/, "Link")[0];
    if (!found) {
      await page.mouse.move(700, 300);
      await page.mouse.wheel(0, -400);
    }
    return found;
  }, "the message with a link");
  const line = await page.evaluate((id) => {
    const element = document.getElementById(`node-${id}`);
    return [element.getAttribute("role"), element.parentElement.textContent];
  }, link.id);
  assert.equal(line[0], "link");
  assert.match(
    line[1],
    /^Markdown: [^:]*a link to https:\/\/example\.com\/release, and a spoiler: Spoiler, activate to reveal\./,
  );
  const page_says = await page.evaluate(() => document.body.textContent);
  assert.ok(!page_says.includes("the build is green"), "a spoiler is read before it is revealed");
  await move_to(app, link.name, "Link");
  await app_focused(app, link.name);

  // A value set, as a screen reader moves a slider.
  await app.press("Settings", "Button");
  await app.section("Appearance");
  const slider = await app.find(/./, "Slider");
  const before = slider.aria.numeric_value;
  const { min_numeric_value: least, max_numeric_value: most } = slider.aria;
  const set = async (value) => {
    await page.evaluate(
      ([id, value]) => {
        const element = document.getElementById(`node-${id}`);
        element.value = value;
        element.dispatchEvent(new Event("input", { bubbles: true }));
      },
      [slider.id, String(value)],
    );
  };
  const reads = async () => (await app.find(slider.name, "Slider")).aria.numeric_value;
  await set(before === most ? least : most);
  await app.until(async () => (await reads()) !== before, "the slider to move");
  await mirrored(app, "the settings");
  // The account keeps it, and the scenarios after this one share the account.
  await set(before);
  await app.until(async () => (await reads()) === before, "the slider to be put back");
  assert.deepEqual(app.errors, []);
}
