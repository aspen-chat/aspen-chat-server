import { describe, expect, it } from "vitest";
import spec from "../../../../../../spec/call_length_vectors.json";
import { callLength } from "./callLength";

describe("callLength", () => {
  it.each(spec.vectors)("$name", ({ locale, seconds, text }) => {
    expect(callLength(locale, seconds)).toBe(text);
  });

  it("counts whole seconds, and never fewer than none", () => {
    expect(callLength("en", 125.9)).toBe(callLength("en", 125));
    expect(callLength("en", -3)).toBe(callLength("en", 0));
  });
});
