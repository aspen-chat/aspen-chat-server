// The shared vectors in `spec/stereo_answer_vectors.json`, which the call engine's
// `voice_client::answer::stereo_answer` runs too, so either answers a share's sound in stereo
// alike.

import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { stereoAnswer } from "../src/stereoAnswer";

const vectors = JSON.parse(
  readFileSync(new URL("../../../../spec/stereo_answer_vectors.json", import.meta.url), "utf8"),
) as {
  cases: {
    name: string;
    answer: string;
    shareSound: string[];
    /** For each section by its `a=mid`, each payload type's format parameters after. */
    opusFmtp: Record<string, Record<string, string | null>>;
  }[];
};

/** Each section's `a=mid` and the format parameters of each payload type its `m=` line names. */
function formatParameters(sdp: string): Record<string, Record<string, string | null>> {
  const sections: [string, ...string[]][] = [];
  for (const line of sdp.split("\r\n")) {
    if (line.startsWith("m=")) {
      sections.push([line]);
    } else if (line !== "") {
      sections.at(-1)?.push(line);
    }
  }
  const read: Record<string, Record<string, string | null>> = {};
  for (const [mLine, ...attributes] of sections) {
    const mid = attributes.find((line) => line.startsWith("a=mid:"))?.slice("a=mid:".length);
    if (mid === undefined) {
      throw new Error(`a section without a mid: ${mLine}`);
    }
    const formats: Record<string, string | null> = {};
    for (const payloadType of mLine.split(" ").slice(3)) {
      const fmtp = attributes.find((line) => line.startsWith(`a=fmtp:${payloadType} `));
      formats[payloadType] = fmtp?.slice(`a=fmtp:${payloadType} `.length) ?? null;
    }
    read[mid] = formats;
  }
  return read;
}

/** The answer's lines but its `a=fmtp` lines. */
function otherLines(sdp: string): string[] {
  return sdp.split("\r\n").filter((line) => !line.startsWith("a=fmtp:"));
}

describe("stereo answer vectors", () => {
  it("has cases", () => {
    expect(vectors.cases.length).toBeGreaterThan(0);
  });

  it.each(vectors.cases)("$name", ({ answer, shareSound, opusFmtp }) => {
    const answered = stereoAnswer(answer, shareSound);
    expect(formatParameters(answered)).toEqual(opusFmtp);
    expect(otherLines(answered)).toEqual(otherLines(answer));
  });
});
