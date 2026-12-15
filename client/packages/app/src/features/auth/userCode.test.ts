import { describe, expect, it } from "vitest";
import vectors from "../../../../../../spec/user_code_vectors.json";
import { normalizeUserCode } from "./userCode";

describe("normalizeUserCode", () => {
  it.each(vectors.cases)("reads $typed as $code", ({ typed, code }) => {
    expect(normalizeUserCode(typed)).toBe(code);
  });
});
