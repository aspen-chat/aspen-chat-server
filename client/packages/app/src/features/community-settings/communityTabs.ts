import type { CommunityPermissions, Permission } from "@aspen/protocol";

/** Community settings' tabs, in their order. */
export const COMMUNITY_TABS = [
  "overview",
  "layout",
  "roles",
  "members",
  "emoji",
  "plugins",
] as const;
export type CommunityTab = (typeof COMMUNITY_TABS)[number];

/**
 * Which tabs `access` opens: the arrangement for holders of Manage channels or Manage
 * categories, roles for those who may manage or assign them, plugins for holders of Manage
 * plugins, and the rest for every member.
 */
export function communityTabsFor(access: CommunityPermissions | null): ReadonlySet<CommunityTab> {
  const has = (permission: Permission) => access?.has(permission) ?? false;
  const allowed: Record<CommunityTab, boolean> = {
    overview: true,
    layout: has("manageChannels") || has("manageCategories"),
    roles: has("manageRoles") || has("assignRoles"),
    members: true,
    emoji: true,
    plugins: has("managePlugins"),
  };
  return new Set(COMMUNITY_TABS.filter((tab) => allowed[tab]));
}
