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

/** Holds the screen `what` to both, saving a picture of it. */
export async function audited(app, what) {
  await app.page.waitForTimeout(500);
  await app.shot(what);
  await mirrored(app, what);
  const found = await violations(app);
  return found.map((violation) => `${what}: ${violation}`);
}
