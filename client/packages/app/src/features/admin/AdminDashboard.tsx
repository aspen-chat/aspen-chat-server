import {
  ChartLineUpIcon,
  EnvelopeSimpleIcon,
  FileArrowUpIcon,
  FlagIcon,
  GearSixIcon,
  GlobeIcon,
  ListBulletsIcon,
  HardDrivesIcon,
  IdentificationBadgeIcon,
  PlugIcon,
  QueueIcon,
  ScrollIcon,
  SignInIcon,
  TicketIcon,
  UsersIcon,
  UsersThreeIcon,
  type Icon,
} from "@phosphor-icons/react";
import { Link, Navigate, useNavigate } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { Button } from "react-aria-components";
import { useCallback, useMemo } from "react";
import { planeClass } from "@/features/invites/dialog";
import { useDeploymentPermissions, useIsAdmin, useOpenReports, useSync } from "@/api/hooks";
import { ReportCategoriesSection } from "@/features/admin/ReportCategories";
import { ReportsSection } from "@/features/admin/Reports";
import { MentionBadge } from "@/features/mentions/MentionBadge";
import { DeploymentDocumentsSection } from "@/features/admin/DeploymentDocuments";
import { DeploymentProfileSection } from "@/features/admin/DeploymentProfile";
import { DeploymentSettingsSection } from "@/features/admin/DeploymentSettings";
import { DeploymentRolesSection } from "@/features/admin/DeploymentRoles";
import { FederationSection } from "@/features/admin/Federation";
import { IdentityProvidersSection } from "@/features/admin/IdentityProviders";
import { PluginsSection } from "@/features/admin/Plugins";
import { NewsletterSection } from "@/features/admin/Newsletter";
import { useDeploymentRoles } from "@/features/admin/deploymentRoleRecords";
import { FileTransferLog } from "@/features/admin/FileTransferLog";
import { Jobs } from "@/features/admin/Jobs";
import { ModerationLog } from "@/features/admin/ModerationLog";
import { useAdminRead } from "@/features/admin/useAdminRead";
import { RailPage } from "@/features/layout/RailPage";
import { ADMIN_RAIL } from "@/features/layout/paneSizes";
import { linkButtonClass } from "@/features/auth/styles";
import { CommunityDirectory, UserDirectory } from "@/features/admin/Directories";
import { FleetHealth } from "@/features/admin/FleetHealth";
import { VoiceServersSection } from "@/features/admin/VoiceServers";
import { Growth } from "@/features/admin/Growth";
import { Overview } from "@/features/admin/Overview";
import { ADMIN_TABS, useAdminTabLabel, type AdminTab } from "@/features/admin/adminTabs";
import { RegistrationInvites } from "@/features/admin/RegistrationInvites";
import { useMessages } from "@/i18n/context";
import { format } from "@/i18n/messages";
import { useDocumentTitle } from "@/features/layout/documentTitle";
import { settingAnchor, type SettingId } from "@/features/settings-search/anchor";
import { SettingSearch } from "@/features/settings-search/SettingSearch";
import { useSettingJump } from "@/features/settings-search/useSettingJump";
import {
  ADMIN_SETTINGS,
  type AdminSettingsContext,
} from "@/features/settings-search/adminSettings";

/** Which tabs the caller may open: each needs the deployment permission its content does. */
function useAllowedTabs(): AdminTab[] {
  const permissions = useDeploymentPermissions();
  const view = permissions.has("viewDashboard");
  const directories =
    view ||
    permissions.has("moderateCommunities") ||
    permissions.has("banUsers") ||
    permissions.has("reviewReports") ||
    permissions.has("removeContent");
  const allowed: Record<AdminTab, boolean> = {
    overview: view,
    fleet: view || permissions.has("manageVoiceServers"),
    invites: permissions.has("manageRegistrationInvites"),
    roles: true,
    reports: permissions.has("reviewReports"),
    reportCategories: permissions.has("manageReportCategories"),
    users: directories,
    communities: directories,
    settings: permissions.has("manageDeploymentSettings"),
    newsletter: permissions.has("sendNewsletters"),
    federation: permissions.has("manageFederation"),
    identityProviders: permissions.has("manageIdentityProviders"),
    plugins: view || permissions.has("managePlugins"),
    moderation: view,
    transfers: permissions.has("moderateCommunities"),
    jobs: permissions.has("viewJobs"),
  };
  return ADMIN_TABS.filter((tab) => allowed[tab]);
}

