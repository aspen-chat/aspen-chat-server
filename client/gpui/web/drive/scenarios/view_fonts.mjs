// The stylesheet plugins' views draw in the app's fonts by (`view-fonts.css`), whose page is in an
// origin of its own: the deployment serves it as a stylesheet, every file it names is a font such
// a page may read, and it names every family a view's stacks do that the app ships.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const bridge = JSON.parse(
  readFileSync(new URL("../../../../../spec/plugin_view_bridge.json", import.meta.url), "utf8"),
);

/** Text only the named family draws among those the page has, by the script it is of. */
const DRAWN = {
  "Inclusive Sans Variable": "a",
  "Intel One Mono Variable": "a",
  "Noto Sans Variable": "Ж",
  "Aspen Noto Color Emoji": "😀",
  "Aspen Noto Color Emoji Unscaled": "😀",
  "Noto Sans Thai Variable": "ส",
  "Noto Sans Mongolian": "ᠮ",
  "Noto Serif Tibetan Variable": "བ",
  "Noto Sans JP Variable": "漢",
};

export default async function view_fonts({ browser, origin }) {
  const address = new URL(bridge.viewFonts, origin).href;
  const answer = await fetch(address);
  assert.equal(answer.status, 200);
  assert.match(answer.headers.get("content-type") ?? "", /^text\/css(;|$)/);
  // Its name never changes, so a kept copy would name files of a release no longer served.
  assert.equal(answer.headers.get("cache-control"), "no-cache");
  const css = await answer.text();

  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    await page.setContent(`<link rel="stylesheet" crossorigin href="${address}">`);
    const read = await page.evaluate(() => ({
      origin: window.origin,
      rules: [...document.styleSheets[0].cssRules].map((rule) => ({
        face: rule instanceof CSSFontFaceRule,
        family: rule.style?.getPropertyValue("font-family"),
        src: rule.style?.getPropertyValue("src"),
      })),
    }));
    assert.equal(read.origin, "null", "the page shares an origin with something");
    assert.equal(read.rules.length, css.split("@font-face").length - 1, "a rule was not read");
    assert.ok(read.rules.every(({ face, src }) => face && src));

    const files = new Set(
      [...css.matchAll(/url\("([^"]+)"\)/g)].map(([, url]) => new URL(url, address).href),
    );
    assert.ok(files.size > 600, `it names ${files.size} files`);
    for (const file of files) {
      const font = await fetch(file, { headers: { origin: "null" } });
      assert.equal(font.status, 200, file);
      assert.equal(font.headers.get("content-type"), "font/woff2", file);
      assert.equal(font.headers.get("access-control-allow-origin"), "*", file);
      const start = new Uint8Array(await font.arrayBuffer()).subarray(0, 4);
      assert.equal(new TextDecoder().decode(start), "wOF2", file);
    }

    const loaded = await page.evaluate(async (drawn) => {
      const loads = Object.entries(drawn).map(async ([family, text]) => {
        const faces = await document.fonts.load(`16px "${family}"`, text);
        return [family, faces.map((face) => face.status)];
      });
      return Object.fromEntries(await Promise.all(loads));
    }, DRAWN);
    assert.deepEqual(
      loaded,
      Object.fromEntries(Object.keys(DRAWN).map((family) => [family, ["loaded"]])),
    );
  } finally {
    await context.close();
  }
}
