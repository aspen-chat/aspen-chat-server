// The shared vectors in `spec/protocol_vectors.json`, which the GPUI client's `core::protocol` runs
// too, so both clients speak the same range and judge a deployment's alike.

import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { CLIENT_PROTOCOL, commonVersion, supports, type Protocol } from "../src";

const vectors = JSON.parse(
  readFileSync(new URL("../../../../spec/protocol_vectors.json", import.meta.url), "utf8"),
) as {
  client: Protocol;
  commonVersion: { a: Protocol; b: Protocol; common: number | null }[];
  supports: { protocol: Protocol; capability: string; supported: boolean }[];
};

describe("protocol vectors", () => {
  it("speaks the range the vectors name", () => {
    expect({ version: CLIENT_PROTOCOL.version, minimum: CLIENT_PROTOCOL.minimum }).toEqual(
      vectors.client,
    );
  });

  it.each(vectors.commonVersion)("speaks $common between $a and $b", ({ a, b, common }) => {
    expect(commonVersion(a, b)).toBe(common);
  });

  it.each(vectors.supports)(
    "finds $capability: $supported",
    ({ protocol, capability, supported }) => {
      expect(supports(protocol, capability)).toBe(supported);
    },
  );
});
