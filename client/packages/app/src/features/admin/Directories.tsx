import {
  ApiProblemError,
  type AdminCommunityEntry,
  type AdminListQuery,
  type AdminUserEntry,
  type CommunitySort,
  type UserSort,
} from "@aspen/protocol";
import { CheckIcon, PencilSimpleIcon } from "@phosphor-icons/react";
import { Link } from "@tanstack/react-router";
import { useCallback, useState, type ReactNode } from "react";
import {
  Button,
  CheckboxButton,
  CheckboxField,
  Dialog,
  DialogTrigger,
  Popover,
  ToggleButton,
} from "react-aria-components";
import { useDeploymentCan, useMe, useSync, useUser } from "@/api/hooks";
import { rankOf, type DeploymentRoles } from "@/features/admin/deploymentRoleRecords";
import { UserDmList } from "@/features/admin/UserDmList";
import { markClass } from "@/features/layout/choices";
import { useFigures } from "@/features/admin/format";
import { Avatar } from "@/features/communities/Avatar";
import {
  dangerButtonClass,
  secondaryButtonClass,
  toggleChipClass,
} from "@/features/invites/dialog";
import { CommunityBanDialog } from "@/features/admin/CommunityBanDialog";
import { UserBanDialog } from "@/features/admin/UserBanDialog";
import { BulkBanDialog } from "@/features/community-settings/BulkBanDialog";
import { BotBadge } from "@/features/users/BotBadge";
import { ProfilePopover } from "@/features/users/ProfileCard";
import { useMessages } from "@/i18n/context";
import { format } from "@/i18n/messages";
import { Directory } from "@/features/admin/Directory";

/**
 * The deployment's users, searched by username or display name and sortable, or only those
 * banned, with the deployment roles each holds, bots marked, and bans shown. Those who may manage
 * deployment roles change them here, moderators open someone's DMs, holders of Ban users ban
 * and lift bans, and those who may manage the deployment's settings delete a bot whose owner is
 * gone. A name opens the person's profile card, which offers the same beneath it.
 */
export function UserDirectory({ roles }: { roles: DeploymentRoles | undefined }) {
  const m = useMessages();
  const { day } = useFigures();
  const sync = useSync();
  const manage = useDeploymentCan("manageDeploymentRoles");
  const moderator = useDeploymentCan("moderateCommunities");
  const deleteOwnerlessBots = useDeploymentCan("manageDeploymentSettings");
  const banUsers = useDeploymentCan("banUsers");
  const [bannedOnly, setBannedOnly] = useState(false);
  const [version, setVersion] = useState(0);
  const load = useCallback(
    (query: AdminListQuery<UserSort>) => sync.admin.adminUsers({ ...query, banned: bannedOnly }),
    [sync, bannedOnly],
  );
  const reload = useCallback(() => {
    setVersion((n) => n + 1);
  }, []);
  return (
    <Directory<AdminUserEntry, UserSort>
      idThing="user"
      id="admin-users"
      title={m.admin.users}
      searchLabel={m.admin.searchUsers}
      load={load}
      version={version}
      controls={
        <>
          <ToggleButton
            isSelected={bannedOnly}
            onChange={setBannedOnly}
            className={toggleChipClass + " mb-0.5"}
          >
            {m.deployments.bannedOnly}
          </ToggleButton>
          {banUsers && <BulkBanEntry onEnded={reload} />}
        </>
      }
      defaultSort="-createdAt"
      columns={[
        {
          heading: m.admin.name,
          sort: { ascending: "name", descending: "-name", first: "ascending" },
          cell: (user) => (
            <UserCardName
              entry={user}
              actions={
                <div className="flex flex-col gap-2">
                  <span className="text-xs font-semibold text-ink-muted">
                    {m.admin.onThisServer}
                  </span>
                  <UserRoles user={user} roles={roles} manage={manage} />
                  <UserActions user={user} onChanged={reload} bannedOnly={bannedOnly} />
                </div>
              }
            />
          ),
        },
        {
          heading: m.admin.joined,
          sort: { ascending: "createdAt", descending: "-createdAt", first: "descending" },
          cell: (user) => day(user.createdAt),
        },
        {
          heading: m.admin.invite,
          cell: (user) => <code className="font-mono text-xs">{user.registeredWith ?? ""}</code>,
        },
        {
          heading: m.admin.rolesColumn,
          cell: (user) => <UserRoles user={user} roles={roles} manage={manage} />,
        },
        ...(moderator || deleteOwnerlessBots || banUsers || bannedOnly
          ? [
              {
                heading: m.admin.actions,
                cell: (user: AdminUserEntry) => (
                  <UserActions user={user} onChanged={reload} bannedOnly={bannedOnly} />
                ),
              },
            ]
          : []),
      ]}
    />
  );
}

