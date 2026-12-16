// The shared vectors in `spec/blocked_identity_vectors.json`, which the GPUI client's
// `core::identity` runs too, so both clients gather the people blocked across deployments alike.

import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { blockedIdentities, type BlocksAt } from "../src";

const vectors = JSON.parse(
  readFileSync(new URL("../../../../spec/blocked_identity_vectors.json", import.meta.url), "utf8"),
) as {
  cases: { name: string; home: string | null; sources: BlocksAt[]; identities: string[] }[];
};

describe("blocked identity vectors", () => {
  it.each(vectors.cases)("$name", ({ home, sources, identities }) => {
    expect([...blockedIdentities(sources, home)].sort()).toEqual([...identities].sort());
  });
});
