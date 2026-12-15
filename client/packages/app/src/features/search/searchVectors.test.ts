import { describe, expect, it } from "vitest";
import vectors from "../../../../../../spec/search_vectors.json";
import { mergeResults } from "./merge";
import { positionTime } from "./rounds";

describe("merging deployments' pages as both clients do", () => {
  it.each(vectors.merge)("merges $name", ({ sources, expected }) => {
    expect(mergeResults(sources).map(({ key, message }) => ({ key, id: message.id }))).toEqual(
      expected,
    );
  });

  it.each(vectors.positionTime)("reads $position as $ms", ({ position, ms }) => {
    expect(positionTime(position)).toBe(ms);
  });
});
