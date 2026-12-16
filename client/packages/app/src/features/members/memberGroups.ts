import { shownApartRole, type Role, type User } from "@aspen/protocol";
import { showsConnected } from "@/features/users/presenceStatus";

/** What a group of the member list is headed with. */
export type MemberGroupHeading =
  | { readonly kind: "role"; readonly role: Role }
  | { readonly kind: "online" }
  | { readonly kind: "offline" };

export interface MemberGroup<U> {
  readonly heading: MemberGroupHeading;
  readonly users: U[];
}

/**
 * The member list's groups of `members`, in the order they are shown, none empty: online members
 * holding a role shown apart under the highest such role, highest first, then the other online
 * members, then everyone offline whatever their roles, each group in the order of `nameOf` as
 * `compare` sorts names. `roles` are the community's, lowest first, and `rolesOf` the roles a
 * member holds besides everyone's. `spec/member_group_vectors.json` holds this to the GPUI
 * client's `member_groups`.
 */
export function memberGroups<U extends Pick<User, "id" | "onlineStatus">>(
  members: readonly U[],
  roles: readonly Role[],
  rolesOf: (id: string) => readonly string[] | undefined,
  nameOf: (user: U) => string,
  compare: (a: string, b: string) => number,
): MemberGroup<U>[] {
  const apart = new Map<string, { role: Role; users: U[] }>();
  const online: U[] = [];
  const offline: U[] = [];
  for (const user of members) {
    if (!showsConnected(user.onlineStatus)) {
      offline.push(user);
      continue;
    }
    const role = shownApartRole(roles, rolesOf(user.id));
    if (role === undefined) {
      online.push(user);
    } else {
      const group = apart.get(role.id) ?? { role, users: [] };
      group.users.push(user);
      apart.set(role.id, group);
    }
  }
  const byName = (a: U, b: U): number => compare(nameOf(a), nameOf(b));
  const groups: MemberGroup<U>[] = Array.from(apart.values())
    .sort((a, b) => b.role.position - a.role.position)
    .map(({ role, users }) => ({ heading: { kind: "role", role }, users }));
  groups.push({ heading: { kind: "online" }, users: online });
  groups.push({ heading: { kind: "offline" }, users: offline });
  return groups
    .filter((group) => group.users.length > 0)
    .map(({ heading, users }) => ({ heading, users: users.sort(byName) }));
}
