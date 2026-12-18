// The fonts the page fetches: none for text Aspen's own faces draw, and for every other script the
// faces that draw it and no others, until nothing in the text corpus (`spec/text/`) is missing and
// only what no face Aspen ships has is left to the browser's own fonts. A font that cannot be
// fetched is stood in for, never waited for.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const corpus = JSON.parse(
  readFileSync(new URL("../../../../../spec/text/corpus.json", import.meta.url), "utf8"),
);

/**
 * What the browser's own fonts draw of the corpus, by case: letters under marks and jamo no one
 * face Aspen ships has together, and emoji asked for as text. The TypeScript client's page draws
 * them so too.
 */
const BY_BROWSER = {
  "latin-stacked-marks": ["Z\u0335\u030d", "a\u0334\u031b", "l\u0337", "g\u0336", "o\u0338"],
  "marks-from-fallback": [
    "a\u0332",
    "\u00e4\u0332",
    "x\u0332",
    "y\u0332",
    "t\u0361",
    "e\u0360",
    "n\u0303\u0332",
    "Z\u0335\u030d",
    "a\u0334\u031b",
  ],
  "marks-in-mixed-faces": [
    "\u00e4\u0332",
    "Z\u0335\u030d",
    "a\u0334\u031b",
    "\u0401\u0332",
    "\u05e9\u05b8\u0332",
  ],
  "hangul-jamo": [
    "\u1112\u1161\u11ab",
    "\u1100\u1173\u11af",
    "\u1112\u119e\u11ab",
    "\u1100\u1173\u11af",
  ],
  "cyrillic-titlo": [
    "\u0433\u0483",
    "\u0434\u2ded\u0487",
    "\u0442\u0483",
    "\u0430\u0483",
    "\u0432\u0483",
    "\u0433\u0483",
  ],
  "ipa-tone-marks": ["a\u1dc4", "a\u1dc5", "a\u1dc6", "a\u1dc7"],
  "variation-selectors": ["\u2269\ufe00", "\u26f5\ufe0e"],
  "emoji-presentation": ["\u263a\ufe0e", "\u2764\ufe0e", "\u2708\ufe0e"],
};

/** The font files `app` asks for from here on, by name without its digest. */
function fetched(app) {
  const files = [];
  app.page.on("request", (request) => {
    const { pathname } = new URL(request.url());
    if (pathname.startsWith("/assets/fonts/")) {
      files.push(pathname.slice("/assets/fonts/".length).replace(/-[0-9a-f]{16}\.woff2$/, ""));
    }
  });
  return files;
}

/** How the app draws `text`, once the fonts it asks for are here. */
function drawn(app, text) {
  return app.until(async () => {
    const answer = await app.page.evaluate(async (asked) => {
      const module = await import(new URL("/aspen_web.js", window.location.href).href);
      return JSON.parse(module.text_drawn(asked));
    }, text);
    return answer.waiting === 0 && answer;
  }, `the fonts of ${text}`);
}

export default async function fonts({ open, name }) {
  const app = await open();
  const files = fetched(app);
  await app.goto("/");
  assert.deepEqual(files, [], "a page of English fetched a font before any text needed one");

  await drawn(app, "สวัสดี");
  assert.deepEqual(files, ["noto-sans-thai-thai-wght-normal"]);

  const failures = [];
  const byBrowser = {};
  for (const { id, text } of corpus.cases) {
    for (const line of text.split("\n")) {
      const { missing, browser } = await drawn(app, line);
      if (missing.length > 0) {
        failures.push(`${id}: ${JSON.stringify(missing)}`);
      }
      if (browser.length > 0) {
        byBrowser[id] = [...(byBrowser[id] ?? []), ...browser];
      }
    }
  }
  assert.deepEqual(failures, []);
  assert.deepEqual(byBrowser, BY_BROWSER);
  assert.equal(new Set(files).size, files.length, "a font was fetched twice");
  console.log(`the text corpus took ${files.length} fonts`);

  await app.sign_in(name);
  await app.fill("Message", "日本語 한국어 العربية עברית ไทย हिन्दी ქართული a̲ Z̵̍ 👩‍👩‍👧‍👦 🏳️‍🌈");
  await app.until(async () => (await drawn(app, "日")) && true, "the message's fonts");
  await app.shot("a-message-in-many-scripts");

  const offline = await open();
  await offline.page.route("**/assets/fonts/**", (route) => route.abort());
  await offline.goto("/");
  assert.deepEqual((await drawn(offline, "漢字")).browser, ["漢", "字"]);
  assert.deepEqual((await drawn(offline, "สวัสดี")).browser, ["ส", "วั", "ส", "ดี"]);
}
