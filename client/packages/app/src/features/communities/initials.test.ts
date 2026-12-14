import { describe, expect, it } from "vitest";
import vectors from "../../../../../../spec/initials_vectors.json";
import { initials } from "./initials";

describe("initials", () => {
  it.each(vectors.cases)("reads $name as $initials", ({ name, initials: expected }) => {
    expect(initials(name)).toBe(expected);
  });
});
