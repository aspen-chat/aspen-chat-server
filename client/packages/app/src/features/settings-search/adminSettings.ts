import type { DeploymentPermission } from "@aspen/protocol";
import { adminTabLabel, type AdminTab } from "@/features/admin/adminTabs";
import type { Messages } from "@/i18n/messages";
import { allowedIf, settingIndex, type SettingEntry } from "./settingEntries";

/** What decides which of the dashboard's settings the reader may use. */
export interface AdminSettingsContext {
  tabs: ReadonlySet<AdminTab>;
  permissions: ReadonlySet<DeploymentPermission>;
}

type AdminEntry = SettingEntry<AdminSettingsContext, AdminTab>;

const onTab = (tab: AdminTab) => (c: AdminSettingsContext) => allowedIf(c.tabs.has(tab));
const needs = (permission: DeploymentPermission) => (c: AdminSettingsContext) =>
  allowedIf(c.permissions.has(permission));
const nowhere = () => [];

/** A tab of the dashboard, which its rail link stands for. */
function tab<const Id extends string>(id: Id, of: AdminTab) {
  return {
    id,
    label: (m: Messages) => adminTabLabel(m, of),
    place: nowhere,
    tab: of,
    availability: onTab(of),
  } satisfies AdminEntry;
}

const settingsTab = (m: Messages) => [adminTabLabel(m, "settings")];
const policies = (m: Messages) => [adminTabLabel(m, "settings"), m.admin.policiesTitle];
const email = (m: Messages) => [
  adminTabLabel(m, "settings"),
  m.admin.policiesTitle,
  m.admin.emailHeading,
];
const mana = (m: Messages) => [
  adminTabLabel(m, "settings"),
  m.admin.policiesTitle,
  m.admin.manaHeading,
];
const streams = (m: Messages) => [
  adminTabLabel(m, "settings"),
  m.admin.policiesTitle,
  m.admin.streamsHeading,
];
const onSettings = onTab("settings");

