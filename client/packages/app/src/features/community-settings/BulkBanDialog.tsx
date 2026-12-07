import type { BulkBanCandidate, BulkBanSkip } from "@aspen/protocol";
import type { CalendarDateTime } from "@internationalized/date";
import { CheckIcon } from "@phosphor-icons/react";
import { useEffect, useState } from "react";
import {
  Button,
  CheckboxButton,
  CheckboxField,
  DateField,
  DateInput,
  DateSegment,
  Dialog,
  Label,
  Modal,
  ModalOverlay,
  ProgressBar,
  RadioButton,
  RadioField,
  RadioGroup,
} from "react-aria-components";
import { useBulkBan, useSync } from "@/api/hooks";
import { problemText } from "@/api/problemText";
import { alertClass, fieldClass, hintClass, labelClass, inputClass } from "@/features/auth/styles";
import { BanFields } from "@/features/community-settings/BanFields";
import { NEW_BAN, banRequest, type BanChoice } from "@/features/community-settings/banChoice";
import {
  dangerButtonClass,
  dialogClass,
  listModalClass,
  overlayClass,
  planeSurfaceClass,
  secondaryButtonClass,
} from "@/features/invites/dialog";
import { RadioMark, choiceClass, markClass } from "@/features/layout/choices";
import { DialogHeading } from "@/features/layout/DialogHeading";
import { RowsSkeleton } from "@/features/layout/ScreenSkeletons";
import { localDateTime, toDate } from "@/features/messages/scheduleTimes";
import { PersonAvatar, PersonName } from "@/features/users/PersonName";
import { useMessages } from "@/i18n/context";
import { useDateFormat } from "@/i18n/format";
import { format } from "@/i18n/messages";

/** The windows offered outright, each reaching back from now by its length. */
const WINDOWS = [
  { id: "minutes15", ms: 15 * 60_000 },
  { id: "hour", ms: 3_600_000 },
  { id: "hours6", ms: 6 * 3_600_000 },
  { id: "day", ms: 86_400_000 },
  { id: "week", ms: 7 * 86_400_000 },
] as const;

type WindowId = (typeof WINDOWS)[number]["id"] | "custom";

const WHEN: Intl.DateTimeFormatOptions = { dateStyle: "medium", timeStyle: "short" };

const segmentClass =
  "rounded px-0.5 tabular-nums outline-none type-literal:px-0 placeholder-shown:text-ink-faint " +
  "focus:bg-accent focus:text-accent-contrast focus:placeholder-shown:text-accent-contrast";

/** What a preview read: whom the window picks, and whether more joined than one ban takes. */
interface Preview {
  rows: readonly BulkBanCandidate[];
  max: number;
  truncated: boolean;
}

type Step =
  { kind: "window" } | { kind: "preview"; preview: Preview } | { kind: "running"; id: string };

/**
 * Bans many at once by when they joined, from a community (`communityId`, for holders of Ban
 * members) or from the server (`null`, for holders of Ban users): a window of join times, then
 * whom it picks, each with why a ban would pass them over, where any of them can be left out,
 * the ban's reason, length, and, with `mayDelete`, how far back their messages go, and then how
 * far the ban has come, which its events tell this device as the server's job bans them.
 * `onEnded` is told once it has ended, for a list that does not follow bans by events.
 */
export function BulkBanDialog({
  communityId,
  communityName,
  mayDelete,
  isOpen,
  onOpenChange,
  onEnded,
}: {
  communityId: string | null;
  communityName?: string;
  mayDelete: boolean;
  isOpen: boolean;
  onOpenChange: (open: boolean) => void;
  onEnded?: () => void;
}) {
  return (
    <ModalOverlay
      isOpen={isOpen}
      onOpenChange={onOpenChange}
      isDismissable
      className={overlayClass}
    >
      <Modal className={listModalClass}>
        <Dialog role="alertdialog" className={dialogClass}>
          {/* Mounted with each opening, which so starts again from the window. */}
          <Steps
            communityId={communityId}
            communityName={communityName}
            mayDelete={mayDelete}
            onClose={() => {
              onOpenChange(false);
            }}
            {...(onEnded === undefined ? {} : { onEnded })}
          />
        </Dialog>
      </Modal>
    </ModalOverlay>
  );
}