/**
 * Opens a bulk ban from the server of accounts picked by when they were made, for holders of
 * Ban users; the directory is read again once it ends.
 */
function BulkBanEntry({ onEnded }: { onEnded: () => void }) {
  const m = useMessages();
  const mayDelete = useDeploymentCan("removeContent");
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button
        className={secondaryButtonClass + " mb-0.5"}
        onPress={() => {
          setOpen(true);
        }}
      >
        {m.bulkBan.open}
      </Button>
      <BulkBanDialog
        communityId={null}
        mayDelete={mayDelete}
        isOpen={open}
        onOpenChange={setOpen}
        onEnded={onEnded}
      />
    </>
  );
}

/**
 * What the caller may do to a user across the deployment: open their DMs, ban them or lift
 * their ban, and delete a bot whose owner is gone, each for those who may.
 */
function UserActions({
  user,
  onChanged,
  bannedOnly,
}: {
  user: AdminUserEntry;
  onChanged: () => void;
  bannedOnly: boolean;
}) {
  const me = useMe();
  const moderator = useDeploymentCan("moderateCommunities");
  const deleteOwnerlessBots = useDeploymentCan("manageDeploymentSettings");
  const banUsers = useDeploymentCan("banUsers");
  if (!(moderator || deleteOwnerlessBots || banUsers || bannedOnly)) {
    return null;
  }
  return (
    <span className="flex flex-wrap items-center gap-2">
      {moderator && <UserDms user={user} />}
      {((banUsers && user.id !== me?.id) || user.ban != null) && (
        <UserBanControl user={user} mayBan={banUsers} onChanged={onChanged} />
      )}
      {deleteOwnerlessBots && user.bot && user.botOwner == null && (
        <DeleteOwnerlessBot user={user} />
      )}
    </span>
  );
}

/**
 * A user's picture and name in the directory, which opens their profile card, with `actions`
 * beneath it, once their profile is read.
 */
function UserCardName({ entry, actions }: { entry: AdminUserEntry; actions: ReactNode }) {
  const m = useMessages();
  const user = useUser(entry.id);
  const name = entry.displayName ?? entry.name;
  const shown = (
    <span className="flex items-center gap-2">
      <Avatar name={name} iconId={entry.icon} size="sm" />
      <span className="min-w-0">
        <span className="flex items-center gap-1.5">
          <span className="truncate font-medium">{name}</span>
          {entry.bot && <BotBadge />}
        </span>
        <span className="block truncate text-xs text-ink-muted">
          {entry.homeDomain == null ? entry.name : `${entry.name}@${entry.homeDomain}`}
        </span>
      </span>
    </span>
  );
  if (user === undefined) {
    return shown;
  }
  return (
    <ProfilePopover user={user} extra={actions}>
      <Button
        aria-label={format(m.admin.openCard, { name })}
        className="rounded-md text-start outline-none hover:underline focus-visible:ring-2 focus-visible:ring-accent/50"
      >
        {shown}
      </Button>
    </ProfilePopover>
  );
}

/**
 * Whether someone is banned from the server, and for a holder of Ban users the way to ban
 * them, through `UserBanDialog`, or to lift the ban.
 */
function UserBanControl({
  user,
  mayBan,
  onChanged,
}: {
  user: AdminUserEntry;
  mayBan: boolean;
  onChanged: () => void;
}) {
  const m = useMessages();
  const sync = useSync();
  const { day } = useFigures();
  const [open, setOpen] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const name = user.displayName ?? user.name;
  const ban = user.ban;
  return (
    <span className="flex flex-col gap-1">
      {ban != null && (
        <span className="text-xs text-danger">
          {ban.until == null
            ? m.deployments.banned
            : format(m.deployments.bannedUntil, { when: day(ban.until) })}
        </span>
      )}
      {mayBan &&
        (ban != null ? (
          <Button
            isDisabled={pending}
            aria-label={format(m.deployments.liftBanLabel, { name })}
            onPress={() => {
              setPending(true);
              setError(null);
              sync.admin.liftUserBan(user.id).then(
                () => {
                  setPending(false);
                  onChanged();
                },
                (e: unknown) => {
                  setError(e instanceof ApiProblemError ? e.message : String(e));
                  setPending(false);
                },
              );
            }}
            className={secondaryButtonClass + " self-start py-0.5 text-xs"}
          >
            {m.deployments.liftBan}
          </Button>
        ) : (
          <>
            <Button
              aria-label={format(m.deployments.banLabel, { name })}
              onPress={() => {
                setOpen(true);
              }}
              className={secondaryButtonClass + " self-start py-0.5 text-xs text-danger"}
            >
              {m.members.ban}
            </Button>
            <UserBanDialog
              userId={user.id}
              name={name}
              bot={user.bot}
              isOpen={open}
              onOpenChange={setOpen}
              onBanned={onChanged}
            />
          </>
        ))}
      {error !== null && (
        <span role="alert" className="text-xs text-danger">
          {error}
        </span>
      )}
    </span>
  );
}

