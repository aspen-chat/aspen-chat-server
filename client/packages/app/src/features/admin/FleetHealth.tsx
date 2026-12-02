import type {
  ApiServerHealth,
  NatsMemory,
  NatsStreamMemory,
  UnregisteredVoiceServer,
  VoiceServerHealth,
} from "@aspen/protocol";
import { CheckCircleIcon, ProhibitIcon, WarningIcon, XCircleIcon } from "@phosphor-icons/react";
import type { ComponentType, ReactNode } from "react";
import { useCallback } from "react";
import { useSync, useIdWizard } from "@/api/hooks";
import { ReadFailed, Section } from "@/features/admin/AdminDashboard";
import { DatabaseLatency } from "@/features/admin/DatabaseLatency";
import { useFigures } from "@/features/admin/format";
import { useAdminRead } from "@/features/admin/useAdminRead";
import { useMessages } from "@/i18n/context";
import { format } from "@/i18n/messages";
import { LoadingLabel, Skeleton } from "@/features/layout/Skeleton";
import { CopyIdButton } from "@/features/layout/CopyId";

/** How often the fleet is read again while the dashboard is visible, as the servers report. */
const FLEET_REFRESH_MS = 10_000;

/**
 * The deployment's servers: every API server that has sent a heartbeat in the last half
 * minute, every registered voice server with its last report, every voice server reporting
 * under an id that is not registered, whose reports are ignored, how long the database has
 * taken, and the memory NATS keeps the deployment's streams in.
 */
export function FleetHealth() {
  const m = useMessages();
  const sync = useSync();
  const load = useCallback(() => sync.admin.fleet(), [sync]);
  const { data, at: now, error, reload } = useAdminRead(load, FLEET_REFRESH_MS);
  const unregistered = data?.unregisteredVoiceServers ?? [];
  // Ids are shown to everyone while a voice server reports under the wrong one, since fixing it
  // means copying the right one.
  const showIds = useIdWizard() || unregistered.length > 0;
  return (
    <Section
      id="admin-fleet"
      title={m.admin.fleet}
      hint={m.admin.fleetUpdated}
      setting="admin.fleetHealth"
    >
      {error !== null && <ReadFailed error={error} onRetry={reload} />}
      <h3 className="text-sm font-semibold text-ink-muted">{m.admin.apiServers}</h3>
      {data?.apiServers.length === 0 ? (
        <p className="text-sm text-ink-muted">{m.admin.noApiServers}</p>
      ) : (
        <Table
          label={m.admin.apiServers}
          headings={[
            m.admin.host,
            m.admin.status,
            m.admin.uptime,
            m.admin.streams,
            m.admin.requests,
            m.admin.errors,
            m.admin.memory,
            m.admin.database,
          ]}
          numeric={[3, 4, 5, 6]}
          skeletonRows={data === undefined && error === null ? 2 : 0}
        >
          {(data?.apiServers ?? []).map((server) => (
            <ApiServerRow key={server.instance} server={server} now={now} />
          ))}
        </Table>
      )}
      <h3 className="text-sm font-semibold text-ink-muted">{m.admin.voiceServers}</h3>
      {data?.voiceServers.length === 0 ? (
        <p className="text-sm text-ink-muted">{m.admin.noVoiceServers}</p>
      ) : (
        <Table
          label={m.admin.voiceServers}
          headings={[
            m.admin.name,
            m.admin.status,
            m.admin.load,
            m.admin.lastReport,
            ...(showIds ? [m.bots.idColumn] : []),
          ]}
          numeric={[2]}
          skeletonRows={data === undefined && error === null ? 2 : 0}
        >
          {(data?.voiceServers ?? []).map((server) => (
            <VoiceServerRow key={server.id} server={server} now={now} showId={showIds} />
          ))}
        </Table>
      )}
      {unregistered.length > 0 && (
        <>
          <h3 className="text-sm font-semibold text-ink-muted">
            {m.admin.unregisteredVoiceServers}
          </h3>
          <ul className="flex flex-col gap-2">
            {unregistered.map((server) => (
              <UnregisteredVoiceServerItem key={server.id} server={server} now={now} />
            ))}
          </ul>
        </>
      )}
      <DatabaseLatency />
      {/* A deployment that predates the figures gives none; one whose NATS is away, `null`. */}
      {data?.natsMemory !== undefined && (
        <>
          <h3 className="text-sm font-semibold text-ink-muted">{m.admin.natsMemory}</h3>
          {data.natsMemory === null ? (
            <p className="text-sm text-ink-muted">{m.admin.natsMemoryUnread}</p>
          ) : (
            <NatsMemoryFigures memory={data.natsMemory} now={now} />
          )}
        </>
      )}
    </Section>
  );
}

/** The share of its size past which the events stream is called nearly full. */
const NEARLY_FULL = 0.9;