function Steps({
  communityId,
  communityName,
  mayDelete,
  onClose,
  onEnded,
}: {
  communityId: string | null;
  communityName: string | undefined;
  mayDelete: boolean;
  onClose: () => void;
  onEnded?: () => void;
}) {
  const [step, setStep] = useState<Step>({ kind: "window" });
  const [choice, setChoice] = useState<BanChoice>(NEW_BAN);
  return (
    <>
      {step.kind === "window" && (
        <WindowStep
          communityId={communityId}
          communityName={communityName}
          onPreview={(preview) => {
            setStep({ kind: "preview", preview });
          }}
        />
      )}
      {step.kind === "preview" && (
        <PreviewStep
          communityId={communityId}
          preview={step.preview}
          choice={choice}
          onChoice={setChoice}
          mayDelete={mayDelete}
          onBack={() => {
            setStep({ kind: "window" });
          }}
          onStarted={(id) => {
            setStep({ kind: "running", id });
          }}
        />
      )}
      {step.kind === "running" && (
        <RunningStep
          id={step.id}
          onClose={onClose}
          {...(onEnded === undefined ? {} : { onEnded })}
        />
      )}
    </>
  );
}

function WindowStep({
  communityId,
  communityName,
  onPreview,
}: {
  communityId: string | null;
  communityName: string | undefined;
  onPreview: (preview: Preview) => void;
}) {
  const m = useMessages();
  const sync = useSync();
  const [windowId, setWindowId] = useState<WindowId>("hour");
  const [from, setFrom] = useState<CalendarDateTime | null>(null);
  const [until, setUntil] = useState<CalendarDateTime | null>(null);
  const [reading, setReading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  /** The window chosen, as instants: offered ones end now on the server's clock. */
  function chosen(): { from: string; until?: string } | null {
    if (windowId !== "custom") {
      const length = WINDOWS.find((w) => w.id === windowId)?.ms ?? 0;
      return { from: new Date(sync.clock.now() - length).toISOString() };
    }
    if (from === null) {
      return null;
    }
    return {
      from: toDate(from).toISOString(),
      ...(until === null ? {} : { until: toDate(until).toISOString() }),
    };
  }

  async function preview() {
    const window = chosen();
    if (window === null || reading) {
      return;
    }
    if (window.until !== undefined && Date.parse(window.until) <= Date.parse(window.from)) {
      setError(m.bulkBan.windowBackwards);
      return;
    }
    setReading(true);
    setError(null);
    try {
      onPreview(await readPreview(sync, communityId, window));
    } catch (e) {
      setError(problemText(e));
      setReading(false);
    }
  }

  return (
    <>
      <DialogHeading>{m.bulkBan.heading}</DialogHeading>
      <p className="text-sm text-ink-muted">
        {communityId === null
          ? m.bulkBan.deploymentHint
          : format(m.bulkBan.communityHint, { community: communityName ?? "" })}
      </p>
      <RadioGroup
        value={windowId}
        onChange={(id) => {
          setWindowId(id as WindowId);
        }}
        className={fieldClass}
      >
        <Label className={labelClass}>{m.bulkBan.windowLabel}</Label>
        <div className="flex flex-col gap-2">
          {[...WINDOWS.map((w) => w.id), "custom" as const].map((id) => (
            <RadioField key={id} value={id}>
              <RadioButton className={choiceClass}>
                <RadioMark />
                <span className="font-medium">{m.bulkBan.windows[id]}</span>
              </RadioButton>
            </RadioField>
          ))}
        </div>
      </RadioGroup>
      {windowId === "custom" && (
        // Typed on the reader's own clock; each names an instant, which is what is sent.
        <div className="flex flex-wrap gap-3">
          <DateField
            value={from}
            onChange={setFrom}
            granularity="minute"
            maxValue={localDateTime(new Date())}
            isRequired
            autoFocus
            className={fieldClass}
          >
            <Label className={labelClass}>{m.bulkBan.fromLabel}</Label>
            <DateInput className={inputClass + " flex"}>
              {(segment) => <DateSegment segment={segment} className={segmentClass} />}
            </DateInput>
          </DateField>
          <DateField value={until} onChange={setUntil} granularity="minute" className={fieldClass}>
            <Label className={labelClass}>{m.bulkBan.untilLabel}</Label>
            <DateInput className={inputClass + " flex"}>
              {(segment) => <DateSegment segment={segment} className={segmentClass} />}
            </DateInput>
            <p className={hintClass}>{m.bulkBan.untilHint}</p>
          </DateField>
        </div>
      )}
      {error !== null && (
        <p role="alert" className={alertClass}>
          {error}
        </p>
      )}
      {reading && <RowsSkeleton count={3} />}
      <div className="flex justify-end">
        {/* Not disabled while reading, which `preview` ignores a second press during, so focus
            stays in the dialog. */}
        <Button
          isDisabled={windowId === "custom" && from === null}
          aria-disabled={reading}
          onPress={() => {
            void preview();
          }}
          className={secondaryButtonClass + " aria-disabled:opacity-60"}
        >
          {reading ? m.bulkBan.reading : m.bulkBan.preview}
        </Button>
      </div>
    </>
  );
}

/**
 * Reads whom `window` picks a page at a time, earliest first, until the last page or as many
 * as one bulk ban may name, those it passes over among them.
 */
async function readPreview(
  sync: ReturnType<typeof useSync>,
  communityId: string | null,
  window: { from: string; until?: string },
): Promise<Preview> {
  const rows: BulkBanCandidate[] = [];
  let cursor: string | undefined;
  for (;;) {
    const page = await sync.loadBulkBanCandidates(communityId, window, cursor);
    const max = page.maxAccounts;
    rows.push(...page.data);
    if (rows.length > max) {
      return { rows: rows.slice(0, max), max, truncated: true };
    }
    if (page.nextCursor === null) {
      return { rows, max, truncated: false };
    }
    if (rows.length === max) {
      return { rows, max, truncated: true };
    }
    cursor = page.nextCursor;
  }
}

function PreviewStep({
  communityId,
  preview,
  choice,
  onChoice,
  mayDelete,
  onBack,
  onStarted,
}: {
  communityId: string | null;
  preview: Preview;
  choice: BanChoice;
  onChoice: (choice: BanChoice) => void;
  mayDelete: boolean;
  onBack: () => void;
  onStarted: (id: string) => void;
}) {
  const m = useMessages();
  const sync = useSync();
  const when = useDateFormat(WHEN);
  const bannable = preview.rows.filter((row) => row.skip == null).map((row) => row.user);
  const [leftOut, setLeftOut] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const picked = bannable.filter((user) => !leftOut.has(user));

  async function ban() {
    if (busy || picked.length === 0) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const begun = await sync.bulkBan(communityId, {
        users: picked,
        ...banRequest(choice, mayDelete),
      });
      onStarted(begun.id);
    } catch (e) {
      setError(problemText(e));
      setBusy(false);
    }
  }

  return (
    <>
      <DialogHeading onBack={onBack}>{m.bulkBan.heading}</DialogHeading>
      {preview.rows.length === 0 ? (
        <p className={hintClass}>{m.bulkBan.none}</p>
      ) : (
        <>
          <div className="flex flex-wrap items-center gap-2">
            <span className="flex-1 text-sm" aria-live="polite">
              {format(m.bulkBan.picked, { count: picked.length, total: preview.rows.length })}
            </span>
            <Button
              className={secondaryButtonClass}
              onPress={() => {
                setLeftOut(new Set());
              }}
            >
              {m.bulkBan.pickAll}
            </Button>
            <Button
              className={secondaryButtonClass}
              onPress={() => {
                setLeftOut(new Set(bannable));
              }}
            >
              {m.bulkBan.pickNone}
            </Button>
          </div>
          {preview.truncated && (
            <p className={hintClass}>{format(m.bulkBan.truncated, { max: preview.max })}</p>
          )}
          <ul
            aria-label={m.bulkBan.listLabel}
            className={planeSurfaceClass + " flex max-h-80 flex-col gap-1 overflow-y-auto"}
          >
            {preview.rows.map((row) => (
              <CandidateRow
                key={row.user}
                communityId={communityId}
                row={row}
                joined={when.format(new Date(row.joinedAt))}
                isSelected={row.skip == null && !leftOut.has(row.user)}
                onChange={(selected) => {
                  setLeftOut((held) => {
                    const next = new Set(held);
                    if (selected) {
                      next.delete(row.user);
                    } else {
                      next.add(row.user);
                    }
                    return next;
                  });
                }}
              />
            ))}
          </ul>
          <BanFields
            value={choice}
            onChange={onChoice}
            mayDelete={mayDelete}
            reasonHint={
              communityId === null ? m.deployments.banReasonHint : m.members.banReasonHint
            }
            deleteLabel={
              communityId === null ? m.deployments.banDeleteLabel : m.members.banDeleteLabel
            }
          />
        </>
      )}
      {error !== null && (
        <p role="alert" className={alertClass}>
          {error}
        </p>
      )}
      <div className="flex justify-end">
        <Button
          isDisabled={picked.length === 0}
          aria-disabled={busy}
          onPress={() => {
            void ban();
          }}
          className={dangerButtonClass + " aria-disabled:opacity-60"}
        >
          {busy ? m.bulkBan.starting : format(m.bulkBan.confirm, { count: picked.length })}
        </Button>
      </div>
    </>
  );
}