/** The search's entry for each tab, which its rail link carries. */
const TAB_SETTINGS: Record<AdminTab, SettingId> = {
  overview: "admin.tab.overview",
  fleet: "admin.tab.fleet",
  invites: "admin.tab.invites",
  roles: "admin.tab.roles",
  reports: "admin.tab.reports",
  reportCategories: "admin.tab.reportCategories",
  users: "admin.tab.users",
  communities: "admin.tab.communities",
  settings: "admin.tab.settings",
  newsletter: "admin.tab.newsletter",
  federation: "admin.tab.federation",
  identityProviders: "admin.tab.identityProviders",
  plugins: "admin.tab.plugins",
  moderation: "admin.tab.moderation",
  transfers: "admin.tab.transfers",
  jobs: "admin.tab.jobs",
};

const TAB_ICONS: Record<AdminTab, Icon> = {
  overview: ChartLineUpIcon,
  fleet: HardDrivesIcon,
  invites: TicketIcon,
  roles: IdentificationBadgeIcon,
  reports: FlagIcon,
  reportCategories: ListBulletsIcon,
  users: UsersIcon,
  communities: UsersThreeIcon,
  settings: GearSixIcon,
  newsletter: EnvelopeSimpleIcon,
  federation: GlobeIcon,
  identityProviders: SignInIcon,
  plugins: PlugIcon,
  moderation: ScrollIcon,
  transfers: FileArrowUpIcon,
  jobs: QueueIcon,
};

/**
 * The Administration Dashboard, `/admin/{tab}`: a `RailPage` whose rail holds the tabs, beside
 * the one open. The tabs are the deployment's totals and their growth, its voice servers and the
 * health of its servers, registration invites, its roles, the reports people made and the
 * categories they make them in, searchable lists of its users and communities, the name and icon
 * it welcomes people with and its policies, its email newsletter, federation with other
 * deployments, the identity providers people may sign in with, its plugins, the moderation log,
 * the record of file transfers, and a preview of the background jobs. Each shows only to those
 * with the deployment permission it needs; the server refuses everyone else whatever this page
 * shows. `/admin`, or a tab the caller may not open, goes to the first they may.
 */
export function AdminDashboard({ tab }: { tab: string | undefined }) {
  const m = useMessages();
  useDocumentTitle(m.admin.title);
  const admin = useIsAdmin();
  const allowed = useAllowedTabs();
  const label = useAdminTabLabel();
  const openReports = useOpenReports() ?? 0;
  const open = allowed.find((t) => t === tab);
  const first = allowed[0];
  if (admin && open === undefined && first !== undefined) {
    return <Navigate to="/admin/$tab" params={{ tab: first }} replace />;
  }
  return (
    <RailPage
      sizing={ADMIN_RAIL}
      paneLabel={m.layout.adminRail}
      navLabel={m.admin.tabs}
      contentClassName="mx-auto flex max-w-5xl flex-col gap-4 px-4 py-6 md:px-6"
      rail={
        <>
          <h1 className="px-2 text-lg font-semibold">{m.admin.title}</h1>
          {admin && <AdminSettingSearch allowed={allowed} />}
          {admin && (
            <ul className="-mx-1 flex gap-1 overflow-x-auto px-1 md:-my-1 md:min-h-0 md:flex-col md:overflow-y-auto md:py-1">
              {allowed.map((t) => {
                const TabIcon = TAB_ICONS[t];
                return (
                  <li key={t} className="shrink-0">
                    <Link
                      to="/admin/$tab"
                      params={{ tab: t }}
                      aria-current={t === open ? "page" : undefined}
                      ref={t === open ? showOpenTab : undefined}
                      {...settingAnchor(TAB_SETTINGS[t])}
                      className="flex items-center gap-2 rounded-md px-2 py-1.5 text-sm whitespace-nowrap text-ink-muted md:whitespace-normal outline-none hover:bg-surface-hover hover:text-ink focus-visible:ring-2 focus-visible:ring-accent/50 aria-[current=page]:bg-surface-raised aria-[current=page]:font-medium aria-[current=page]:text-accent aria-[current=page]:shadow-sm"
                    >
                      <TabIcon size={18} aria-hidden="true" />
                      {label(t)}
                      {t === "reports" && (
                        <>
                          <MentionBadge
                            count={openReports}
                            title={format(m.admin.reportsWaiting, { count: openReports })}
                            className="ms-auto"
                          />
                          {openReports > 0 && (
                            <span className="sr-only">
                              {format(m.admin.reportsWaiting, { count: openReports })}
                            </span>
                          )}
                        </>
                      )}
                    </Link>
                  </li>
                );
              })}
            </ul>
          )}
        </>
      }
    >
      {!admin ? (
        <p className="text-ink-muted">{m.admin.notAllowed}</p>
      ) : open === undefined ? null : (
        <TabContent tab={open} />
      )}
    </RailPage>
  );
}