function NatsMemoryFigures({ memory, now }: { memory: NatsMemory; now: number }) {
  const m = useMessages();
  const { bytes } = useFigures();
  const figures = {
    reserved: bytes(memory.reservedBytes),
    used: bytes(memory.usedBytes),
    limit: memory.limitBytes == null ? "" : bytes(memory.limitBytes),
  };
  const events = memory.eventStream ?? null;
  return (
    <>
      <p className="text-sm">
        {format(
          memory.limitBytes == null
            ? m.admin.natsMemoryNoLimit
            : memory.scope === "server"
              ? m.admin.natsMemoryOfServer
              : m.admin.natsMemoryOfAccount,
          figures,
        )}
        <span className="block text-ink-muted">{m.admin.natsMemoryHint}</span>
      </p>
      {memory.monitorUnreachable && <Caution>{m.admin.natsMonitorUnreachable}</Caution>}
      {events !== null && events.bytes >= events.maxBytes * NEARLY_FULL && (
        <Caution>{m.admin.natsEventStreamFull}</Caution>
      )}
      <Table
        label={m.admin.natsStreams}
        headings={[
          m.admin.natsStream,
          m.admin.natsStreamHolds,
          m.admin.natsStreamSize,
          m.admin.natsStreamMessages,
          m.admin.natsStreamOldest,
        ]}
        numeric={[1, 2, 3]}
      >
        <NatsStreamRow
          name={m.admin.natsEventStream}
          hint={m.admin.natsEventStreamHint}
          stream={events}
          now={now}
        />
        <NatsStreamRow
          name={m.admin.natsVoiceReportStream}
          hint={m.admin.natsVoiceReportStreamHint}
          stream={memory.voiceReportStream ?? null}
          now={now}
        />
      </Table>
    </>
  );
}

function NatsStreamRow({
  name,
  hint,
  stream,
  now,
}: {
  name: string;
  hint: string;
  stream: NatsStreamMemory | null;
  now: number;
}) {
  const m = useMessages();
  const { bytes, count, share, ago } = useFigures();
  const title = (
    <Cell>
      <span className="font-medium">{name}</span>
      <span className="block text-xs text-ink-muted">{hint}</span>
    </Cell>
  );
  if (stream === null) {
    return (
      <tr>
        {title}
        <td colSpan={4} className="px-3 py-2 align-top text-ink-muted">
          {m.admin.natsStreamMissing}
        </td>
      </tr>
    );
  }
  return (
    <tr>
      {title}
      <Cell numeric>
        {format(m.admin.natsStreamHoldsOf, {
          bytes: bytes(stream.bytes),
          percent: share(stream.bytes, stream.maxBytes),
        })}
      </Cell>
      <Cell numeric>
        {format(stream.automatic ? m.admin.natsStreamAutomatic : m.admin.natsStreamSet, {
          size: bytes(stream.maxBytes),
        })}
      </Cell>
      <Cell numeric>{count(stream.messages)}</Cell>
      <Cell>{stream.oldestAt == null ? m.admin.natsStreamEmpty : ago(stream.oldestAt, now)}</Cell>
    </tr>
  );
}

/** Something about the fleet an operator should act on. */
function Caution({ children }: { children: ReactNode }) {
  return (
    <p className="flex gap-2 rounded-lg border border-line bg-surface-raised px-3 py-2 text-sm">
      <WarningIcon size={16} weight="fill" aria-hidden className="mt-0.5 shrink-0 text-away" />
      <span className="min-w-0">{children}</span>
    </p>
  );
}

function ApiServerRow({ server, now }: { server: ApiServerHealth; now: number }) {
  const m = useMessages();
  const { count, rate, bytes, since } = useFigures();
  const failing = server.serverErrorsPerMinute > 0;
  return (
    <tr>
      <Cell>
        <span className="font-medium">{server.host}</span>
        <span className="block text-xs text-ink-muted">{server.version}</span>
      </Cell>
      <Cell>
        {failing ? (
          <Status icon={XCircleIcon} tone="text-danger" label={m.admin.failing} />
        ) : (
          <Status icon={CheckCircleIcon} tone="text-online" label={m.admin.healthy} />
        )}
      </Cell>
      <Cell>{since(server.startedAt, now)}</Cell>
      <Cell numeric>{count(server.eventStreams)}</Cell>
      <Cell numeric>{rate(server.requestsPerMinute)}</Cell>
      <Cell numeric>{rate(server.serverErrorsPerMinute)}</Cell>
      <Cell numeric>{server.residentBytes == null ? "—" : bytes(server.residentBytes)}</Cell>
      <Cell>
        {format(m.admin.dbConnections, {
          busy: count(server.dbConnections - server.dbConnectionsIdle),
          total: count(server.dbConnections),
        })}
      </Cell>
    </tr>
  );
}