/** Why a ban passes over someone, in the reader's words; every reason is named. */
function skipText(m: ReturnType<typeof useMessages>, skip: BulkBanSkip): string {
  switch (skip) {
    case "caller":
    case "owner":
    case "systemAccount":
    case "alreadyBanned":
    case "outranks":
      return m.bulkBan.skips[skip];
  }
}

function CandidateRow({
  communityId,
  row,
  joined,
  isSelected,
  onChange,
}: {
  communityId: string | null;
  row: BulkBanCandidate;
  joined: string;
  isSelected: boolean;
  onChange: (selected: boolean) => void;
}) {
  const m = useMessages();
  const skip = row.skip ?? null;
  return (
    <li>
      <CheckboxField isSelected={isSelected} isDisabled={skip !== null} onChange={onChange}>
        <CheckboxButton className="group flex w-full items-center gap-2 rounded px-2 py-1 text-sm outline-none hover:bg-surface-hover disabled:opacity-60 focus-visible:ring-2 focus-visible:ring-accent/50">
          <span className={markClass + " mt-0"}>
            <CheckIcon
              size={12}
              weight="bold"
              aria-hidden="true"
              className="hidden group-selected:block"
            />
          </span>
          <PersonAvatar id={row.user} size="sm" />
          <span className="flex min-w-0 flex-1 flex-col text-start">
            <span className="truncate font-medium">
              <PersonName id={row.user} community={communityId} />
            </span>
            <span className="text-xs text-ink-muted">
              {format(m.bulkBan.joined, { when: joined })}
              {skip !== null && (
                <>
                  {" · "}
                  {format(m.bulkBan.skipped, { reason: skipText(m, skip) })}
                </>
              )}
            </span>
          </span>
        </CheckboxButton>
      </CheckboxField>
    </li>
  );
}

