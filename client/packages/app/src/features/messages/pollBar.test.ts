import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { contrast, luminanceOf } from "../../theme/nameColors";
import { PALETTES } from "../../theme/palettes";

/**
 * The strips that show how far each answer's share reaches (`PollCard.tsx`'s `ChoiceRow`), the
 * reader's own choice's and the others', held to WCAG 1.4.11's 3:1 for graphics against what
 * they end on: the card's raised surface, and the hover beneath the row under the pointer. The
 * GPUI client draws the same tokens and holds them to the same in `theme.rs`'s tests.
 */
const BARS = ["poll-bar", "poll-bar-mine"];
const GROUNDS = ["surface-raised", "surface-hover"];
const GRAPHICS_CONTRAST = 3;

const styles = readFileSync(
  join(dirname(fileURLToPath(import.meta.url)), "..", "..", "styles.css"),
  "utf8",
).replace(/\/\*[\s\S]*?\*\//g, "");

/** The declarations of the block that starts at `open` (the index of its `{`). */
function declarations(open: number): Map<string, string> {
  let depth = 0;
  let close = open;
  for (; close < styles.length; close += 1) {
    if (styles[close] === "{") depth += 1;
    if (styles[close] === "}" && --depth === 0) break;
  }
  const found = new Map<string, string>();
  for (const [, name, value] of styles
    .slice(open + 1, close)
    .matchAll(/(--[\w-]+)\s*:\s*([^;{}]+);/g)) {
    if (name !== undefined && value !== undefined) {
      found.set(name, value.replace(/\s+/g, " ").trim());
    }
  }
  return found;
}

function block(selector: RegExp): Map<string, string> {
  const match = selector.exec(styles);
  if (match === null) {
    throw new Error(`styles.css has no rule ${String(selector)}`);
  }
  return declarations(match.index + match[0].length - 1);
}

const theme = block(/@theme[^{]*\{/);
const more = block(/:root\[data-contrast="more"\]\s*\{/);

type Rgb = [number, number, number];

const linear = (c: number) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
const gamma = (c: number) => (c <= 0.0031308 ? c * 12.92 : 1.055 * c ** (1 / 2.4) - 0.055);

/** sRGB to Oklab and back, as CSS Color 4 gives them, for `color-mix(in oklab, …)`. */
function oklab([r, g, b]: Rgb): Rgb {
  const [lr, lg, lb] = [r, g, b].map(linear) as Rgb;
  const l = Math.cbrt(0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb);
  const m = Math.cbrt(0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb);
  const s = Math.cbrt(0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb);
  return [
    0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
  ];
}

function srgb([L, a, b]: Rgb): Rgb {
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  return [
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
  ].map((c) => gamma(Math.min(Math.max(c, 0), 1))) as Rgb;
}

/** The arguments of a function's parentheses, split at its top-level commas. */
function args(inner: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let start = 0;
  for (let at = 0; at < inner.length; at += 1) {
    if (inner[at] === "(") depth += 1;
    if (inner[at] === ")") depth -= 1;
    if (inner[at] === "," && depth === 0) {
      parts.push(inner.slice(start, at).trim());
      start = at + 1;
    }
  }
  parts.push(inner.slice(start).trim());
  return parts;
}

/** A value as `styles.css` writes one, resolved; anything else fails, so none goes unchecked. */
function resolve(value: string, vars: Map<string, string>, dark: boolean, depth = 0): Rgb {
  if (depth > 16) {
    throw new Error(`${value} refers to itself`);
  }
  const hex = /^#([0-9a-f]{6})$/i.exec(value);
  if (hex !== null) {
    return [0, 2, 4].map((at) => Number.parseInt(value.slice(1 + at, 3 + at), 16) / 255) as Rgb;
  }
  const call = /^([\w-]+)\((.*)\)$/.exec(value);
  const [name, inner] = [call?.[1], call?.[2]];
  if (name === "var" && inner !== undefined) {
    const named = vars.get(inner.trim());
    if (named === undefined) {
      throw new Error(`${inner} is not set`);
    }
    return resolve(named, vars, dark, depth + 1);
  }
  if (name === "light-dark" && inner !== undefined) {
    const [light, darkValue] = args(inner);
    return resolve((dark ? darkValue : light) ?? "", vars, dark, depth + 1);
  }
  if (name === "color-mix" && inner !== undefined) {
    const [space, first, second] = args(inner);
    const share = /^(.*) (\d+(?:\.\d+)?)%$/.exec(first ?? "");
    if (space === "in oklab" && share?.[1] !== undefined && share[2] !== undefined) {
      const p = Number(share[2]) / 100;
      const a = oklab(resolve(share[1], vars, dark, depth + 1));
      const b = oklab(resolve(second ?? "", vars, dark, depth + 1));
      return srgb(a.map((channel, i) => channel * p + (b[i] ?? 0) * (1 - p)) as Rgb);
    }
  }
  throw new Error(`a colour this test does not read: ${value}`);
}

const hexOf = (rgb: Rgb) =>
  `#${rgb
    .map((c) =>
      Math.round(c * 255)
        .toString(16)
        .padStart(2, "0"),
    )
    .join("")}`;

describe("poll bars", () => {
  it("reach 3:1 against the card in every palette, scheme, and contrast", () => {
    const failures: string[] = [];
    let checked = 0;
    for (const palette of PALETTES) {
      const own = block(new RegExp(`\\[data-theme="${palette}"\\]\\s*\\{`));
      for (const level of ["standard", "more"] as const) {
        const vars = new Map([...theme, ...own, ...(level === "more" ? more : [])]);
        for (const dark of [false, true]) {
          const colour = (token: string) =>
            luminanceOf(hexOf(resolve(`var(--color-${token})`, vars, dark)));
          for (const bar of BARS) {
            for (const ground of GROUNDS) {
              const ratio = contrast(colour(bar), colour(ground));
              checked += 1;
              if (ratio < GRAPHICS_CONTRAST) {
                failures.push(
                  `${palette} ${dark ? "dark" : "light"} ${level}: ${bar} on ${ground} is ` +
                    `${ratio.toFixed(2)}:1`,
                );
              }
            }
          }
        }
      }
    }
    expect(checked).toBe(PALETTES.length * 2 * 2 * BARS.length * GROUNDS.length);
    expect(failures).toEqual([]);
  });
});
