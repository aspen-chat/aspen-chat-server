import { describe, expect, it } from "vitest";
import vectors from "../../../../../../spec/reorder_vectors.json";
import { insertIds, reorderIds, type DropAt } from "./reorder";

const at = (key: string, position: string): DropAt => ({
  key,
  dropPosition: position as DropAt["dropPosition"],
});

describe("reorderIds", () => {
  it.each(vectors.reorder)(
    "moves $moved to $position $key in $ids",
    ({ ids, moved, key, position, order }) => {
      expect(reorderIds(ids, new Set(moved), at(key, position))).toEqual(order);
    },
  );
});

describe("insertIds", () => {
  it.each(vectors.insert)(
    "brings $arriving $position $key in $ids",
    ({ ids, arriving, key, position, order }) => {
      expect(insertIds(ids, arriving, at(key, position))).toEqual(order);
    },
  );
});
