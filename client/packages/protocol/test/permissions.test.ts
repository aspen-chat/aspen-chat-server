import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  ALL_PERMISSIONS,
  explain,
  resolveCommunity,
  type OverrideGrant,
  type Permission,
} from "../src";
import type { Role } from "../src/generated/events";

interface Case {
  name: string;
  roles: { id: string; position: number; permissions: Permission[]; everyone: boolean }[];
  owner: boolean;
  moderator: boolean;
  holds: string[] | null;
  categoryOverrides: OverrideGrant[];
  channelOverrides: OverrideGrant[];
  community: Permission[];
  channel: Permission[];
  rank: number;
}

// The same cases the server's resolver runs, so the two agree.
const vectors = JSON.parse(
  readFileSync(new URL("../../../../spec/permission_vectors.json", import.meta.url), "utf8"),
) as { cases: Case[] };

/** A set as the server lists it: in the fixed order of every permission. */
function listed(set: ReadonlySet<Permission>): Permission[] {
  return ALL_PERMISSIONS.filter((p) => set.has(p));
}

describe("the shared permission vectors", () => {
  it("has cases", () => {
    expect(vectors.cases.length).toBeGreaterThan(0);
  });
  for (const c of vectors.cases) {
    it(c.name, () => {
      const roles: Role[] = c.roles.map((r) => ({
        ...r,
        community: "c",
        name: r.id,
        bot: null,
        hue: null,
      }));
      const access = resolveCommunity(roles, c.holds, c.owner, c.moderator);
      expect(listed(access.held)).toEqual(c.community);
      expect(listed(access.inChannel(c.categoryOverrides, c.channelOverrides))).toEqual(c.channel);
      expect(access.rank).toBe(c.rank);
      // The explanation reaches the same decision for every permission.
      const explained = ALL_PERMISSIONS.filter(
        (p) => explain(access, p, c.categoryOverrides, c.channelOverrides).allowed,
      );
      expect(explained).toEqual(c.channel);
    });
  }
});

describe("explain", () => {
  const everyone: Role = {
    id: "everyone",
    community: "c",
    name: "everyone",
    position: 0,
    permissions: ["viewChannel"],
    everyone: true,
    bot: null,
    hue: null,
  };
  const staff: Role = {
    id: "staff",
    community: "c",
    name: "staff",
    position: 1,
    permissions: ["viewAllChannels"],
    everyone: false,
    bot: null,
    hue: null,
  };
  const hidden: OverrideGrant[] = [{ role: "everyone", allow: [], deny: ["viewChannel"] }];

  it("names the roles giving View all channels where the overrides hide the channel", () => {
    const access = resolveCommunity([everyone, staff], ["staff"], false);
    expect(explain(access, "viewChannel", [], hidden)).toEqual({
      allowed: true,
      reason: { kind: "viewAllChannels", roles: ["staff"] },
    });
  });

  it("names what decides it where nothing hides the channel", () => {
    const access = resolveCommunity([everyone, staff], ["staff"], false);
    expect(explain(access, "viewChannel", [], []).reason).toEqual({
      kind: "roles",
      roles: ["everyone"],
    });
  });

  it("names the member's own roles before moderating the deployment", () => {
    const access = resolveCommunity([everyone, staff], ["staff"], false, true);
    expect(explain(access, "viewChannel", hidden, []).reason.kind).toBe("viewAllChannels");
  });
});
