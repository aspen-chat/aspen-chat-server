import { describe, expect, it } from "vitest";
import spec from "../../../../../../spec/typing_sentence_vectors.json";
import { typingSentence } from "./typingSentence";

describe("typingSentence", () => {
  it.each(spec.vectors)("$name", ({ locale, template, count, parts }) => {
    expect(typingSentence(template, locale, count)).toEqual(parts);
  });
});
