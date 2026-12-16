import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";
import { MAX_HIGHLIGHT_LENGTH, highlightable } from "./CodeBlock";
import { ensureLanguage, highlight } from "./highlighter";
import vectors from "../../../../../../spec/code_highlight_vectors.json";

/** The code palette's colours, by the custom property `styles.css` colours each class with. */
const COLOURS = ["keyword", "string", "comment", "number", "type", "attr"] as const;
type Colour = (typeof COLOURS)[number];

const styles = readFileSync(
  join(dirname(fileURLToPath(import.meta.url)), "..", "..", "styles.css"),
  "utf8",
);

/** The colour `styles.css` gives each highlight.js class, read from its rules. */
const classColours: ReadonlyMap<string, Colour> = (() => {
  const sheet = new CSSStyleSheet();
  // Only the rules over highlight.js's classes: the rest of the file is Tailwind's, which the
  // CSS object model does not read.
  const start = styles.indexOf("/* highlight.js token classes");
  const end = styles.indexOf("/* A custom emoji's picture");
  sheet.replaceSync(styles.slice(start, end));
  const colours = new Map<string, Colour>();
  for (const rule of Array.from(sheet.cssRules)) {
    if (!(rule instanceof CSSStyleRule)) {
      continue;
    }
    const value = rule.style.getPropertyValue("color");
    const colour = COLOURS.find((name) => value === `var(--color-code-${name})`);
    if (colour === undefined) {
      continue;
    }
    for (const selector of rule.selectorText.split(",")) {
      colours.set(selector.trim(), colour);
    }
  }
  return colours;
})();

/** The colour of the text inside `element`, from its nearest highlight.js class that has one. */
function colourOf(element: Element | null): Colour | null {
  for (let at = element; at !== null && at.tagName === "SPAN"; at = at.parentElement) {
    for (const [selector, colour] of classColours) {
      if (at.matches(selector)) {
        return colour;
      }
    }
  }
  return null;
}

/** Each character of the code highlight.js marked up as `html`, with its colour. */
function coloured(html: string): { text: string; colours: (Colour | null)[] } {
  const code = document.createElement("code");
  code.innerHTML = html;
  let text = "";
  const colours: (Colour | null)[] = [];
  const walker = document.createTreeWalker(code, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node !== null; node = walker.nextNode()) {
    const value = node.nodeValue ?? "";
    text += value;
    colours.push(...Array.from({ length: value.length }, () => colourOf(node.parentElement)));
  }
  return { text, colours };
}

describe("code highlighting vectors", () => {
  it("reads a colour for every class styles.css colours", () => {
    expect(new Set(classColours.values())).toEqual(new Set(COLOURS));
  });

  it("caps the length at the GPUI client's", () => {
    expect(MAX_HIGHLIGHT_LENGTH).toBe(vectors.maxHighlightLength);
    for (const length of vectors.lengths) {
      const code = length.unit.repeat(length.count);
      expect(highlightable(code, "rust"), JSON.stringify(length)).toBe(length.highlighted);
    }
    expect(highlightable("let x = 1;", null)).toBe(false);
  });

  it("knows every language the GPUI client highlights, and none it does not", async () => {
    // Each name is asked of a highlighter fresh from loading, since loading a grammar
    // registers its aliases, which a session that has not loaded it does not know.
    const known = async (name: string) => {
      vi.resetModules();
      const fresh = await import("./highlighter");
      return fresh.ensureLanguage(name);
    };
    for (const name of vectors.highlighted) {
      expect(await known(name), name).toBe(true);
    }
    for (const name of vectors.plain) {
      expect(await known(name), name).toBe(false);
    }
  });

  it("colours tokens as the GPUI client does", async () => {
    for (const { language, code, tokens } of vectors.cases) {
      expect(await ensureLanguage(language)).toBe(true);
      const { text, colours } = coloured(highlight(code, language) ?? "");
      expect(text).toBe(code);
      for (const [token, colour] of tokens) {
        const start = code.indexOf(token ?? "");
        expect(code.indexOf(token ?? "", start + 1), `${token ?? ""} once`).toBe(-1);
        const found = colours.slice(start, start + (token ?? "").length);
        expect(found, `${language}: ${token ?? ""}`).toEqual(found.map(() => colour));
      }
    }
  });
});