function RunningStep({
  id,
  onClose,
  onEnded,
}: {
  id: string;
  onClose: () => void;
  onEnded?: () => void;
}) {
  const m = useMessages();
  const ban = useBulkBan(id);
  const ended = ban !== undefined && ban.status !== "running";
  useEffect(() => {
    if (ended) {
      onEnded?.();
    }
  }, [ended, onEnded]);
  if (ban === undefined) {
    return <RowsSkeleton count={2} />;
  }
  const done = ban.banned + ban.skipped;
  return (
    <>
      <DialogHeading>{m.bulkBan.heading}</DialogHeading>
      <ProgressBar
        aria-label={m.bulkBan.progressLabel}
        value={done}
        maxValue={Math.max(ban.total, 1)}
        className="flex flex-col gap-2"
      >
        {({ percentage }) => (
          <>
            <span className="block h-2 w-full overflow-hidden rounded-full bg-line">
              <span
                className="forced-fill block h-full rounded-full bg-accent transition-[width]"
                style={{ width: `${String(percentage ?? 0)}%` }}
              />
            </span>
            <span className="text-sm">
              {format(m.bulkBan.progress, {
                done,
                total: ban.total,
                banned: ban.banned,
                skipped: ban.skipped,
              })}
              {ban.deletedMessages > 0 &&
                " · " + format(m.bulkBan.deleted, { count: ban.deletedMessages })}
            </span>
          </>
        )}
      </ProgressBar>
      <p
        role={ban.status === "stopped" || ban.status === "failed" ? "alert" : "status"}
        className={ban.status === "stopped" || ban.status === "failed" ? alertClass : hintClass}
      >
        {m.bulkBan.status[ban.status]}
      </p>
      {!ended && <p className={hintClass}>{m.bulkBan.closeHint}</p>}
      <div className="flex justify-end">
        <Button className={secondaryButtonClass} onPress={onClose}>
          {m.close}
        </Button>
      </div>
    </>
  );
}
