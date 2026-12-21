// Draws each case of spec/text/corpus.json in Chromium and in GPUI's offscreen renderer, plain and
// with a third of it selected, and fails on any case whose two pictures differ by more than the
// threshold the comparison states (client/gpui/app/examples/text_pixels.rs, which also says how
// they are scored).
//
// Each case is drawn a second time in a family the reader chose (`<case>.chosen`), plain and
// selected; the TypeScript client's picture is of its own stack alone.
//
// GPUI says what to draw (`text_pixels plan`): the colours, the box, and for each case its
// direction, the range selected, and the faces it draws the case in, which Chromium is given by
// @font-face and no others, so the two draw from the same files and differ only in how they lay
// out and rasterize them. A third picture of each case is Chromium given the TypeScript client's
// own stylesheets and font stack instead, choosing the faces itself from the same Fontsource
// slices by `unicode-range`, which `fallbackFonts.ts` writes first, as the web client's build
// does; GPUI's plain picture is held to it too. Chromium's pictures are saved beside GPUI's, and
// for each pair over the threshold a `.diff.png` (red where only Chromium drew, cyan where only
// GPUI did).
//
//   node client/gpui/scripts/text_pixels.mjs [directory]
//
// The directory defaults to target/text-pixels under client/gpui. Cargo builds into
// CARGO_TARGET_DIR where it is set.

/* global document, getComputedStyle, getSelection -- what `page.evaluate` runs, runs in the page */

import { createRequire } from "node:module";
import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const gpui = fileURLToPath(new URL("../", import.meta.url));
// Playwright as the web client's end-to-end tests have it (`@playwright/test` depends on it).
const app = createRequire(new URL("../../packages/app/package.json", import.meta.url));
const { chromium } = createRequire(app.resolve("@playwright/test"))("playwright");

const directory = resolve(process.argv[2] ?? `${gpui}target/text-pixels`);
mkdirSync(directory, { recursive: true });

/** Runs the comparison's example with `args`, from `client/gpui`. */
function example(args, capture) {
  const run = spawnSync(
    "cargo",
    ["run", "--quiet", "-p", "aspen_gpui", "--example", "text_pixels", "--", ...args],
    { cwd: gpui, stdio: ["ignore", capture ? "pipe" : "inherit", "inherit"], encoding: "utf8" },
  );
  if (run.error) {
    throw run.error;
  }
  return run;
}

// The TypeScript client's generated font stylesheets, as its build writes them.
const { fallbackFonts } = await import(
  new URL("../../packages/app/fallbackFonts.ts", import.meta.url)
);
fallbackFonts().configResolved();

const planned = example(["plan", directory], true);
if (planned.status !== 0) {
  process.exit(planned.status ?? 1);
}
const plan = JSON.parse(planned.stdout);

const escape = (text) =>
  text.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);

function page(entry) {
  const faces = entry.faces
    .map(
      (face) =>
        `@font-face { font-family: "${face.family}"; src: ${face.src}; size-adjust: ${face.sizeAdjust * 100}%; }`,
    )
    .join("\n");
  const families = entry.faces.map((face) => `"${face.family}"`).join(", ");
  return `<!doctype html><meta charset="utf-8"><style>
${faces}
html, body { margin: 0; background: ${plan.paper}; }
#line {
  box-sizing: border-box; width: ${plan.width}px; height: ${plan.height}px; padding: ${plan.padding}px;
  font-family: ${families}; font-size: ${plan.fontSize}px; line-height: ${plan.lineHeight}px;
  font-synthesis: none; color: ${plan.ink}; overflow: hidden;
  /* As the TypeScript client sets a message's body and its paragraphs (\`.message-body\`). */
  overflow-wrap: anywhere; white-space: pre-wrap;
}
#line::selection { background: ${plan.selection}; color: ${plan.selectionInk}; }
</style><div id="line" dir="${entry.rightToLeft ? "rtl" : "ltr"}">${escape(entry.text)}</div>`;
}

/** The case as the TypeScript client draws a message's text, faces and stack its own. */
function typescriptPage(entry) {
  const { typescript } = plan;
  const links = typescript.stylesheets
    .map((href) => `<link rel="stylesheet" href="${escape(href)}">`)
    .join("\n");
  return `<!doctype html><html lang="${typescript.lang}"><meta charset="utf-8">${links}<style>
html, body { margin: 0; background: ${plan.paper}; }
#line {
  box-sizing: border-box; width: ${plan.width}px; height: ${plan.height}px; padding: ${plan.padding}px;
  font-family: ${typescript.fontFamily}; font-size: ${plan.fontSize}px; line-height: ${plan.lineHeight}px;
  color: ${plan.ink}; overflow: hidden;
  overflow-wrap: anywhere; white-space: pre-wrap;
}
</style><div id="line" dir="${entry.rightToLeft ? "rtl" : "ltr"}">${escape(entry.text)}</div>`;
}

const browser = await chromium.launch({ args: ["--font-render-hinting=none"] });
const context = await browser.newContext({
  viewport: { width: plan.width, height: plan.height },
  deviceScaleFactor: plan.scale,
});
const tab = await context.newPage();
for (const entry of plan.cases) {
  const file = `${directory}/${entry.id}.html`;
  writeFileSync(file, page(entry));
  await tab.goto(pathToFileURL(file).href);
  await tab.evaluate(() => document.fonts.ready);
  await tab.screenshot({ path: `${directory}/${entry.id}.chromium.png` });
  // Where Chromium draws the selection's ground, for the comparison to take it back to the
  // paper: the range's boxes, in CSS pixels, as left, top, right, bottom.
  const grounds = await tab.evaluate(([start, end]) => {
    const text = document.getElementById("line").firstChild;
    const range = document.createRange();
    range.setStart(text, start);
    range.setEnd(text, end);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
    return Array.from(range.getClientRects(), (box) => [box.left, box.top, box.right, box.bottom]);
  }, entry.selected);
  writeFileSync(`${directory}/${entry.id}.selected.rects.json`, JSON.stringify(grounds));
  await tab.screenshot({ path: `${directory}/${entry.id}.selected.chromium.png` });
  if (entry.chosen) {
    continue;
  }

  const typescriptFile = `${directory}/${entry.id}.typescript.html`;
  writeFileSync(typescriptFile, typescriptPage(entry));
  await tab.goto(pathToFileURL(typescriptFile).href);
  // Every slice the text calls for, loaded: `document.fonts.ready` settles before a face that
  // `unicode-range` asks for is requested.
  await tab.evaluate(async () => {
    const line = document.getElementById("line");
    await document.fonts.load(`16px ${getComputedStyle(line).fontFamily}`, line.textContent);
    await document.fonts.ready;
  });
  await tab.screenshot({ path: `${directory}/${entry.id}.typescript.chromium.png` });
}
await browser.close();

process.exit(example(["compare", directory], false).status ?? 1);
