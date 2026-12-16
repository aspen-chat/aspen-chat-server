import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import type { Plugin } from "vite";

/**
 * The faces Aspen falls back to for whatever its own typefaces do not draw: a Noto Sans for
 * every script in present-day use for a language of more than ten thousand living speakers
 * (Noto Serif Tibetan for Tibetan, which has no Noto Sans face) and the five regional Noto Sans
 * CJK faces, bundled from Fontsource, and Noto Color Emoji, built from Google's own releases by
 * `scripts/noto_emoji.py` into `fonts/noto-color-emoji/` (Fontsource's build of it carries only
 * SVG glyphs, which Chromium and WebKit on an iPhone draw blank).
 *
 * Fontsource's own stylesheets would bring each family's Latin, Cyrillic, maths, and symbol
 * slices too, which Inclusive Sans and Noto Sans already draw, and its static packages name a
 * WOFF beside every WOFF2. So this plugin writes two stylesheets from them when Vite starts:
 * `src/generated/fontFaces.css`, each family's own script slices (named, or numbered where a
 * large family is cut by Unicode range) in WOFF2 alone and the emoji faces, some 600 kB of
 * rules that `main.tsx` loads without holding up the first paint; and
 * `src/generated/fontStacks.css`, the custom properties `styles.css` builds its font stacks on,
 * loaded with the page: `--font-emoji`, `--font-emoji-unscaled`, `--emoji-scale`, `--font-scripts`
 * (in the order below), and `--font-han`, whose regional face comes first for the page's
 * language (`<html lang>`), since one Han character is drawn differently in Japanese, Korean,
 * and Simplified, Traditional, and Hong Kong Chinese, and a message does not say which it is in.
 *
 * Left out: scripts now written only for history or liturgy (Kaithi, Modi, Sharada, Takri,
 * Grantha, Rejang, Osmanya, and the like), those of dead languages, those whose languages have
 * fewer speakers (Cherokee, Osage, Buhid, Tagbanwa), Devanagari, which Noto Sans has, and
 * stylistic variants (looped Thai and Lao, unjoined Adlam).
 */

/**
 * The families, by Fontsource id: `fallbackFonts.json`, which `scripts/svg_fonts.py` reads too,
 * so SVG previews are drawn with the same faces the app falls back to.
 */
interface FallbackFamilies {
  /** Variable families, by id after `noto-sans-`. */
  variable: readonly string[];
  /** Families Fontsource has in one weight only, by id after `noto-sans-`. */
  static: readonly string[];
  /** Variable serif families for scripts with no Noto Sans face, by id after `noto-serif-`. */
  serifVariable: readonly string[];
  /** The regional CJK faces, by id after `noto-sans-`, in the order a page of no CJK language uses. */
  han: readonly string[];
  /**
   * For each regional face, the languages whose readers expect it first, as `:lang()` arguments.
   * Where several match, the last face in `han`'s order wins, so a Hong Kong page that names its
   * script too still finds its own after Traditional.
   */
  hanLanguages: Record<string, readonly string[]>;
  /** Slices of a family that the faces before it already draw, or that are not its script. */
  sharedSubsets: readonly string[];
  /**
   * How much larger than the text around them emoji are drawn (`size-adjust`), and custom emoji's
   * pictures with them (`--emoji-scale`, read by `CustomEmojiGlyph`).
   */
  emojiScale: number;
}

const HAN_IDS = ["sc", "tc", "hk", "jp", "kr"] as const;
type Han = (typeof HAN_IDS)[number];

const here = dirname(fileURLToPath(import.meta.url));
const families = JSON.parse(
  readFileSync(join(here, "fallbackFonts.json"), "utf8"),
) as FallbackFamilies;

function isHan(id: string): id is Han {
  return (HAN_IDS as readonly string[]).includes(id);
}

if (
  Object.keys(families.hanLanguages).length !== HAN_IDS.length ||
  !Object.keys(families.hanLanguages).every(isHan)
) {
  throw new Error("fallbackFonts.json: hanLanguages names every regional face, and nothing else");
}
/** The languages whose readers expect one regional face first, as `:lang()` arguments. */
const HAN_LANGUAGES = families.hanLanguages as Record<Han, readonly string[]>;

const HAN: readonly Han[] = families.han.map((id) => {
  if (!isHan(id)) {
    throw new Error(`fallbackFonts.json: ${id} is not a regional face`);
  }
  return id;
});
if (new Set(HAN).size !== HAN.length || HAN.length !== HAN_IDS.length) {
  throw new Error("fallbackFonts.json: every regional face is in han, once");
}

