import { describe, expect, it } from "vitest";
// The shared vectors, which the GPUI client's `core::blocked_runs` runs too, so both clients
// collapse the same runs of messages by blocked people.
import vectors from "../../../../../../spec/blocked_run_vectors.json";
import { windowParts } from "@/features/messages/blocked";

describe("windowParts", () => {
  for (const vector of vectors.cases) {
    it(vector.name, () => {
      const blocked = new Set(vector.blocked);
      expect(windowParts(vector.ids, (id) => blocked.has(id))).toEqual(vector.parts);
    });
  }
});