/** Deletes a bot whose owner deleted their account, after a confirming second press. */
function DeleteOwnerlessBot({ user }: { user: AdminUserEntry }) {
  const m = useMessages();
  const sync = useSync();
  const [confirming, setConfirming] = useState(false);
  const [state, setState] = useState<"idle" | "pending" | "deleted">("idle");
  const [error, setError] = useState<string | null>(null);
  if (state === "deleted") {
    return <span className="text-xs text-ink-muted">{m.bots.deleted}</span>;
  }
  return (
    <span className="flex flex-col gap-1">
      <span className="text-xs text-ink-muted">{m.bots.ownerGone}</span>
      <Button
        onPress={() => {
          if (!confirming) {
            setConfirming(true);
            return;
          }
          if (state === "pending") {
            return;
          }
          setState("pending");
          setError(null);
          sync.deleteBot(user.id).then(
            () => {
              setState("deleted");
            },
            (e: unknown) => {
              setError(e instanceof ApiProblemError ? e.message : String(e));
              setState("idle");
            },
          );
        }}
        className={
          (confirming ? dangerButtonClass : secondaryButtonClass + " text-danger") + " self-start"
        }
      >
        {confirming
          ? format(m.bots.deleteNamed, { name: user.displayName ?? user.name })
          : m.bots.delete}
      </Button>
      {error !== null && (
        <span role="alert" className="text-xs text-danger">
          {error}
        </span>
      )}
    </span>
  );
}

/**
 * The deployment roles someone holds, and, for those who may manage deployment roles, a picker
 * of the roles below the caller's highest to give or take, giving only those whose permissions
 * the caller holds.
 */
function UserRoles({
  user,
  roles,
  manage,
}: {
  user: AdminUserEntry;
  roles: DeploymentRoles | undefined;
  manage: boolean;
}) {
  const m = useMessages();
  const sync = useSync();
  const [held, setHeld] = useState<readonly string[]>(user.roles);
  const [error, setError] = useState<string | null>(null);
  const all = roles?.roles ?? [];
  const rank = roles === undefined ? 0 : rankOf(roles);
  // Giving a role takes holding every permission it allows; taking it away, rank alone.
  const mayGive = new Set(roles?.mine.permissions ?? []);
  const theirRank = Math.max(0, ...all.filter((r) => held.includes(r.id)).map((r) => r.position));
  const me = useMe();
  // Anyone may change their own roles below their highest; others must rank below them.
  const mayChange = manage && (me?.id === user.id || theirRank < rank);
  const name = user.displayName ?? user.name;
  const label = format(m.admin.deploymentRoleOf, { name });
  return (
    <span className="flex flex-wrap items-center gap-1">
      {all
        .filter((r) => held.includes(r.id))
        .reverse()
        .map((r) => (
          <span key={r.id} className="rounded-full border border-line px-2 py-0.5 text-xs">
            {r.name}
          </span>
        ))}
      {mayChange && (
        <DialogTrigger>
          <Button aria-label={label} className={secondaryButtonClass + " py-0.5 text-xs"}>
            <PencilSimpleIcon size={12} aria-hidden="true" />
          </Button>
          <Popover
            placement="bottom end"
            className="w-64 rounded-md border border-line bg-surface-raised p-2 shadow-lg"
          >
            <Dialog aria-label={label} className="flex flex-col gap-1 outline-none">
              {[...all].reverse().map((role) => (
                <CheckboxField
                  key={role.id}
                  isSelected={held.includes(role.id)}
                  isDisabled={
                    role.position >= rank ||
                    (!held.includes(role.id) && !role.permissions.every((p) => mayGive.has(p)))
                  }
                  onChange={(selected) => {
                    setError(null);
                    sync.admin.setUserDeploymentRole(user.id, role.id, selected).then(
                      () => {
                        setHeld((now) =>
                          selected ? [...now, role.id] : now.filter((id) => id !== role.id),
                        );
                      },
                      (e: unknown) => {
                        setError(e instanceof ApiProblemError ? e.message : String(e));
                      },
                    );
                  }}
                >
                  <CheckboxButton className="group flex items-center gap-2 rounded px-2 py-1 text-sm outline-none hover:bg-surface-hover disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-accent/50">
                    <span className={markClass + " mt-0"}>
                      <CheckIcon
                        size={12}
                        weight="bold"
                        aria-hidden="true"
                        className="hidden group-selected:block"
                      />
                    </span>
                    <span className="truncate">{role.name}</span>
                  </CheckboxButton>
                </CheckboxField>
              ))}
              {error !== null && (
                <p role="alert" className="text-xs text-danger">
                  {error}
                </p>
              )}
            </Dialog>
          </Popover>
        </DialogTrigger>
      )}
    </span>
  );
}