if (!Number.isFinite(families.emojiScale) || families.emojiScale <= 0) {
  throw new Error("fallbackFonts.json: emojiScale is a positive number");
}

const SHARED_SUBSETS = new Set(families.sharedSubsets);

interface Family {
  /** The package, as imported. */
  name: string;
  /** Its id, which begins each slice's comment in its stylesheet. */
  id: string;
}

const scripts: Family[] = [
  ...families.variable.map((id) => ({
    name: `@fontsource-variable/noto-sans-${id}`,
    id: `noto-sans-${id}`,
  })),
  ...families.static.map((id) => ({ name: `@fontsource/noto-sans-${id}`, id: `noto-sans-${id}` })),
  ...families.serifVariable.map((id) => ({
    name: `@fontsource-variable/noto-serif-${id}`,
    id: `noto-serif-${id}`,
  })),
];
const han: Record<Han, Family> = Object.fromEntries(
  HAN.map((id) => [id, { name: `@fontsource-variable/noto-sans-${id}`, id: `noto-sans-${id}` }]),
) as Record<Han, Family>;
const generated = join(here, "src/generated");
const emojiDirectory = join(here, "fonts/noto-color-emoji");
const require = createRequire(import.meta.url);

/** Each `@font-face` in a Fontsource stylesheet, after the comment naming its slice. */
const FACE = /\/\* (\S+) \*\/\s*@font-face \{([^}]*)\}/g;
const FAMILY = /font-family: '([^']+)'/;
const WOFF2 = /url\(\.\/(files\/[^)]+\.woff2)\) format\('(woff2(?:-variations)?)'\)/;
const SRC = /src: [^;]+;/;

/** The family's own slices from its stylesheet, as `@font-face` rules naming WOFF2 alone. */
function faces(family: Family): { css: string; fontFamily: string } {
  const stylesheet = require.resolve(family.name);
  const directory = relative(generated, dirname(stylesheet)).split("\\").join("/");
  let fontFamily: string | undefined;
  const rules: string[] = [];
  for (const [, slice = "", body = ""] of readFileSync(stylesheet, "utf8").matchAll(FACE)) {
    // `noto-sans-arabic-arabic-wght-normal`, `noto-sans-jp-[12]-wght-normal`.
    const subset = slice.slice(family.id.length + 1).replace(/-(wght|\d+)-(normal|italic)$/, "");
    if (SHARED_SUBSETS.has(subset)) {
      continue;
    }
    const woff2 = WOFF2.exec(body);
    const name = FAMILY.exec(body)?.[1];
    if (woff2 === null || name === undefined) {
      throw new Error(`${family.name}: unexpected @font-face for ${slice}`);
    }
    fontFamily ??= name;
    const src = `src: url("${directory}/${woff2[1] ?? ""}") format("${woff2[2] ?? ""}");`;
    rules.push(`@font-face {${body.replace(SRC, src)}}`);
  }
  if (fontFamily === undefined) {
    throw new Error(`${family.name}: no slices of its own`);
  }
  return { css: rules.join("\n"), fontFamily };
}

/** What `scripts/noto_emoji.py` writes beside the emoji fonts it builds. */
interface EmojiManifest {
  colrv1: string;
  sbix: string;
  /** Both builds' ascent, descent, and line gap, as fractions of the em. */
  metrics: { ascent: number; descent: number; lineGap: number };
}

/**
 * The emoji face's family, a name of Aspen's own: a page without the face (a plugin's view
 * whose deployment does not serve it) skips a name no system has, where the system's Noto
 * Color Emoji, which has glyphs for the digits and the space, would draw every number and gap.
 */
const EMOJI_FAMILY = "Aspen Noto Color Emoji";

/**
 * The same face at its own size, for what is sized for the glyph as drawn at its font size: the
 * emoji picker's 40px cells (`EmojiPicker.tsx`) and a reaction's emoji (`emoji-unscaled` in
 * `styles.css`).
 */
const EMOJI_UNSCALED_FAMILY = "Aspen Noto Color Emoji Unscaled";

const EMOJI_SCALE = families.emojiScale;

/** A fraction as a CSS percentage, to the precision a browser lays text out at. */
function percent(fraction: number): string {
  return `${String(Number((fraction * 100).toFixed(4)))}%`;
}