/** Everything the Administration Dashboard holds that its search finds, in the rail's order. */
export const ADMIN_SETTINGS = settingIndex<AdminSettingsContext, AdminTab>()([
  tab("admin.tab.overview", "overview"),
  {
    id: "admin.growth",
    label: (m) => m.admin.growth,
    place: (m) => [adminTabLabel(m, "overview")],
    tab: "overview",
    availability: onTab("overview"),
  },
  tab("admin.tab.fleet", "fleet"),
  {
    id: "admin.voiceServers",
    label: (m) => m.admin.voiceServers,
    place: (m) => [adminTabLabel(m, "fleet")],
    tab: "fleet",
    availability: needs("manageVoiceServers"),
  },
  {
    id: "admin.fleetHealth",
    label: (m) => m.admin.fleet,
    hint: (m) => m.admin.fleetUpdated,
    place: (m) => [adminTabLabel(m, "fleet")],
    tab: "fleet",
    availability: needs("viewDashboard"),
  },
  tab("admin.tab.invites", "invites"),
  tab("admin.tab.roles", "roles"),
  tab("admin.tab.reports", "reports"),
  tab("admin.tab.reportCategories", "reportCategories"),
  tab("admin.tab.users", "users"),
  tab("admin.tab.communities", "communities"),
  tab("admin.tab.settings", "settings"),
  {
    id: "admin.profile",
    label: (m) => m.admin.profileTitle,
    hint: (m) => m.admin.profileHint,
    place: settingsTab,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.profile.displayName",
    label: (m) => m.admin.displayName,
    place: (m) => [adminTabLabel(m, "settings"), m.admin.profileTitle],
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.profile.icon",
    label: (m) => m.admin.deploymentIcon,
    place: (m) => [adminTabLabel(m, "settings"), m.admin.profileTitle],
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.documents",
    label: (m) => m.admin.documentsTitle,
    hint: (m) => m.admin.documentsHint,
    place: settingsTab,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies",
    label: (m) => m.admin.policiesTitle,
    hint: (m) => m.admin.policiesHint,
    place: settingsTab,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.registrationInviteRequired",
    label: (m) => m.admin.registrationInviteRequired,
    hint: (m) => m.admin.registrationInviteRequiredHint,
    place: policies,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.requireTwoFactor",
    label: (m) => m.admin.requireTwoFactor,
    hint: (m) => m.admin.requireTwoFactorHint,
    place: policies,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.botsEnabled",
    label: (m) => m.admin.botsEnabled,
    hint: (m) => m.admin.botsEnabledHint,
    place: policies,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.fileTransfers",
    label: (m) => m.admin.fileTransfersAllowed,
    hint: (m) => m.admin.fileTransfersAllowedHint,
    place: policies,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.emailRequired",
    label: (m) => m.admin.emailRequired,
    hint: (m) => m.admin.emailRequiredHint,
    place: email,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.emailVerificationRequired",
    label: (m) => m.admin.emailVerificationRequired,
    hint: (m) => m.admin.emailVerificationRequiredHint,
    place: email,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.newsletterEnabled",
    label: (m) => m.admin.newsletterEnabled,
    hint: (m) => m.admin.newsletterEnabledHint,
    place: email,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.botsMaxPerUser",
    label: (m) => m.admin.botsMaxPerUser,
    place: policies,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.largeCommunityMembers",
    label: (m) => m.admin.largeCommunityMembers,
    hint: (m) => m.admin.largeCommunityMembersHint,
    place: policies,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.customEmojiLimit",
    label: (m) => m.admin.customEmojiLimit,
    place: policies,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.uploadQuotaGib",
    label: (m) => m.admin.uploadQuotaGib,
    hint: (m) => m.admin.uploadQuotaGibHint,
    place: policies,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.evidenceRetentionDays",
    label: (m) => m.admin.evidenceRetentionDays,
    hint: (m) => m.admin.evidenceRetentionDaysHint,
    place: policies,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.mana",
    label: (m) => m.admin.manaHeading,
    hint: (m) => m.admin.manaHint,
    place: policies,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.manaMaxRecharge",
    label: (m) => m.admin.manaMaxRecharge,
    hint: (m) => m.admin.manaMaxRechargeHint,
    place: mana,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.manaMax",
    label: (m) => m.admin.manaMax,
    hint: (m) => m.admin.manaMaxHint,
    place: mana,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.manaAttachmentCost",
    label: (m) => m.admin.manaAttachmentCost,
    hint: (m) => m.admin.manaAttachmentCostHint,
    place: mana,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.streams",
    label: (m) => m.admin.streamsHeading,
    hint: (m) => m.admin.streamsHint,
    place: policies,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.eventStreamMib",
    label: (m) => m.admin.eventStreamMib,
    place: streams,
    tab: "settings",
    availability: onSettings,
  },
  {
    id: "admin.policies.voiceReportStreamMib",
    label: (m) => m.admin.voiceReportStreamMib,
    place: streams,
    tab: "settings",
    availability: onSettings,
  },
  tab("admin.tab.newsletter", "newsletter"),
  tab("admin.tab.federation", "federation"),
  {
    id: "admin.federation.gates",
    label: (m) => m.federation.gates,
    hint: (m) => m.federation.gatesHint,
    place: (m) => [adminTabLabel(m, "federation")],
    tab: "federation",
    availability: onTab("federation"),
  },
  {
    id: "admin.federation.add",
    label: (m) => m.federation.add,
    place: (m) => [adminTabLabel(m, "federation")],
    tab: "federation",
    availability: onTab("federation"),
  },
  tab("admin.tab.identityProviders", "identityProviders"),
  tab("admin.tab.plugins", "plugins"),
  tab("admin.tab.moderation", "moderation"),
  tab("admin.tab.transfers", "transfers"),
  tab("admin.tab.jobs", "jobs"),
]);
