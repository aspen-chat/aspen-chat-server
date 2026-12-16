import type { Role, UserOnlineStatus } from "@aspen/protocol";
import { describe, expect, it } from "vitest";
import vectors from "../../../../../../spec/member_group_vectors.json";
import { memberGroups } from "./memberGroups";

interface Member {
  readonly id: string;
  readonly name: string;
  readonly onlineStatus: UserOnlineStatus;
  readonly roles: readonly string[];
}

describe("the member list's groups", () => {
  for (const vector of vectors.cases) {
    it(vector.name, () => {
      const roles = vector.roles
        .map((role) => ({ ...role, color: null }) as unknown as Role)
        .sort((a, b) => a.position - b.position);
      const members: Member[] = vector.members.map((member) => ({
        id: member.id,
        name: member.name,
        onlineStatus: member.status as UserOnlineStatus,
        roles: member.roles,
      }));
      const groups = memberGroups(
        members,
        roles,
        (id) => members.find((member) => member.id === id)?.roles,
        (member) => member.name,
        (a, b) => a.localeCompare(b, "en"),
      );
      expect(
        groups.map(({ heading, users }) => ({
          heading: heading.kind === "role" ? `role:${heading.role.id}` : heading.kind,
          members: users.map((user) => user.id),
        })),
      ).toEqual(vector.groups);
    });
  }
});
