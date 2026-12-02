import type { CommunityTab } from "@/features/community-settings/communityTabs";
import type { Messages } from "@/i18n/messages";
import { allowedIf, offeredIf, settingIndex, type Availability } from "./settingEntries";

/** What decides which of a community's settings the reader may use. */
export interface CommunitySettingsContext {
  tabs: ReadonlySet<CommunityTab>;
  /** Holds Manage community: the name, the icon, and where new members start. */
  manage: boolean;
  /** A moderator of the deployment, who may rename and delete any community. */
  moderator: boolean;
  member: boolean;
  owner: boolean;
  /** May set their own nickname here, or has one to see. */
  nickname: boolean;
  manageEmoji: boolean;
  banMembers: boolean;
  manageCalls: boolean;
  /** The deployment has default channels, which one that predates them does not. */
  defaultChannels: boolean;
}

const overview = (m: Messages) => [m.communitySettings.overviewTab];
const members = (m: Messages) => [m.communitySettings.membersTab];
const nowhere = () => [];
const onTab = (tab: CommunityTab) => (c: CommunitySettingsContext) => allowedIf(c.tabs.has(tab));
const joining = (c: CommunitySettingsContext): Availability =>
  !c.defaultChannels ? "unavailable" : allowedIf(c.manage);

/** Everything community settings (`CommunitySettingsModal`) holds that its search finds. */
export const COMMUNITY_SETTINGS = settingIndex<CommunitySettingsContext, CommunityTab>()([
  {
    id: "community.tab.overview",
    label: (m) => m.communitySettings.overviewTab,
    place: nowhere,
    tab: "overview",
  },
  {
    id: "community.name",
    label: (m) => m.communitySettings.nameLabel,
    place: overview,
    tab: "overview",
    availability: (c) => allowedIf(c.manage || c.moderator),
  },
  {
    id: "community.icon",
    label: (m) => m.changeCommunityIcon,
    place: overview,
    tab: "overview",
    availability: (c) => allowedIf(c.manage),
  },
  {
    id: "community.joining",
    label: (m) => m.communitySettings.joiningHeading,
    place: overview,
    tab: "overview",
    availability: joining,
  },
  {
    id: "community.defaultChannel",
    label: (m) => m.communitySettings.defaultChannelLabel,
    hint: (m) => m.communitySettings.defaultChannelHint,
    place: (m) => [m.communitySettings.overviewTab, m.communitySettings.joiningHeading],
    tab: "overview",
    availability: joining,
  },
  {
    id: "community.suppressJoinMessages",
    label: (m) => m.communitySettings.suppressJoinMessages,
    hint: (m) => m.communitySettings.suppressJoinMessagesHint,
    place: (m) => [m.communitySettings.overviewTab, m.communitySettings.joiningHeading],
    tab: "overview",
    availability: joining,
  },
  {
    id: "community.notifications",
    label: (m) => m.notifications.notifyMe,
    hint: (m) => m.notifications.communityHint,
    place: overview,
    tab: "overview",
    availability: (c) => offeredIf(c.member),
  },
  {
    id: "community.nickname",
    label: (m) => m.profile.nickname,
    hint: (m) => m.profile.nicknameHint,
    place: overview,
    tab: "overview",
    availability: (c) => (!c.member ? "unavailable" : allowedIf(c.nickname)),
  },
  {
    id: "community.ownership",
    label: (m) => m.communitySettings.ownerHeading,
    place: overview,
    tab: "overview",
  },
  {
    id: "community.transfer",
    label: (m) => m.communitySettings.transferLabel,
    place: (m) => [m.communitySettings.overviewTab, m.communitySettings.ownerHeading],
    tab: "overview",
    availability: (c) => allowedIf(c.owner),
  },
  {
    id: "community.delete",
    label: (m) => m.communitySettings.deleteHeading,
    hint: (m) => m.communitySettings.deleteHint,
    place: overview,
    tab: "overview",
    availability: (c) => allowedIf(c.owner || c.moderator),
  },
  {
    id: "community.leave",
    label: (m) => m.communitySettings.leave,
    place: overview,
    tab: "overview",
    availability: (c) => offeredIf(c.member && !c.owner),
  },
  {
    id: "community.tab.layout",
    label: (m) => m.channelLayout.tab,
    place: nowhere,
    tab: "layout",
    availability: onTab("layout"),
  },
  {
    id: "community.tab.roles",
    label: (m) => m.communitySettings.rolesTab,
    place: nowhere,
    tab: "roles",
    availability: onTab("roles"),
  },
  {
    id: "community.tab.members",
    label: (m) => m.communitySettings.membersTab,
    place: nowhere,
    tab: "members",
  },
  {
    id: "community.banned",
    label: (m) => m.members.bannedHeading,
    place: members,
    tab: "members",
    availability: (c) => allowedIf(c.banMembers),
  },
  {
    id: "community.voiceMuted",
    label: (m) => m.members.voiceMutedHeading,
    place: members,
    tab: "members",
    availability: (c) => allowedIf(c.manageCalls),
  },
  {
    id: "community.tab.emoji",
    label: (m) => m.communitySettings.emojiTab,
    place: nowhere,
    tab: "emoji",
  },
  {
    id: "community.emoji.add",
    label: (m) => m.emojiPanel.addHeading,
    place: (m) => [m.communitySettings.emojiTab],
    tab: "emoji",
    availability: (c) => allowedIf(c.manageEmoji),
  },
  {
    id: "community.tab.plugins",
    label: (m) => m.plugins.tab,
    place: nowhere,
    tab: "plugins",
    availability: onTab("plugins"),
  },
]);