/** The dashboard's search, which opens the tab a setting it finds is on. */
function AdminSettingSearch({ allowed }: { allowed: readonly AdminTab[] }) {
  const permissions = useDeploymentPermissions();
  const navigate = useNavigate();
  const context = useMemo(
    (): AdminSettingsContext => ({ tabs: new Set(allowed), permissions }),
    [allowed, permissions],
  );
  const openTab = useCallback(
    (tab: AdminTab) => {
      void navigate({ to: "/admin/$tab", params: { tab } });
    },
    [navigate],
  );
  const jump = useSettingJump<AdminSettingsContext, AdminTab>(openTab);
  return (
    <SettingSearch entries={ADMIN_SETTINGS} context={context} onPick={jump} className="px-1" />
  );
}

/** Keeps the open tab in view where the tabs scroll, as across the top of a phone. */
function showOpenTab(link: HTMLAnchorElement | null) {
  link?.scrollIntoView({ block: "nearest", inline: "nearest" });
}

function TabContent({ tab }: { tab: AdminTab }) {
  const permissions = useDeploymentPermissions();
  const roles = useDeploymentRoles();
  switch (tab) {
    case "overview":
      return <Totals />;
    case "fleet":
      return (
        <>
          {permissions.has("manageVoiceServers") && <VoiceServersSection />}
          {permissions.has("viewDashboard") && <FleetHealth />}
        </>
      );
    case "invites":
      return <Invites view={permissions.has("viewDashboard")} />;
    case "roles":
      return <DeploymentRolesSection read={roles} />;
    case "reports":
      return <ReportsSection />;
    case "reportCategories":
      return <ReportCategoriesSection />;
    case "users":
      return <UserDirectory roles={roles.data} />;
    case "communities":
      return <CommunityDirectory />;
    case "settings":
      return (
        <>
          <DeploymentProfileSection />
          <DeploymentDocumentsSection />
          <DeploymentSettingsSection />
        </>
      );
    case "newsletter":
      return <NewsletterSection />;
    case "federation":
      return <FederationSection />;
    case "identityProviders":
      return <IdentityProvidersSection />;
    case "plugins":
      return <PluginsSection />;
    case "moderation":
      return <ModerationLog />;
    case "transfers":
      return <FileTransferLog />;
    case "jobs":
      return <Jobs />;
  }
}

/** The totals and their growth, which share one read. */
function Totals() {
  const overview = useOverview();
  return (
    <>
      <Overview read={overview} />
      <Growth />
    </>
  );
}

/** Registration invites, whose hint says whether the server requires them when that is known. */
function Invites({ view }: { view: boolean }) {
  return view ? <InvitesWithTotals /> : <RegistrationInvites inviteRequired={undefined} />;
}

function InvitesWithTotals() {
  const overview = useOverview();
  return <RegistrationInvites inviteRequired={overview.data?.registrationInviteRequired} />;
}

function useOverview() {
  const sync = useSync();
  const load = useCallback(() => sync.admin.adminOverview(), [sync]);
  return useAdminRead(load);
}

/** A section of the dashboard, drawn as a plane: a heading, an optional line under it, and its content. */
export function Section({
  id,
  title,
  hint,
  setting,
  children,
}: {
  id: string;
  title: string;
  hint?: string;
  /** The setting it is, which the dashboard's search goes to. */
  setting?: SettingId;
  children: ReactNode;
}) {
  return (
    <section aria-labelledby={id} className={planeClass} {...settingAnchor(setting)}>
      <div>
        <h2 id={id} className="text-lg font-semibold">
          {title}
        </h2>
        {hint !== undefined && <p className="text-sm text-ink-muted">{hint}</p>}
      </div>
      {children}
    </section>
  );
}

/** A read that failed, with a way to try it again. */
export function ReadFailed({ error, onRetry }: { error: string; onRetry: () => void }) {
  const m = useMessages();
  return (
    <p role="alert" className="flex flex-wrap items-center gap-2 text-sm text-danger">
      {format(m.admin.loadFailed, { detail: error })}
      <Button onPress={onRetry} className={linkButtonClass}>
        {m.admin.retry}
      </Button>
    </p>
  );
}
