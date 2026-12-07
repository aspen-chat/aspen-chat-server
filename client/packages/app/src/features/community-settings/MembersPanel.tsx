import type { Role, User } from "@aspen/protocol";
import { CaretDownIcon, CheckIcon, CrownSimpleIcon } from "@phosphor-icons/react";
import { useState } from "react";
import {
  Button,
  CheckboxButton,
  CheckboxField,
  Dialog,
  DialogTrigger,
  Input,
  Label,
  Popover,
  SearchField,
} from "react-aria-components";
import {
  useAccess,
  useCommunity,
  useMe,
  useMemberRoles,
  useNickname,
  useRoles,
  useSync,
} from "@/api/hooks";
import { alertClass, fieldClass, hintClass, inputClass, labelClass } from "@/features/auth/styles";
import { BanDialog } from "@/features/community-settings/BanDialog";
import { BannedList } from "@/features/community-settings/BannedList";
import { BulkBanDialog } from "@/features/community-settings/BulkBanDialog";
import { VoiceMutedList } from "@/features/community-settings/VoiceMutedList";
import { useMemberSearch } from "@/features/community-settings/memberSearch";
import {
  useAssignableRoles,
  useMemberModeration,
} from "@/features/community-settings/roleAssignment";
import { Avatar } from "@/features/communities/Avatar";
import {
  dangerButtonClass,
  planeSurfaceClass,
  secondaryButtonClass,
} from "@/features/invites/dialog";
import { markClass } from "@/features/layout/choices";
import { displayNameOf } from "@/features/users/profile";
import { useMessages } from "@/i18n/context";
import { format } from "@/i18n/messages";
import { RowsSkeleton } from "@/features/layout/ScreenSkeletons";
import { problemText } from "@/api/problemText";
import { ClearNicknameButton } from "@/features/users/Nickname";

/**
 * The community's members, each with their roles: the member sample, or, for those who may search
 * every member, whoever the search finds, each called by their nickname with their display name
 * beside it. Those who may assign roles change a member's roles below their own highest; those
 * who may remove members, or clear nicknames, do so to anyone ranked below them, never the
 * owner.
 */
export function MembersPanel({ communityId }: { communityId: string }) {
  const m = useMessages();
  const [query, setQuery] = useState("");
  const { members, searching, error, canSearch } = useMemberSearch(communityId, query);
  const access = useAccess(communityId);
  const mayBan = access?.has("banMembers") ?? false;
  const mayMute = access?.has("manageCalls") ?? false;
  return (
    <div className="flex flex-col gap-2">
      {canSearch && (
        <SearchField value={query} onChange={setQuery} className={fieldClass + " max-w-sm"}>
          <Label className={labelClass}>{m.members.searchLabel}</Label>
          <Input className={inputClass} />
        </SearchField>
      )}
      <p className={hintClass}>
        {query.trim() !== "" && canSearch ? m.members.searchHint : m.members.sampleNote}
      </p>
      {error !== null && (
        <p role="alert" className={alertClass}>
          {error}
        </p>
      )}
      {searching && members.length === 0 && <RowsSkeleton count={4} size="md" />}
      {!searching && members.length === 0 && <p className={hintClass}>{m.members.noneFound}</p>}
      <ul aria-label={m.members.listLabel} className={planeSurfaceClass + " flex flex-col gap-1"}>
        {members.map((member) => (
          <MemberRow key={member.id} communityId={communityId} member={member} />
        ))}
      </ul>
      {mayBan && <BulkBanEntry communityId={communityId} />}
      {mayBan && <BannedList communityId={communityId} />}
      {mayMute && <VoiceMutedList communityId={communityId} />}
    </div>
  );
}

/** Opens a bulk ban of members picked by when they joined, for holders of Ban members. */
function BulkBanEntry({ communityId }: { communityId: string }) {
  const m = useMessages();
  const community = useCommunity(communityId);
  const access = useAccess(communityId);
  const [open, setOpen] = useState(false);
  return (
    <div className="flex flex-wrap items-center gap-3">
      <Button
        className={secondaryButtonClass}
        onPress={() => {
          setOpen(true);
        }}
      >
        {m.bulkBan.open}
      </Button>
      <span className={hintClass}>{m.bulkBan.openHint}</span>
      <BulkBanDialog
        communityId={communityId}
        communityName={community?.name ?? ""}
        mayDelete={access?.has("manageMessages") ?? false}
        isOpen={open}
        onOpenChange={setOpen}
      />
    </div>
  );
}

