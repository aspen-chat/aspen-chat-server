// Writes spec/text/caret_vectors.json: where Chromium's caret stops as the arrow keys move it
// through each case of spec/text/corpus.json that has the `caret` feature, which the GPUI client's
// caret check (client/gpui/app/tests/text) holds its own carets to.
//
// Each case is typed into an editable line whose direction is `auto` (its first strong letter
// decides, UAX #9 P2 and P3, as GPUI decides a line's), wide enough never to wrap. From the text's
// start the caret is moved left until it stops, then right until it stops (`right`, every stop from
// the left end to the right end), then left again (`left`). A stop is a byte offset in the text's
// UTF-8; a press that moves the caret's drawn place without changing its offset (Chromium's caret
// affinity at a change of direction) is a stop of its own, so an offset can repeat.
//
//   node client/gpui/scripts/caret_vectors.mjs [--check]
//
// `--check` writes nothing and exits 1 if the file differs from what Chromium answers now.

/* global document, getSelection -- what `page.evaluate` runs, runs in the page */

import { createRequire } from "node:module";
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../../", import.meta.url));
// Playwright as the web client's end-to-end tests have it (`@playwright/test` depends on it).
const app = createRequire(new URL("../../packages/app/package.json", import.meta.url));
const { chromium } = createRequire(app.resolve("@playwright/test"))("playwright");

const corpus = JSON.parse(readFileSync(`${root}spec/text/corpus.json`, "utf8"));
const outPath = `${root}spec/text/caret_vectors.json`;
const check = process.argv.includes("--check");

const encoder = new TextEncoder();
/** The UTF-8 byte offset of UTF-16 offset `offset` in `text`. */
function bytes(text, offset) {
  return encoder.encode(text.slice(0, offset)).length;
}

const browser = await chromium.launch();
const page = await browser.newPage();
await page.setContent(
  `<!doctype html><meta charset="utf-8"><div id="line" contenteditable="plaintext-only" dir="auto"
     style="white-space: pre; width: 100000px; font: 16px sans-serif; outline: none"></div>`,
);

async function walk(key, limit) {
  const stops = [];
  let last = null;
  for (let step = 0; step < limit; step += 1) {
    await page.keyboard.press(key);
    const now = await page.evaluate(() => {
      const selection = getSelection();
      const range = selection.getRangeAt(0);
      const rects = range.getClientRects();
      const rect = rects.length > 0 ? rects[0] : range.getBoundingClientRect();
      return { offset: selection.focusOffset, x: Math.round(rect.left * 100) / 100 };
    });
    if (last && now.offset === last.offset && now.x === last.x) {
      return stops;
    }
    stops.push(now.offset);
    last = now;
  }
  throw new Error(`the caret did not stop within ${limit} presses of ${key}`);
}

const cases = [];
for (const testCase of corpus.cases) {
  if (!testCase.features.includes("caret")) continue;
  const text = testCase.text;
  await page.evaluate((text) => {
    const line = document.getElementById("line");
    line.textContent = text;
    line.focus();
    const range = document.createRange();
    range.setStart(line.firstChild, 0);
    range.collapse(true);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
  }, text);
  const limit = text.length * 3 + 4;
  await walk("ArrowLeft", limit);
  const start = await page.evaluate(() => getSelection().focusOffset);
  const right = [start, ...(await walk("ArrowRight", limit))];
  const left = [right[right.length - 1], ...(await walk("ArrowLeft", limit))];
  cases.push({
    id: testCase.id,
    right: right.map((offset) => bytes(text, offset)),
    left: left.map((offset) => bytes(text, offset)),
  });
}
const version = browser.version();
await browser.close();

const vectors = {
  description:
    "Where Chromium's caret stops as the arrow keys move it through each case of corpus.json that has the caret feature, in a line whose direction its first strong letter decides. right: every stop from the line's left end to its right end, pressing the right arrow; left: back again, pressing the left arrow. Each stop is a UTF-8 byte offset in the case's text. Written by client/gpui/scripts/caret_vectors.mjs; the GPUI client's caret check (client/gpui/app/tests/text) holds its carets to it.",
  chromium: version,
  cases,
};
const written = `${JSON.stringify(vectors, null, 2)}\n`;
if (check) {
  const current = readFileSync(outPath, "utf8");
  if (
    JSON.parse(current).cases.length !== cases.length ||
    JSON.stringify(JSON.parse(current).cases) !== JSON.stringify(cases)
  ) {
    console.error("spec/text/caret_vectors.json differs from what Chromium answers now");
    process.exit(1);
  }
} else {
  writeFileSync(outPath, written);
  console.log(`wrote ${cases.length} cases from Chromium ${version}`);
}
