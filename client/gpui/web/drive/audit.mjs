// The audit a screen is held to in a browser: the rules the TypeScript client's pages are held to
// (axe's, `packages/app/e2e`), over the elements that stand for what the app draws, and those
// elements against the tree the app built (`mirrored.mjs`).

import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { differences, misplaced } from "./mirrored.mjs";

const app_package = createRequire(new URL("../../../packages/app/package.json", import.meta.url));
const { AxeBuilder } = app_package("@axe-core/playwright");

/** axe's rules that the elements cannot be judged by, each with what holds what it asks for. */
const ELSEWHERE = {
  "color-contrast":
    "the colours are on the canvas; `theme.rs`'s tests hold them to WCAG's contrast, and " +
    "`mirrored.mjs` the words to those drawn",
};

/**
 * What may be in no landmark: a menu and a tooltip, which float over the page as the TypeScript
 * client's do, and the field typed through, which stands for the app's where it is read
 * (`aria-owns`), inside the landmark the app's is in, which axe does not follow.
 */
const OVER_THE_PAGE = /^<(div[^>]* role="(menu|tooltip)"|(textarea|input)[^>]* id="typed-)/;

/** Waits until the page stands for the tree the app built, and fails with what keeps differing. A
 *  frame may be drawn between the two being read, so only what stays is a difference. */
export async function mirrored(app, what) {
  let found;
  for (let tries = 0; tries < 5; tries += 1) {
    found = [...(await differences(app)), ...(await misplaced(app))];
    if (found.length === 0) {
      return;
    }
    await app.page.waitForTimeout(300);
  }
  assert.fail(`${what} differs from what the app built:\n${found.join("\n")}`);
}

/** What axe finds wrong with the page, each as a sentence; not with what it shows in a frame, which
 *  is another's page. `mirrored` holds the frame itself to its name and place. */
export async function violations(app) {
  const { violations } = await new AxeBuilder({ page: app.page })
    .disableRules(Object.keys(ELSEWHERE))
    .exclude("iframe")
    .analyze();
  return violations.flatMap(({ id, nodes }) =>
    nodes
      .filter(({ html }) => id !== "region" || !OVER_THE_PAGE.test(html))
      .map(({ html, failureSummary }) => `${id}: ${html.slice(0, 200)}: ${failureSummary}`),
  );
}

/** What a person operates, which offers something to do to it unless it is disabled, and only then. */
export const OPERATED = new Set([
  "Button",
  "Link",
  "CheckBox",
  "RadioButton",
  "Switch",
  "Tab",
  "Slider",
  "TextInput",
  "MultilineTextInput",
  "MenuItem",
]);

/** Those the menu they are in has the focus for. */
const MENU_LED = new Set(["MenuItem"]);

/** The actions that only reach an element, which a disabled one may offer. */
const REACHING = new Set(["Focus", "Blur", "ScrollIntoView"]);

/** The keys of the nodes hidden from assistive technology, each hidden itself or within one that
 *  is (`aria_hidden`), which a screen reader is never handed. */
function hidden(nodes) {
  const byKey = new Map(nodes.map((node) => [node.key, node]));
  const found = new Set();
  const hide = (node) => {
    if (node && !found.has(node.key)) {
      found.add(node.key);
      node.children.forEach((child) => hide(byKey.get(child)));
    }
  };
  nodes.filter(({ aria }) => aria.hidden === true).forEach(hide);
  return found;
}

/** The controls the app says are disabled that offer something to do, those it says work that offer
 *  nothing, those a pointer can press that the keyboard cannot reach, and anything hidden from
 *  assistive technology that takes focus, each as a sentence. A hidden node is judged by the last
 *  alone (axe's aria-hidden-focus, in the tree): it may be pressed by the pointer and nothing else.
 *  Whether a hidden control has another way to the same thing, which the keyboard reaches, is the
 *  hiding code's to answer, and its call site says which way that is. */
export async function contradictions(app) {
  const { nodes } = await app.tree();
  const unsaid = hidden(nodes);
  const focused = nodes
    .filter(({ key, aria }) => unsaid.has(key) && (aria.on_action ?? []).includes("Focus"))
    .map(({ role, name }) => `hidden: ${role} ${JSON.stringify(name ?? "")} takes focus`);
  const judged = nodes
    .filter(({ role, key }) => OPERATED.has(role) && !unsaid.has(key))
    .flatMap(({ role, name, aria }) => {
      const actions = aria.on_action ?? [];
      const offers = actions.filter((action) => !REACHING.has(action));
      const disabled = aria.disabled === true;
      const said = `${role} ${JSON.stringify(name ?? "")}`;
      if (disabled !== offers.length > 0) {
        return disabled || MENU_LED.has(role) || actions.includes("Focus")
          ? []
          : [`keyboard: ${said} can be pressed and not focused`];
      }
      return disabled
        ? [`disabled: ${said} offers ${offers.join(", ")}`]
        : [`action: ${said} says it works and offers nothing`];
    });
  return [...focused, ...judged];
}

/** Holds the screen `what` to all of it, saving a picture of it. */
export async function audited(app, what) {
  await app.page.waitForTimeout(500);
  await app.shot(what);
  await mirrored(app, what);
  const found = [...(await contradictions(app)), ...(await violations(app))];
  return found.map((violation) => `${what}: ${violation}`);
}
