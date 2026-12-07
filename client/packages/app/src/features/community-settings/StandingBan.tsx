import { PersonName } from "@/features/users/PersonName";
import { useMessages } from "@/i18n/context";
import { useDateFormat } from "@/i18n/format";
import { formatNodes } from "@/i18n/formatNodes";
import { format } from "@/i18n/messages";

const WHEN: Intl.DateTimeFormatOptions = { dateStyle: "medium", timeStyle: "short" };

/**
 * The ban standing on someone, shown in a ban dialog above the fields that would replace it: when
 * it was set and by whom (`bannedBy`, when known), when it ends, and its reason, so a moderator
 * sees what banning again overwrites.
 */
export function StandingBan({
  ban,
}: {
  ban: {
    bannedAt: string;
    bannedBy?: string | null;
    until?: string | null;
    reason?: string | null;
  };
}) {
  const m = useMessages();
  const when = useDateFormat(WHEN);
  const set = when.format(new Date(ban.bannedAt));
  const until = ban.until ?? null;
  const reason = ban.reason ?? null;
  return (
    <div className="flex flex-col gap-1 rounded-md border border-danger/40 px-3 py-2 text-sm">
      <p>
        {ban.bannedBy == null
          ? format(m.members.standingBan, { when: set })
          : formatNodes(m.members.standingBanBy, {
              when: set,
              banner: <PersonName id={ban.bannedBy} />,
            })}
      </p>
      <p className="text-xs text-ink-muted">
        {until === null
          ? m.members.bannedForever
          : format(m.members.bannedUntil, { when: when.format(new Date(until)) })}
        {" · "}
        {reason === null ? m.members.bannedNoReason : format(m.members.bannedReason, { reason })}
      </p>
      <p className="text-xs text-ink-muted">{m.members.standingBanReplace}</p>
    </div>
  );
}