function MemberRow({ communityId, member }: { communityId: string; member: User }) {
  const m = useMessages();
  const sync = useSync();
  const me = useMe();
  const community = useCommunity(communityId);
  const roles = useRoles(communityId);
  const held = useMemberRoles(communityId, member.id);
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const nickname = useNickname(communityId, member.id);
  const name = nickname ?? displayNameOf(member);
  const owner = community?.owner === member.id;
  const self = me?.id === member.id;
  const { mayRemove, mayBan } = useMemberModeration(communityId, member.id);
  const [banning, setBanning] = useState(false);
  const assignable = useAssignableRoles(communityId, member.id);
  const shown = roles.filter((r) => !r.everyone && (held ?? []).includes(r.id));

  async function remove() {
    setError(null);
    try {
      await sync.removeMember(communityId, member.id);
    } catch (e) {
      setError(problemText(e));
    }
  }

  return (
    <li className="flex flex-col gap-1 rounded-md px-2 py-1.5 hover:bg-surface-hover/60">
      <div className="flex flex-wrap items-center gap-2">
        <Avatar name={name} iconId={member.icon} size="sm" />
        <span className="truncate font-medium">
          {name}
          {nickname !== undefined && (
            <span className="font-normal text-ink-muted"> · {displayNameOf(member)}</span>
          )}
          {self && <span className="font-normal text-ink-muted"> ({m.members.you})</span>}
        </span>
        {owner && (
          <span className="flex items-center gap-1 text-xs text-ink-muted">
            <CrownSimpleIcon size={14} aria-hidden="true" />
            {m.members.owner}
          </span>
        )}
        <span className="flex flex-wrap gap-1">
          {shown.map((role) => (
            <span
              key={role.id}
              className="rounded-full border border-line px-2 py-0.5 text-xs text-ink-muted"
            >
              {role.name}
            </span>
          ))}
        </span>
        <span className="ms-auto flex items-center gap-2">
          {assignable.take.length > 0 && (
            <RolePicker
              communityId={communityId}
              userId={member.id}
              name={name}
              roles={roles.filter((r) => !r.everyone && r.bot == null)}
              held={held ?? []}
              canGive={(role) => assignable.give.includes(role)}
              canTake={(role) => assignable.take.includes(role)}
              onError={setError}
            />
          )}
          <ClearNicknameButton
            communityId={communityId}
            userId={member.id}
            name={name}
            onError={setError}
          />
          {mayBan && (
            <>
              <Button
                onPress={() => {
                  setBanning(true);
                }}
                className={secondaryButtonClass + " text-danger"}
              >
                {m.members.ban}
              </Button>
              <BanDialog
                communityId={communityId}
                userId={member.id}
                name={name}
                isOpen={banning}
                onOpenChange={setBanning}
              />
            </>
          )}
          {mayRemove &&
            (confirming ? (
              <Button
                onPress={() => {
                  void remove();
                }}
                className={dangerButtonClass}
              >
                {m.members.remove}
              </Button>
            ) : (
              <Button
                onPress={() => {
                  setConfirming(true);
                }}
                className={secondaryButtonClass + " text-danger"}
              >
                {m.members.remove}
              </Button>
            ))}
        </span>
      </div>
      {confirming && (
        <p className="text-sm text-ink-muted">
          {format(m.members.removeConfirm, { name, community: community?.name ?? "" })}
        </p>
      )}
      {error !== null && (
        <p role="alert" className={alertClass}>
          {error}
        </p>
      )}
    </li>
  );
}

/** A member's roles as checkboxes, highest first; only roles below the caller's can change. */
function RolePicker({
  communityId,
  userId,
  name,
  roles,
  held,
  canGive,
  canTake,
  onError,
}: {
  communityId: string;
  userId: string;
  name: string;
  roles: readonly Role[];
  held: readonly string[];
  /** Whether the caller may give `role`, which takes holding its permissions. */
  canGive: (role: Role) => boolean;
  /** Whether the caller may take `role` away, which takes rank alone. */
  canTake: (role: Role) => boolean;
  onError: (message: string | null) => void;
}) {
  const m = useMessages();
  const sync = useSync();
  const label = format(m.members.rolesOf, { name });
  return (
    <DialogTrigger>
      <Button aria-label={label} className={secondaryButtonClass + " flex items-center gap-1"}>
        {m.members.editRoles}
        <CaretDownIcon size={12} aria-hidden="true" />
      </Button>
      <Popover
        placement="bottom end"
        className="w-64 rounded-md border border-line bg-surface-raised p-2 shadow-lg"
      >
        <Dialog aria-label={label} className="flex flex-col gap-1 outline-none">
          {[...roles].reverse().map((role) => (
            <CheckboxField
              key={role.id}
              isSelected={held.includes(role.id)}
              isDisabled={held.includes(role.id) ? !canTake(role) : !canGive(role)}
              onChange={(selected) => {
                onError(null);
                sync.setMemberRole(communityId, userId, role.id, selected).catch((e: unknown) => {
                  onError(problemText(e));
                });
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
        </Dialog>
      </Popover>
    </DialogTrigger>
  );
}