/**
 * For a moderator: someone's DMs, each a link to read it, which the server logs. They are read
 * when the list is opened, and again each time it is.
 */
function UserDms({ user }: { user: AdminUserEntry }) {
  const m = useMessages();
  const sync = useSync();
  const load = useCallback((cursor?: string) => sync.userDms(user.id, cursor), [sync, user.id]);
  const name = user.displayName ?? user.name;
  return (
    <DialogTrigger>
      <Button className={secondaryButtonClass + " py-0.5 text-xs"}>{m.admin.userDms}</Button>
      <Popover
        placement="bottom end"
        className="max-h-80 w-72 overflow-y-auto rounded-md border border-line bg-surface-raised p-2 shadow-lg"
      >
        <Dialog
          aria-label={format(m.admin.userDmsHeading, { name })}
          className="flex flex-col gap-1 outline-none"
        >
          <h3 className="px-1 text-sm font-semibold">{format(m.admin.userDmsHeading, { name })}</h3>
          <p className="px-1 text-xs text-ink-muted">{m.admin.userDmsHint}</p>
          <UserDmList load={load} />
        </Dialog>
      </Popover>
    </DialogTrigger>
  );
}

/**
 * The deployment's communities, searched by name and sortable. A moderator opens any of them,
 * or bans one: deleting it, hiding or erasing what it holds, and banning its members.
 */
export function CommunityDirectory() {
  const m = useMessages();
  const { count, day } = useFigures();
  const sync = useSync();
  const moderator = useDeploymentCan("moderateCommunities");
  const [version, setVersion] = useState(0);
  const load = useCallback(
    (query: AdminListQuery<CommunitySort>) => sync.admin.adminCommunities(query),
    [sync],
  );
  const reload = useCallback(() => {
    setVersion((n) => n + 1);
  }, []);
  return (
    <Directory<AdminCommunityEntry, CommunitySort>
      idThing="community"
      id="admin-communities"
      title={m.admin.communities}
      searchLabel={m.admin.searchCommunities}
      load={load}
      version={version}
      defaultSort="-createdAt"
      columns={[
        {
          heading: m.admin.name,
          sort: { ascending: "name", descending: "-name", first: "ascending" },
          cell: (community) => (
            <span className="flex items-center gap-2">
              <Avatar name={community.name} iconId={community.icon} size="sm" />
              <span className="truncate font-medium">{community.name}</span>
            </span>
          ),
        },
        {
          heading: m.admin.members,
          numeric: true,
          sort: { ascending: "members", descending: "-members", first: "descending" },
          cell: (community) => count(community.members),
        },
        {
          heading: m.admin.created,
          sort: { ascending: "createdAt", descending: "-createdAt", first: "descending" },
          cell: (community) => day(community.createdAt),
        },
        ...(moderator
          ? [
              {
                heading: m.admin.actions,
                cell: (community: AdminCommunityEntry) => (
                  <span className="flex flex-wrap items-center gap-2">
                    <Link
                      to="/communities/$communityId"
                      params={{ communityId: community.id }}
                      aria-label={format(m.admin.openCommunityLabel, {
                        community: community.name,
                      })}
                      className={secondaryButtonClass + " inline-block py-0.5 text-xs"}
                    >
                      {m.admin.openCommunity}
                    </Link>
                    <CommunityBanControl community={community} onBanned={reload} />
                  </span>
                ),
              },
            ]
          : []),
      ]}
    />
  );
}

/** The Ban button of a community's row, which opens `CommunityBanDialog`. */
function CommunityBanControl({
  community,
  onBanned,
}: {
  community: AdminCommunityEntry;
  onBanned: () => void;
}) {
  const m = useMessages();
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button
        aria-label={format(m.admin.banCommunityLabel, { community: community.name })}
        onPress={() => {
          setOpen(true);
        }}
        className={secondaryButtonClass + " py-0.5 text-xs text-danger"}
      >
        {m.admin.banCommunity}
      </Button>
      {open && (
        <CommunityBanDialog
          community={community}
          isOpen={open}
          onOpenChange={setOpen}
          onBanned={onBanned}
        />
      )}
    </>
  );
}
