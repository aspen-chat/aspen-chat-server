import { afterEach, describe, expect, it, vi } from "vitest";
import vectors from "../../../../../spec/age_gate_vectors.json";
import {
  ageGateAfter,
  NOT_OVER_18_KEY,
  NOT_OVER_18_MS,
  OVER_18_KEY,
  storeAgeAnswer,
  type AgeSignal,
} from "./ageGate";

/**
 * Starts from storage holding `stored`, or from storage that refuses to keep or read anything,
 * as a browser that allows no web storage does.
 */
function start(stored: Record<string, string>, refuses: boolean | undefined) {
  window.localStorage.clear();
  for (const [key, value] of Object.entries(stored)) {
    window.localStorage.setItem(key, value);
  }
  if (refuses === true) {
    const refuse = () => {
      throw new DOMException("refused", "SecurityError");
    };
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(refuse);
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(refuse);
    vi.spyOn(Storage.prototype, "removeItem").mockImplementation(refuse);
  }
}

/** What storage holds of the age question's keys; nothing for storage that refuses. */
function kept(refuses: boolean | undefined): Record<string, string> {
  vi.restoreAllMocks();
  if (refuses === true) {
    return {};
  }
  const held: Record<string, string> = {};
  for (const key of [OVER_18_KEY, NOT_OVER_18_KEY]) {
    const value = window.localStorage.getItem(key);
    if (value !== null) {
      held[key] = value;
    }
  }
  return held;
}

describe("the age gate", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    window.localStorage.clear();
  });

  it("keeps the answer where the GPUI client keeps it", () => {
    expect(OVER_18_KEY).toBe(vectors.over18Key);
    expect(NOT_OVER_18_KEY).toBe(vectors.notOver18Key);
    expect(NOT_OVER_18_MS).toBe(vectors.notOver18Ms);
  });

  it.each(vectors.gate)("decides as the vectors say: $name", (vector) => {
    start(vector.stored, vector.storageRefuses);
    expect(ageGateAfter(vector.signal as AgeSignal, new Date(vectors.now))).toBe(vector.gate);
    expect(kept(vector.storageRefuses)).toEqual(vector.kept);
  });

  it.each(vectors.answers)("keeps answers as the vectors say: $name", (vector) => {
    start(vector.stored, vector.storageRefuses);
    storeAgeAnswer(vector.over18, new Date(vectors.now));
    expect(kept(vector.storageRefuses)).toEqual(vector.kept);
  });
});