function VoiceServerRow({
  server,
  now,
  showId,
}: {
  server: VoiceServerHealth;
  now: number;
  showId: boolean;
}) {
  const m = useMessages();
  const { count, ago } = useFigures();
  return (
    <tr>
      <Cell>
        <span className="font-medium">{server.name}</span>
        <span className="block text-xs break-all text-ink-muted">{server.url}</span>
      </Cell>
      <Cell>
        {!server.enabled ? (
          <Status icon={ProhibitIcon} tone="text-ink-muted" label={m.admin.disabled} />
        ) : server.reporting ? (
          <Status icon={CheckCircleIcon} tone="text-online" label={m.admin.reporting} />
        ) : (
          <Status icon={WarningIcon} tone="text-away" label={m.admin.silent} />
        )}
      </Cell>
      <Cell numeric>
        {format(m.admin.loadOf, {
          participants: count(server.participants),
          capacity: count(server.capacity),
        })}
      </Cell>
      <Cell>{server.lastReportAt == null ? m.admin.never : ago(server.lastReportAt, now)}</Cell>
      {showId && (
        <Cell>
          <CopyIdButton id={server.id} thing="voiceServer" />
        </Cell>
      )}
    </tr>
  );
}

function UnregisteredVoiceServerItem({
  server,
  now,
}: {
  server: UnregisteredVoiceServer;
  now: number;
}) {
  const m = useMessages();
  const { ago } = useFigures();
  return (
    <li className="flex gap-2 rounded-lg border border-line bg-surface-raised px-3 py-2 text-sm">
      <WarningIcon size={16} weight="fill" aria-hidden className="mt-0.5 shrink-0 text-away" />
      <div className="flex min-w-0 flex-col gap-1">
        <p className="break-all">
          {format(m.admin.unregisteredVoiceServer, {
            id: server.id,
            ago: ago(server.reportedAt, now),
          })}
        </p>
        <p className="text-ink-muted">{m.admin.unregisteredVoiceServerFix}</p>
      </div>
    </li>
  );
}

/** A state, never by color alone: its icon in the state's color, and its name. */
export function Status({
  icon: Icon,
  tone,
  label,
}: {
  icon: ComponentType<{
    size?: number;
    weight?: "fill";
    "aria-hidden"?: boolean;
    className?: string;
  }>;
  tone: string;
  label: string;
}) {
  return (
    <span className="inline-flex items-center gap-1.5 whitespace-nowrap">
      <Icon size={16} weight="fill" aria-hidden className={tone} />
      {label}
    </span>
  );
}

/** A column heading with more than text: a control, and the order it sorts the table in. */
export interface Heading {
  content: ReactNode;
  sort?: "ascending" | "descending" | "none";
}

/**
 * A read-only table that scrolls sideways within itself on a narrow screen, so the page never
 * does. `numeric` names the columns whose figures line up.
 */
export function Table({
  label,
  headings,
  numeric = [],
  dimmed = false,
  skeletonRows = 0,
  children,
}: {
  label: string;
  headings: readonly (string | Heading)[];
  numeric?: number[];
  /** Shown faded, as while the next page loads. */
  dimmed?: boolean;
  /** Rows of skeleton after the rest, while the first of them are on their way. */
  skeletonRows?: number;
  children: ReactNode;
}) {
  return (
    // Focusable, so a keyboard can scroll it sideways where it does not fit; a group rather
    // than a landmark, since the table's section is the landmark.
    <div
      role="group"
      aria-label={label}
      tabIndex={0}
      className={
        "overflow-x-auto rounded-lg border border-line bg-surface-raised transition-opacity outline-none focus-visible:ring-2 focus-visible:ring-accent/50" +
        (dimmed ? " opacity-50" : "")
      }
    >
      <table
        aria-label={label}
        aria-busy={skeletonRows > 0 ? true : undefined}
        className="w-full text-start text-sm"
      >
        <thead className="border-b border-line text-xs text-ink-muted">
          <tr>
            {headings.map((heading, i) => (
              <th
                key={i}
                scope="col"
                aria-sort={typeof heading === "string" ? undefined : heading.sort}
                className={
                  "px-3 py-2 font-medium whitespace-nowrap" +
                  (numeric.includes(i) ? " text-end" : "")
                }
              >
                {typeof heading === "string" ? heading : heading.content}
              </th>
            ))}
          </tr>
        </thead>
        <tbody className="divide-y divide-line">
          {children}
          {Array.from({ length: skeletonRows }, (_, row) => (
            <tr key={`skeleton-${String(row)}`} aria-hidden="true">
              {headings.map((_, column) => (
                <td key={column} className="px-3 py-2.5">
                  <Skeleton
                    className={
                      "h-3.5 " +
                      (numeric.includes(column)
                        ? "ms-auto w-10"
                        : (row + column) % 2 === 0
                          ? "w-24"
                          : "w-16")
                    }
                  />
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
      {skeletonRows > 0 && <LoadingLabel />}
    </div>
  );
}

export function Cell({ numeric = false, children }: { numeric?: boolean; children: ReactNode }) {
  return (
    <td
      className={
        "px-3 py-2 align-top" + (numeric ? " text-end whitespace-nowrap tabular-nums" : "")
      }
    >
      {children}
    </td>
  );
}