/**
 * The emoji face: Google's COLRv1 build for the browsers that draw COLRv1 (Chromium and Firefox),
 * and its bitmaps as `sbix` for the rest (WebKit), which `tech()` lets each browser choose
 * between without fetching the other. Each is one whole file: WebKit draws a sequence (a family,
 * a skin tone, a flag) apart when its characters come from different `unicode-range` slices.
 *
 * `size-adjust` scales the glyphs and every metric of the face, the overrides among them, so the
 * overrides are the face's own metrics (from the manifest) divided by the scale: the glyphs grow
 * into the room above and below them, and a line holding one is as tall as it is at the face's
 * own size.
 */
function emojiFaces(): { css: string; fontFamily: string; unscaledFamily: string } {
  const manifest = JSON.parse(
    readFileSync(join(emojiDirectory, "manifest.json"), "utf8"),
  ) as EmojiManifest;
  const { metrics } = manifest;
  const directory = relative(generated, emojiDirectory).split("\\").join("/");
  const rule = (family: string, adjustments: string) => `@font-face {
  font-family: ${quoted(family)};
  font-style: normal;
  font-display: swap;
  font-weight: 400;${adjustments}
  src:
    url("${directory}/${manifest.colrv1}") format("woff2") tech(color-COLRv1),
    url("${directory}/${manifest.sbix}") format("woff2") tech(color-sbix);
}`;
  const css = [
    rule(
      EMOJI_FAMILY,
      `
  size-adjust: ${percent(EMOJI_SCALE)};
  ascent-override: ${percent(metrics.ascent / EMOJI_SCALE)};
  descent-override: ${percent(metrics.descent / EMOJI_SCALE)};
  line-gap-override: ${percent(metrics.lineGap / EMOJI_SCALE)};`,
    ),
    rule(EMOJI_UNSCALED_FAMILY, ""),
  ].join("\n");
  return { css, fontFamily: EMOJI_FAMILY, unscaledFamily: EMOJI_UNSCALED_FAMILY };
}

function quoted(name: string): string {
  return `"${name}"`;
}

const HEADER = "/* Written by fallbackFonts.ts when Vite starts; do not edit. */";

function generate(): { faces: string; stacks: string } {
  const scriptFaces = scripts.map(faces);
  const hanFaces = Object.fromEntries(HAN.map((id) => [id, faces(han[id])])) as Record<
    Han,
    ReturnType<typeof faces>
  >;
  const emoji = emojiFaces();
  const hanStack = (first?: Han) =>
    [...(first === undefined ? [] : [first]), ...HAN.filter((id) => id !== first)]
      .map((id) => quoted(hanFaces[id].fontFamily))
      .join(", ");
  return {
    faces: [
      HEADER,
      emoji.css,
      ...scriptFaces.map((face) => face.css),
      ...HAN.map((id) => hanFaces[id].css),
      "",
    ].join("\n"),
    stacks: [
      HEADER,
      `:root {
  --font-emoji: ${quoted(emoji.fontFamily)};
  --font-emoji-unscaled: ${quoted(emoji.unscaledFamily)};
  --emoji-scale: ${String(EMOJI_SCALE)};
  --font-scripts: ${scriptFaces.map((face) => quoted(face.fontFamily)).join(", ")};
  --font-han: ${hanStack()};
}`,
      ...HAN.map(
        (id) =>
          `${HAN_LANGUAGES[id].map((language) => `:root:lang(${language})`).join(", ")} {
  --font-han: ${hanStack(id)};
}`,
      ),
      "",
    ].join("\n"),
  };
}

/** Writes `css` to `name`, unless it already holds it, which would reload a dev server for nothing. */
function write(name: string, css: string): void {
  const path = join(generated, name);
  let current: string | undefined;
  try {
    current = readFileSync(path, "utf8");
  } catch {
    current = undefined;
  }
  if (current !== css) {
    writeFileSync(path, css);
  }
}

/**
 * Writes the fallback faces' stylesheets before anything imports them. The fonts' licences
 * travel with the build among every package's (`attributions/plugin.ts`).
 */
export function fallbackFonts(): Plugin {
  return {
    name: "aspen-fallback-fonts",
    configResolved() {
      const { faces, stacks } = generate();
      mkdirSync(generated, { recursive: true });
      write("fontFaces.css", faces);
      write("fontStacks.css", stacks);
    },
  };
}
