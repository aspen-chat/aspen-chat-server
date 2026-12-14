import { describe, expect, it } from "vitest";
import spec from "../../../../../../spec/emoji_completion_vectors.json";
import { emojiLanguageFor } from "./emojiData";
import { searchEmojiNames } from "./emojiNames";
import { emojiQueryAt } from "./useEmojiCompletion";

describe("emojiQueryAt", () => {
  it.each(spec.queryAt)("$name", ({ before, after, found }) => {
    const text = before + after;
    const query = emojiQueryAt(text, before.length);
    expect(
      query === null ? null : { lead: text.slice(0, query.start), query: query.query },
    ).toEqual(found);
  });
});

describe("searchEmojiNames", () => {
  it.each(spec.search.cases)("$name", ({ query, limit, glyphs }) => {
    expect(searchEmojiNames(spec.search.emoji, query, limit).map((e) => e.glyph)).toEqual(glyphs);
  });
});

describe("emojiLanguageFor", () => {
  it.each(spec.language)("$name", ({ choice, platform, language }) => {
    expect(emojiLanguageFor(choice, platform)).toBe(language);
  });
});
