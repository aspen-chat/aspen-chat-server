// The shared vectors in `spec/send_refusal_vectors.json`, which the call engine's
// `voice_client::call::refused_sources` runs too, so a refused `send` stops the same sources in
// either.

import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import type { MediaSource } from "../src/generated/voiceSignal";
import { refusedSources } from "../src/voice";

const vectors = JSON.parse(
  readFileSync(new URL("../../../../spec/send_refusal_vectors.json", import.meta.url), "utf8"),
) as {
  cases: {
    name: string;
    asked: { source: MediaSource; live: boolean }[];
    /** Left out where the vector stands for a voice server that predates it. */
    source?: MediaSource | null;
    stopped: MediaSource[];
  }[];
};

describe("send refusal vectors", () => {
  it("has cases", () => {
    expect(vectors.cases.length).toBeGreaterThan(0);
  });

  it.each(vectors.cases)("$name", ({ asked, source, stopped }) => {
    expect(refusedSources(asked, source ?? null)).toEqual(stopped);
  });
});
