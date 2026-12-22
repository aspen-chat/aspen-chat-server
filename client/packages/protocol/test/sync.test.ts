import { afterEach, describe, expect, it, vi } from "vitest";
import { positionBefore } from "../src/sync";
import {
  AspenClient,
  AspenSync,
  type AspenSyncOptions,
  type ClockOffsetStore,
  manaAt,
  INPUT_VOLUME,
  OUTPUT_VOLUME,
  MEMBER_SEARCH_PAGE,
  LIST_PAGE,
  REACTORS_PAGE,
  SAVED_PAGE,
  VOTERS_PAGE,
  ACTIVITY_PAGE,
  HISTORY_PAGE_SIZE,
  MESSAGE_AROUND_RADIUS,
  MESSAGE_PAGE_SIZE,
  MemoryClockOffsetStore,
  MemorySessionStore,
  PRESENCE_POLL_MS,
  PRESENCE_READ_MS,
  WATCH_ACK_TIMEOUT_MS,
  TYPING_EXPIRY_MS,
  TYPING_NOTICES,
  TYPING_REFRESH_MS,
  VoiceCall,
  type Category,
  type Channel,
  type Community,
  type Message,
  type ServerEvent,
  type ServerMessage,
  type Session,
  type UserPage,
  type User,
} from "../src";

const baseUrl = "https://aspen.test";

function id(n: number): string {
  return `0190f0a0-0000-7000-8000-${n.toString(16).padStart(12, "0")}`;
}

const me: User = {
  id: id(1),
  name: "kate",
  icon: null,
  botOwner: null,
  homeDomain: null,
  homeId: null,
  nameHue: null,
  plugin: null,
  publicEmail: null,
  displayName: null,
  pronouns: null,
  bio: null,
  status: null,
  onlineStatus: "online",
  bot: false,
  system: false,
  botPublic: false,
};
const bob: User = {
  id: id(2),
  name: "bob",
  icon: null,
  botOwner: null,
  homeDomain: null,
  homeId: null,
  nameHue: null,
  plugin: null,
  publicEmail: null,
  displayName: null,
  pronouns: null,
  bio: null,
  status: null,
  onlineStatus: "offline",
  bot: false,
  system: false,
  botPublic: false,
};
const aspen: Community = { id: id(10), name: "Aspen", icon: null, owner: null };
const general: Channel = {
  id: id(20),
  community: aspen.id,
  parentCategory: null,
  name: "general",
  sortIndex: 0,
  ty: "text",
  replyCount: 0,
  recipients: [],
  lastReplyAt: null,
  parentChannel: null,
  pluginType: null,
  starterMessage: null,
};

function message(n: number, author = me.id): Message {
  return {
    id: id(1000 + n),
    channelId: general.id,
    author,
    content: `message ${String(n)}`,
    timestamp: "2026-09-25T12:00:00Z",
    editedAt: null,
    attachments: [],
    linkPreviews: [],
    kind: "standard",
    poll: null,
    mentions: { users: [], roles: [], everyone: false },
    linkedMessages: [],
    alteredBy: [],
    callSeconds: null,
    card: null,
    commandBot: null,
    echo: null,
    echoOf: null,
    replyTo: null,
    thread: null,
    warning: null,
  };
}

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": status >= 400 ? "application/problem+json" : "application/json" },
  });
}

/** A list as the server answers one: its records under `data`. */
function listed(records: readonly unknown[]): Response {
  return json({ data: records });
}

/** A page of a list read by cursor as the server answers one; the last, without a cursor. */
function paged(records: readonly unknown[], nextCursor: string | null = null): Response {
  return json({ data: records, nextCursor });
}

/** The deployment's limits that the sync reads, as `GET /deployment` gives them. */
const limits = {
  messagesPerRead: 200,
  statusesPerRead: 100,
  readPositionsPerRequest: 100,
  watchedPresence: 500,
  viewingChannels: 8,
};
/** The most a read `around` a message returns on each side of it. */
const AROUND_RADIUS_MAX = limits.messagesPerRead / 2;

function bootstrapResponses(): Record<string, (url: URL) => Response> {
  return {
    "/api/v1/deployment": () =>
      json({ displayName: null, icon: null, webClientUrl: "https://aspen.test", limits }),
    "/api/v1/users/@me": () => json(me),
    "/api/v1/users/@me/preferences": () => json({ values: {}, updatedAt: null }),
    "/api/v1/users/@me/admin": () => json({ permissions: [], roles: [], inclusions: [] }),
    "/api/v1/users/@me/blocks": () => json({ data: [], included: { users: [] } }),
    "/api/v1/plugins": () => listed([]),
    "/api/v1/users/@me/held-messages": () => paged([]),
    "/api/v1/users/@me/scheduled-messages": () => listed([]),
    "/api/v1/users/@me/saved-messages": () => listed([]),
    "/api/v1/users/@me/thread-follows": () => listed([]),
    "/api/v1/users/@me/presence-override": () => json({ presenceOverride: null, until: null }),
    "/api/v1/users/statuses": (url) =>
      listed(
        (url.searchParams.get("ids") ?? "")
          .split(",")
          .filter((id) => id !== "")
          .map((id) => ({ id, onlineStatus: id === me.id ? "online" : "offline" })),
      ),
    "/api/v1/users/@me/communities": (url) => {
      expect(url.searchParams.get("include")).toBe(
        "channels,categories,members,voice,readStates,mutes,collapses,roles,notifications,emoji",
      );
      return json({
        data: [aspen],
        included: {
          channels: [general],
          categories: [],
          users: [me],
          userCommunities: [{ community: aspen.id, user: me.id, sortIndex: 0 }],
          readStates: [
            { channel: general.id, lastRead: id(1000), lastMessage: id(1002), mentions: 0 },
          ],
        },
      });
    },
    "/api/v1/users/@me/dms": (url) => {
      expect(url.searchParams.get("include")).toBe("users,readStates,mutes,notifications,voice");
      return json({ data: [], included: { users: [] }, nextCursor: null });
    },
  };
}

/** Routes requests by pathname; the handler may inspect the query string and the request. */
type Route = (url: URL, request: Request) => Response | Promise<Response>;

function routedFetch(routes: Record<string, Route>) {
  const calls: URL[] = [];
  const fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const request = new Request(input, init);
    const url = new URL(request.url);
    calls.push(url);
    const handler = routes[decodeURIComponent(url.pathname)];
    if (handler === undefined) {
      throw new Error(`unexpected request ${url.toString()}`);
    }
    return Promise.resolve(handler(url, request));
  };
  return { fetch, calls };
}

class FakeSocket {
  static instances: FakeSocket[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((m: { data: unknown }) => void) | null = null;
  onclose: ((e: { code: number; reason: string }) => void) | null = null;
  onerror: (() => void) | null = null;
  readonly sent: unknown[] = [];

  constructor(readonly url: string) {
    FakeSocket.instances.push(this);
  }

  send(data: string): void {
    this.sent.push(JSON.parse(data));
  }

  close(): void {
    this.onclose?.({ code: 1000, reason: "" });
  }

  frame(frame: ServerMessage): void {
    const sent = stampedOnSend.has(frame)
      ? { ...frame, serverTime: new Date(deviceNow()).toISOString() }
      : frame;
    this.onmessage?.({ data: JSON.stringify(sent) });
  }
}

/** The device clock of the sync `makeSync` made last, which the fake server's agrees with. */
let deviceNow: () => number = () => 0;
/** `ready` frames given no `serverTime`, which the fake server writes as it sends them. */
const stampedOnSend = new WeakSet<object>();

/** Lets fetches, body parsing, and the stream's async connect step run to completion. */
async function settle(): Promise<void> {
  for (let i = 0; i < 4; i += 1) {
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
}

function liveSession(): Session {
  return {
    userId: me.id,
    refreshToken: "refresh",
    sessionToken: "session",
    sessionTokenExpires: new Date(Date.now() + 3_600_000).toISOString(),
  };
}

/**
 * Every sync a test made, stopped once it ends: a bootstrap a test leaves in flight would
 * otherwise open its socket during the next test, ahead of that test's own in
 * `FakeSocket.instances`.
 */
const made = new Set<AspenSync>();

afterEach(() => {
  for (const sync of made) {
    sync.stop();
  }
  made.clear();
});

function makeSync(
  routes: Record<string, Route>,
  now = () => 0,
  extra: Partial<AspenSyncOptions> = {},
  clockStore?: ClockOffsetStore,
) {
  FakeSocket.instances = [];
  deviceNow = now;
  const store = new MemorySessionStore();
  store.save(liveSession());
  const { fetch, calls } = routedFetch(routes);
  // One device clock for both, as the offset the sync notes is the client's to apply.
  const client = new AspenClient({
    baseUrl,
    sessionStore: store,
    fetch,
    now,
    ...(clockStore === undefined ? {} : { clockStore }),
  });
  const sync = new AspenSync({
    client,
    WebSocket: FakeSocket as unknown as typeof WebSocket,
    now,
    // Reconnects and reloads after a failure then wait out no spread.
    random: () => 0,
    ...extra,
  });
  made.add(sync);
  return { sync, calls };
}

/** A `setTimeout` that runs nothing, keeping each handler and its delay for the test to run. */
function heldTimers() {
  const held: { handler: () => void; ms: number }[] = [];
  const setTimeout = ((handler: () => void, ms?: number) => {
    held.push({ handler, ms: ms ?? 0 });
    return 0;
  }) as typeof globalThis.setTimeout;
  return { held, setTimeout };
}

function busy(retryAfterSeconds: number): Response {
  return new Response(JSON.stringify({ code: "serverBusy", title: "Busy", status: 503 }), {
    status: 503,
    headers: {
      "content-type": "application/problem+json",
      "retry-after": String(retryAfterSeconds),
    },
  });
}

type ReadyFrame = Extract<ServerMessage, { type: "ready" }>;

/**
 * A `ready` as the server writes it: a first connection, with nothing left out of its replay,
 * and, unless `overrides` says otherwise, the server's clock agreeing with the device's.
 */
function ready(overrides: Partial<ReadyFrame> = {}): ReadyFrame {
  const frame: ReadyFrame = {
    type: "ready",
    userId: me.id,
    resumed: false,
    replayComplete: true,
    catchUpFollows: false,
    replayedSince: null,
    serverTime: "",
    webClientBuild: null,
    pluginCatalogue: null,
    ...overrides,
  };
  if (overrides.serverTime === undefined) {
    stampedOnSend.add(frame);
  }
  return frame;
}

/** Runs `start()` through the bootstrap and the stream's `ready` and `caughtUp`. */
async function goLive(sync: AspenSync): Promise<FakeSocket> {
  sync.start();
  expect(sync.status).toBe("bootstrapping");
  await settle();
  // The cache is usable as soon as the bootstrap lands, before the stream is up.
  expect(sync.status).toBe("connecting");
  const socket = FakeSocket.instances[0];
  if (socket === undefined) {
    throw new Error("stream did not connect after bootstrap");
  }
  socket.onopen?.();
  socket.frame(ready({ catchUpFollows: true }));
  // Not live until the replay the connection starts with has been delivered.
  expect(sync.status).toBe("connecting");
  socket.frame({ type: "caughtUp" });
  expect(sync.status).toBe("live");
  return socket;
}

describe("positionBefore", () => {
  it("is the id one less, borrowing across its groups", () => {
    expect(positionBefore("0190f0a0-0000-7000-8000-000000000010")).toBe(
      "0190f0a0-0000-7000-8000-00000000000f",
    );
    expect(positionBefore("0190f0a0-0000-7000-8000-000000000000")).toBe(
      "0190f0a0-0000-7000-7fff-ffffffffffff",
    );
  });
});

describe("AspenSync", () => {
  it("reports activity at most once a minute, and recent activity once the stream is up", async () => {
    let now = 0;
    const { sync } = makeSync(bootstrapResponses(), () => now);
    // Activity before the stream is up is reported when it comes up.
    sync.noteActivity();
    const socket = await goLive(sync);
    const activity = () => socket.sent.filter((f) => (f as { type: string }).type === "activity");
    expect(activity()).toHaveLength(1);
    now = 30_000;
    sync.noteActivity();
    expect(activity()).toHaveLength(1);
    now = 60_000;
    sync.noteActivity();
    expect(activity()).toHaveLength(2);
    // A reconnect long after the last activity does not claim the user is active.
    now = 200_000;
    socket.close();
    await settle();
    const again = FakeSocket.instances[1];
    if (again === undefined) {
      throw new Error("no reconnect attempt");
    }
    again.onopen?.();
    again.frame(ready({ resumed: true }));
    expect(again.sent.filter((f) => (f as { type: string }).type === "activity")).toHaveLength(0);
    sync.stop();
  });

  it("says the user is attending at most every refresh, that they stopped once, and again on a new connection", async () => {
    let now = 0;
    const { sync } = makeSync(bootstrapResponses(), () => now);
    // Attention before the stream is up is told when it comes up.
    sync.noteAttending();
    const socket = await goLive(sync);
    const said = (s: FakeSocket) =>
      s.sent
        .map((f) => (f as { type: string }).type)
        .filter((t) => t === "attending" || t === "stoppedAttending");
    expect(said(socket)).toEqual(["attending"]);
    now = 10_000;
    sync.noteAttending();
    expect(said(socket)).toEqual(["attending"]);
    now = 15_000;
    sync.noteAttending();
    expect(said(socket)).toEqual(["attending", "attending"]);
    sync.noteNotAttending();
    sync.noteNotAttending();
    expect(said(socket)).toEqual(["attending", "attending", "stoppedAttending"]);
    // Coming back is told at once, however soon.
    now = 16_000;
    sync.noteAttending();
    expect(said(socket)).toEqual(["attending", "attending", "stoppedAttending", "attending"]);
    // A new connection is told while the user is still attending, and not once they have left it.
    now = 40_000;
    socket.close();
    await settle();
    const again = FakeSocket.instances[1];
    if (again === undefined) {
      throw new Error("no reconnect attempt");
    }
    again.onopen?.();
    again.frame(ready({ resumed: true }));
    expect(said(again)).toEqual(["attending"]);
    now = 200_000;
    again.close();
    await settle();
    const late = FakeSocket.instances[2];
    if (late === undefined) {
      throw new Error("no second reconnect attempt");
    }
    late.onopen?.();
    late.frame(ready({ resumed: true }));
    expect(said(late)).toEqual([]);
    sync.stop();
  });

  it("says the user is typing at most every refresh, and that they stopped once", async () => {
    let now = 0;
    let values: Record<string, unknown> = {};
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        "/api/v1/users/@me/preferences": async (_, request) => {
          if (request.method === "PATCH") {
            values = { ...values, ...((await request.json()) as Record<string, unknown>) };
          }
          return json({ values, updatedAt: null });
        },
      },
      () => now,
    );
    const socket = await goLive(sync);
    const typing = () =>
      socket.sent.filter((f) => ["typing", "stoppedTyping"].includes((f as { type: string }).type));
    sync.noteTyping(general.id);
    now = TYPING_REFRESH_MS - 1;
    sync.noteTyping(general.id);
    expect(typing()).toEqual([{ type: "typing", channelId: general.id }]);
    now = TYPING_REFRESH_MS;
    sync.noteTyping(general.id);
    expect(typing()).toHaveLength(2);
    sync.stopTyping(general.id);
    sync.stopTyping(general.id);
    expect(typing()[2]).toEqual({ type: "stoppedTyping", channelId: general.id });
    expect(typing()).toHaveLength(3);
    // Turning the notices off says at once that the user stopped, and says nothing after.
    sync.noteTyping(general.id);
    await sync.preferences.set(TYPING_NOTICES, false);
    expect(typing()).toHaveLength(5);
    expect(typing()[4]).toEqual({ type: "stoppedTyping", channelId: general.id });
    now += TYPING_REFRESH_MS;
    sync.noteTyping(general.id);
    expect(typing()).toHaveLength(5);
    sync.stop();
  });

  it("sends the microphone at its volume and plays everyone under the call's", async () => {
    const { sync } = makeSync({});
    const input = vi.spyOn(sync.voice, "setInputVolume");
    const refresh = vi.spyOn(sync.voice, "refreshVolumes");
    const person = vi.spyOn(sync.voice, "setUserVolume");
    await sync.preferences.set(INPUT_VOLUME, 1.5);
    expect(input).toHaveBeenLastCalledWith(1.5);
    expect(refresh).not.toHaveBeenCalled();
    await sync.preferences.set(OUTPUT_VOLUME, 0.5);
    expect(refresh).toHaveBeenCalledTimes(1);
    await sync.setUserVolume("someone", 1.5);
    expect(person).toHaveBeenLastCalledWith("someone", 0.75);
    await sync.setStreamVolume("someone", 2);
    expect(person).toHaveBeenLastCalledWith("someone", 1, "screenAudio");
    sync.stop();
  });

  it("never tells a call that has no input volume the microphone's", async () => {
    const told: number[] = [];
    /** A call whose microphone is sent as captured, as the mobile apps' native calls are. */
    class WithoutGain extends VoiceCall {
      override readonly hasInputVolume = false;

      override setInputVolume(gain: number): void {
        told.push(gain);
      }
    }
    const { sync } = makeSync({}, () => 0, { createCall: (options) => new WithoutGain(options) });
    expect(sync.voice.hasInputVolume).toBe(false);
    await sync.preferences.set(INPUT_VOLUME, 1.5);
    const refresh = vi.spyOn(sync.voice, "refreshVolumes");
    await sync.preferences.set(OUTPUT_VOLUME, 0.5);
    expect(told).toEqual([]);
    expect(refresh).toHaveBeenCalledTimes(1);
    sync.stop();
  });

  it("tells the server which channels show typing, as they open and close", async () => {
    const { sync } = makeSync(bootstrapResponses());
    const socket = await goLive(sync);
    const viewing = () =>
      socket.sent.filter((f) => (f as { type: string }).type === "viewing") as {
        channelIds: string[];
      }[];
    const sent = viewing().length;
    const shown = sync.watchTyping(general.id);
    const again = sync.watchTyping(general.id);
    expect(viewing()[sent]).toEqual({ type: "viewing", channelIds: [general.id] });
    shown();
    expect(viewing().at(-1)).toEqual({ type: "viewing", channelIds: [general.id] });
    again();
    expect(viewing().at(-1)).toEqual({ type: "viewing", channelIds: [] });
    sync.stop();
  });

  it("shows others typing until they stop, post, run out, or the connection goes", async () => {
    let now = 0;
    const { sync } = makeSync(bootstrapResponses(), () => now);
    const socket = await goLive(sync);
    const typing = (userId: string, on: boolean) => {
      socket.frame({
        type: "ephemeral",
        event: { type: "typing", channelId: general.id, userId, typing: on },
      });
    };
    typing(bob.id, true);
    typing(me.id, true);
    expect(sync.store.typers(general.id)).toEqual([bob.id]);
    typing(bob.id, false);
    expect(sync.store.typers(general.id)).toEqual([]);
    // Someone who posts has stopped typing, whether or not they said so.
    typing(bob.id, true);
    socket.frame({
      type: "event",
      sequence: 1,
      eventId: null,
      widensAccess: null,
      event: { serverEvent: "message", type: "create", ...message(3, bob.id) },
    });
    expect(sync.store.typers(general.id)).toEqual([]);
    // Without another word, they run out (which the sync's timer asks of the store then).
    typing(bob.id, true);
    now = TYPING_EXPIRY_MS - 1;
    expect(sync.store.expireTyping(now)).toBe(TYPING_EXPIRY_MS);
    expect(sync.store.typers(general.id)).toEqual([bob.id]);
    now = TYPING_EXPIRY_MS;
    sync.store.expireTyping(now);
    expect(sync.store.typers(general.id)).toEqual([]);
    // A lost connection forgets everyone shown.
    typing(bob.id, true);
    socket.onclose?.({ code: 1006, reason: "" });
    expect(sync.store.typers(general.id)).toEqual([]);
    sync.stop();
  });

  it("watches those shown on the stream, applies what it tells, and reads all only now and then", async () => {
    let now = 0;
    const presencePolls: (() => void)[] = [];
    const { sync, calls } = makeSync(bootstrapResponses(), () => now, {
      setTimeout: ((handler: () => void, ms?: number) => {
        if (ms === PRESENCE_POLL_MS) {
          presencePolls.push(handler);
        }
        return 0;
      }) as typeof setTimeout,
    });
    const socket = await goLive(sync);
    await settle();
    const watches = () =>
      socket.sent.filter((f) => (f as { type: string }).type === "watchPresence") as {
        userIds: string[];
      }[];
    // The caller first, whose own status the user bar shows.
    expect(watches()).toEqual([{ type: "watchPresence", userIds: [me.id] }]);
    socket.frame({
      type: "ephemeral",
      event: { type: "presence", statuses: [{ id: me.id, onlineStatus: "doNotDisturb" }] },
    });
    expect(sync.store.me()?.onlineStatus).toBe("doNotDisturb");

    const reads = () => calls.filter((u) => u.pathname === "/api/v1/users/statuses").length;
    // Everyone shown is read whole only once the server says it took up whom the connection
    // watches, so a change before then is in the read and one after it is told.
    expect(reads()).toBe(0);
    socket.frame({ type: "ephemeral", event: { type: "presenceWatching" } });
    await settle();
    expect(reads()).toBe(1);
    // A later list taken up reads nothing.
    socket.frame({ type: "ephemeral", event: { type: "presenceWatching" } });
    await settle();
    expect(reads()).toBe(1);
    now = PRESENCE_POLL_MS;
    presencePolls.shift()?.();
    await settle();
    expect(reads()).toBe(1);
    now = PRESENCE_READ_MS;
    presencePolls.shift()?.();
    await settle();
    expect(reads()).toBe(2);
    sync.stop();
  });

  it("sends the watch again and reads anyway when the server never says it took it up", async () => {
    let now = 0;
    const waits: (() => void)[] = [];
    const { sync, calls } = makeSync(bootstrapResponses(), () => now, {
      setTimeout: ((handler: () => void, ms?: number) => {
        if (ms === WATCH_ACK_TIMEOUT_MS) {
          waits.push(handler);
        }
        return 0;
      }) as typeof setTimeout,
    });
    const socket = await goLive(sync);
    await settle();
    const reads = () => calls.filter((u) => u.pathname === "/api/v1/users/statuses").length;
    const watches = () =>
      socket.sent.filter((f) => (f as { type: string }).type === "watchPresence").length;
    expect(reads()).toBe(0);
    expect(watches()).toBe(1);
    expect(waits).toHaveLength(1);
    now = WATCH_ACK_TIMEOUT_MS;
    waits.shift()?.();
    await settle();
    expect(watches()).toBe(2);
    expect(reads()).toBe(1);
    sync.stop();
  });

  it("keeps a shown channel's online count current with the presence poll", async () => {
    let online = 3;
    const presencePolls: (() => void)[] = [];
    const { sync, calls } = makeSync(
      {
        ...bootstrapResponses(),
        [`/api/v1/channels/${general.id}/presence`]: () => json({ online }),
      },
      () => 0,
      {
        setTimeout: ((handler: () => void, ms?: number) => {
          if (ms === PRESENCE_POLL_MS) {
            presencePolls.push(handler);
          }
          return 0;
        }) as typeof setTimeout,
      },
    );
    const socket = await goLive(sync);
    socket.frame({ type: "ephemeral", event: { type: "presenceWatching" } });
    await settle();
    const reads = () =>
      calls.filter((u) => u.pathname === `/api/v1/channels/${general.id}/presence`).length;
    expect(reads()).toBe(0);

    const unwatch = sync.watchChannelPresence(general.id);
    // A second place showing the same channel reads nothing more.
    const unwatchAgain = sync.watchChannelPresence(general.id);
    await settle();
    expect(reads()).toBe(1);
    expect(sync.store.channelOnline(general.id)).toBe(3);

    online = 5;
    presencePolls.shift()?.();
    await settle();
    expect(reads()).toBe(2);
    expect(sync.store.channelOnline(general.id)).toBe(5);

    unwatch();
    unwatchAgain();
    presencePolls.shift()?.();
    await settle();
    expect(reads()).toBe(2);
    sync.stop();
  });

  it("views a channel whose online count is shown, and keeps what the stream told over an older read", async () => {
    let now = 0;
    const answers: (() => void)[] = [];
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        [`/api/v1/channels/${general.id}/presence`]: () =>
          new Promise<Response>((resolve) => {
            answers.push(() => {
              resolve(json({ online: 1 }));
            });
          }),
      },
      () => now,
    );
    const socket = await goLive(sync);
    const unwatch = sync.watchChannelPresence(general.id);
    const viewing = socket.sent.filter((f) => (f as { type: string }).type === "viewing");
    expect(viewing.at(-1)).toEqual({ type: "viewing", channelIds: [general.id] });
    await settle();
    now = 10;
    socket.frame({
      type: "ephemeral",
      event: { type: "channelOnline", channelId: general.id, online: 4 },
    });
    expect(sync.store.channelOnline(general.id)).toBe(4);
    // The read was sent before the stream told the count, so what it answers is older.
    expect(answers).toHaveLength(1);
    answers.shift()?.();
    await settle();
    expect(sync.store.channelOnline(general.id)).toBe(4);
    unwatch();
    expect(socket.sent.at(-1)).toEqual({ type: "viewing", channelIds: [] });
    sync.stop();
  });

  it("works a channel's mana out from when this device was told it, not the server's clock", async () => {
    // The device's clock runs two minutes ahead of the server's.
    const serverNow = Date.parse("2026-10-18T12:00:00Z");
    const deviceNow = serverNow + 120_000;
    const { sync } = makeSync(bootstrapResponses(), () => deviceNow);
    const socket = await goLive(sync);
    const frame = (level: number, at: number) => {
      socket.frame({
        type: "ephemeral",
        event: {
          type: "mana",
          channelId: general.id,
          level,
          max: 100,
          recharge: 10,
          at: new Date(at).toISOString(),
        },
      });
    };
    frame(-10_000, serverNow);
    const mana = sync.store.mana(general.id);
    expect(mana).toMatchObject({ at: deviceNow, serverAt: serverNow });
    // Just told, it has earned nothing back, where the server's stamp would read as full.
    expect(mana === undefined ? undefined : manaAt(mana, deviceNow)).toBe(-10_000);
    // Frames are still ordered by the server's stamps.
    frame(-5_000, serverNow - 1_000);
    expect(sync.store.mana(general.id)?.level).toBe(-10_000);
  });

  it("reads the caller's chosen presence at bootstrap, and sets and ends it", async () => {
    const writes: { method: string; body: unknown }[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/presence-override": async (_url, request) => {
        if (request.method === "GET") {
          return json({ presenceOverride: "away", until: null });
        }
        const body: unknown = request.method === "PUT" ? await request.json() : null;
        writes.push({ method: request.method, body });
        return request.method === "PUT"
          ? json({ presenceOverride: "doNotDisturb", until: "2099-01-01T00:00:00Z" }, 201)
          : new Response(null, { status: 204 });
      },
    });
    await goLive(sync);
    expect(sync.store.chosenPresence()).toEqual({ presenceOverride: "away", until: null });

    await sync.setChosenPresence("doNotDisturb", 900);
    expect(writes).toEqual([
      { method: "PUT", body: { presenceOverride: "doNotDisturb", durationSeconds: 900 } },
    ]);
    expect(sync.store.chosenPresence()).toEqual({
      presenceOverride: "doNotDisturb",
      until: "2099-01-01T00:00:00Z",
    });
    expect(sync.store.doNotDisturb()).toBe(true);

    await sync.setChosenPresence(null, null);
    expect(writes.at(-1)).toEqual({ method: "DELETE", body: null });
    expect(sync.store.chosenPresence()).toBeNull();
    sync.stop();
  });

  it("bootstraps from REST before connecting the stream, then applies events", async () => {
    const { sync, calls } = makeSync(bootstrapResponses());
    expect(FakeSocket.instances).toHaveLength(0);
    const socket = await goLive(sync);
    expect(calls.map((u) => u.pathname)).toEqual([
      "/api/v1/users/%40me",
      "/api/v1/users/%40me/communities",
      "/api/v1/users/@me/dms",
      "/api/v1/users/@me/admin",
      "/api/v1/users/@me/blocks",
      "/api/v1/plugins",
      "/api/v1/users/@me/held-messages",
      "/api/v1/users/@me/scheduled-messages",
      "/api/v1/users/@me/saved-messages",
      "/api/v1/users/@me/thread-follows",
      "/api/v1/users/@me/presence-override",
      "/api/v1/deployment",
      "/api/v1/users/%40me/preferences",
      // Read again at `ready`: a change to the catalogue while disconnected is told to no one.
      "/api/v1/plugins",
    ]);
    expect(sync.store.communities()).toEqual([aspen]);
    expect(sync.store.channels(aspen.id)).toEqual([general]);

    socket.frame({
      type: "event",
      sequence: 1,
      eventId: null,
      widensAccess: null,
      event: { serverEvent: "community", type: "update", id: aspen.id, name: "Aspen!" },
    });
    expect(sync.store.community(aspen.id)?.name).toBe("Aspen!");
  });

  it("reads what a deployment says a message's notification says, keeping nothing of the read", async () => {
    const [told, unworded, gone] = [message(1), message(2), message(3)];
    const { sync } = makeSync({
      [`/api/v1/messages/${told.id}`]: (url) => {
        expect(url.searchParams.get("include")).toBe("notificationTexts");
        return json({
          data: told,
          included: { notificationTexts: [{ message: told.id, text: "hi @Bob :party:" }] },
        });
      },
      // A deployment of a version that writes none ignores the name.
      [`/api/v1/messages/${unworded.id}`]: () => json({ data: unworded, included: {} }),
      [`/api/v1/messages/${gone.id}`]: () =>
        json({ code: "notFound", title: "Not found", status: 404 }, 404),
    });
    await expect(sync.notificationText(told.id)).resolves.toBe("hi @Bob :party:");
    await expect(sync.notificationText(unworded.id)).resolves.toBeUndefined();
    await expect(sync.notificationText(gone.id)).rejects.toMatchObject({ code: "notFound" });
    expect(sync.store.message(told.id)).toBeUndefined();
  });

  it("reports a failed bootstrap and can be started again", async () => {
    let attempts = 0;
    const timers = heldTimers();
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        "/api/v1/users/@me": () => {
          attempts += 1;
          return attempts === 1
            ? json({ code: "internal", title: "boom", status: 500 }, 500)
            : json(me);
        },
      },
      undefined,
      { setTimeout: timers.setTimeout },
    );
    sync.start();
    await settle();
    expect(sync.status).toBe("failed");
    expect(sync.lastError?.code).toBe("internal");
    expect(FakeSocket.instances).toHaveLength(0);
    // Tried again by itself in a while; the person need not wait for it.
    expect(timers.held).toHaveLength(1);
    await goLive(sync);
  });

  it("tells a bootstrap that retries a failed one from the first", async () => {
    let attempts = 0;
    const timers = heldTimers();
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        "/api/v1/users/@me": () => {
          attempts += 1;
          return attempts <= 2 ? busy(1) : json(me);
        },
      },
      undefined,
      { setTimeout: timers.setTimeout },
    );
    sync.start();
    expect(sync.status).toBe("bootstrapping");
    expect(sync.retrying).toBe(false);
    await settle();
    expect(sync.status).toBe("failed");
    // Tried again by itself, and failing again: each retry follows a failure.
    expect(timers.held).toHaveLength(1);
    timers.held.shift()?.handler();
    expect(sync.status).toBe("bootstrapping");
    expect(sync.retrying).toBe(true);
    await settle();
    expect(sync.status).toBe("failed");
    expect(timers.held).toHaveLength(1);
    timers.held.shift()?.handler();
    expect(sync.retrying).toBe(true);
    await settle();
    expect(attempts).toBe(3);
    // Stopped and started afresh, nothing is known: the first read again.
    sync.stop();
    sync.start();
    expect(sync.status).toBe("bootstrapping");
    expect(sync.retrying).toBe(false);
  });

  it("fails the bootstrap when a read a deployment may lack fails, and takes only a 404 as none", async () => {
    const save = { id: id(700), message: id(1001) };
    let answer = (): Response => listed([save]);
    const timers = heldTimers();
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        "/api/v1/users/@me/saved-messages": () => answer(),
      },
      undefined,
      { setTimeout: timers.setTimeout },
    );
    await goLive(sync);
    expect(sync.store.saves()).toEqual([save]);
    sync.stop();
    // Too busy to answer one read: nothing is installed as empty, and it is tried again.
    answer = () => busy(1);
    timers.held.length = 0;
    sync.start();
    await settle();
    expect(sync.status).toBe("failed");
    expect(sync.lastError?.code).toBe("serverBusy");
    expect(timers.held).toHaveLength(1);
    // A deployment without the endpoint keeps no saves.
    answer = () => json({ code: "notFound", title: "Not found", status: 404 }, 404);
    FakeSocket.instances = [];
    await goLive(sync);
    expect(sync.store.saves()).toEqual([]);
  });

  it("bootstraps again by itself after a failure that passes, no sooner than asked", async () => {
    let attempts = 0;
    const timers = heldTimers();
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        "/api/v1/users/@me": () => {
          attempts += 1;
          return attempts === 1 ? busy(5) : json(me);
        },
      },
      undefined,
      { setTimeout: timers.setTimeout, random: () => 0.5 },
    );
    sync.start();
    await settle();
    expect(sync.status).toBe("failed");
    expect(sync.lastError?.code).toBe("serverBusy");
    // Five seconds, and as long again spread: here half of it.
    expect(timers.held.map((t) => t.ms)).toEqual([7500]);
    timers.held.shift()?.handler();
    await settle();
    expect(sync.status).toBe("connecting");
    expect(FakeSocket.instances).toHaveLength(1);
  });

  it("leaves a failure that does not pass to the person", async () => {
    const timers = heldTimers();
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        "/api/v1/users/@me": () => json({ code: "unauthorized", title: "No", status: 403 }, 403),
      },
      undefined,
      { setTimeout: timers.setTimeout },
    );
    sync.start();
    await settle();
    expect(sync.status).toBe("failed");
    expect(timers.held).toHaveLength(0);
  });

  it("goes live on the open stream when a failed resync is tried again", async () => {
    let failing = false;
    const timers = heldTimers();
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        "/api/v1/users/@me": () => (failing ? busy(5) : json(me)),
      },
      undefined,
      { setTimeout: timers.setTimeout },
    );
    const socket = await goLive(sync);
    socket.frame({
      type: "event",
      sequence: 1,
      eventId: null,
      widensAccess: null,
      event: { serverEvent: "message", type: "delete", id: id(5) },
    });
    failing = true;
    timers.held.length = 0;
    socket.close();
    // The reconnect, at once here.
    expect(timers.held.map((t) => t.ms)).toEqual([0]);
    timers.held.shift()?.handler();
    await settle();
    const again = FakeSocket.instances[1];
    if (again === undefined) {
      throw new Error("no reconnect attempt");
    }
    again.onopen?.();
    again.frame(ready());
    expect(sync.status).toBe("resyncing");
    await settle();
    expect(sync.status).toBe("failed");
    failing = false;
    const reload = timers.held.find((t) => t.ms === 5000);
    expect(reload).toBeDefined();
    reload?.handler();
    await settle();
    expect(sync.status).toBe("live");
    expect(FakeSocket.instances).toHaveLength(2);
  });

  it("holds events during a resync and applies them after the re-read", async () => {
    let listings = 0;
    let release: () => void = () => undefined;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/communities": () => {
        listings += 1;
        return json({
          data: [aspen],
          included: {
            channels: [general],
            categories: [],
            users: [me],
            userCommunities: [{ community: aspen.id, user: me.id, sortIndex: 0 }],
          },
        });
      },
      "/api/v1/users/@me": () => {
        if (listings === 0) {
          return json(me);
        }
        // Second bootstrap: stall until the test releases it.
        return new Response(
          new ReadableStream({
            start(controller) {
              release = () => {
                controller.enqueue(new TextEncoder().encode(JSON.stringify(me)));
                controller.close();
              };
            },
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      },
    });
    const socket = await goLive(sync);
    socket.frame({
      type: "event",
      sequence: 1,
      eventId: null,
      widensAccess: null,
      event: { serverEvent: "message", type: "delete", id: id(5) },
    });

    // Drop and come back without the server being able to resume.
    socket.close();
    await settle();
    expect(sync.status).toBe("reconnecting");
    const again = FakeSocket.instances[1];
    if (again === undefined) {
      throw new Error("no reconnect attempt");
    }
    again.onopen?.();
    again.frame(ready());
    expect(sync.status).toBe("resyncing");

    // An event arriving mid-resync is held, not applied.
    again.frame({
      type: "event",
      sequence: 9,
      eventId: null,
      widensAccess: null,
      event: { serverEvent: "community", type: "update", id: aspen.id, name: "Renamed" },
    });
    expect(sync.store.community(aspen.id)?.name).toBe("Aspen");

    release();
    await settle();
    await settle();
    expect(sync.status).toBe("live");
    expect(sync.store.community(aspen.id)?.name).toBe("Renamed");
  });

  it("is not live after a resync whose stream dropped while it read", async () => {
    let reads = 0;
    let release: () => void = () => undefined;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me": () => {
        reads += 1;
        if (reads === 1) {
          return json(me);
        }
        // The resync's read: stall until the test releases it.
        return new Promise<Response>((resolve) => {
          release = () => {
            resolve(json(me));
          };
        });
      },
    });
    const socket = await goLive(sync);
    socket.frame({
      type: "event",
      sequence: 1,
      eventId: null,
      widensAccess: null,
      event: { serverEvent: "userResync", user: me.id },
    });
    await settle();
    expect(sync.status).toBe("resyncing");
    // The connection goes while the cache is being read again.
    socket.close();
    await settle();
    expect(sync.status).toBe("resyncing");
    release();
    await settle();
    // The cache is read, but no events arrive until the stream is back.
    expect(sync.status).toBe("reconnecting");
    const again = FakeSocket.instances[1];
    if (again === undefined) {
      throw new Error("no reconnect attempt");
    }
    again.onopen?.();
    again.frame(ready());
    // The new connection could not resume, so the cache is read once more, now on an open
    // stream.
    await settle();
    expect(sync.status).toBe("resyncing");
    release();
    await settle();
    expect(sync.status).toBe("live");
  });

  it("redoes a bootstrap that took longer than the replay window", async () => {
    let clock = 0;
    let listings = 0;
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        "/api/v1/users/@me/communities": () => {
          listings += 1;
          clock += listings === 1 ? 55_000 : 0;
          return json({ data: [aspen], included: {} });
        },
      },
      () => clock,
    );
    sync.start();
    await settle();
    const socket = FakeSocket.instances[0];
    if (socket === undefined) {
      throw new Error("stream did not connect");
    }
    socket.onopen?.();
    socket.frame(ready());
    expect(sync.status).toBe("resyncing");
    await settle();
    expect(listings).toBe(2);
    expect(sync.status).toBe("live");
  });

  it("loads message windows with authors, attachments, and polls sideloaded", async () => {
    const page = Array.from({ length: MESSAGE_PAGE_SIZE }, (_, i) => message(100 + i, bob.id));
    const { sync, calls } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/channels/${general.id}/messages`]: (url) => {
        expect(url.searchParams.get("include")).toBe(
          "authors,memberships,attachments,polls,threads,echoes,reactions,linked,warnings,annotations",
        );
        if (url.searchParams.get("before") !== null) {
          return json({ data: [message(50)], included: { users: [], attachments: [] } });
        }
        return json({ data: page, included: { users: [bob], attachments: [] } });
      },
    });
    await goLive(sync);
    await sync.loadLatest(general.id);
    expect(sync.store.user(bob.id)).toEqual(bob);
    expect(sync.store.messages(general.id)).toMatchObject({ hasOlder: true, atLatest: true });
    expect(sync.store.messages(general.id)?.ids).toHaveLength(MESSAGE_PAGE_SIZE);

    await sync.loadOlder(general.id);
    const window = sync.store.messages(general.id);
    expect(window?.ids[0]).toBe(message(50).id);
    expect(window?.hasOlder).toBe(false);
    const olderRead = calls.find((u) => u.searchParams.has("before"));
    expect(olderRead?.searchParams.get("before")).toBe(message(100).id);
  });

  it("notes the roles of a window's authors without making them its member sample", async () => {
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/channels/${general.id}/messages`]: () =>
        json({
          data: [message(1, bob.id)],
          included: {
            users: [bob],
            userCommunities: [{ community: aspen.id, user: bob.id, roles: [id(41)] }],
          },
        }),
    });
    await goLive(sync);
    await sync.loadLatest(general.id);
    expect(sync.store.memberRoles(aspen.id, bob.id)).toEqual([id(41)]);
    expect(sync.store.members(aspen.id).map((u) => u.id)).toEqual([me.id]);
    sync.stop();
  });

  it("reads the member sample again when roles shown apart change, and only then", async () => {
    const role = (n: number, hoist: boolean) => ({
      id: id(n),
      community: aspen.id,
      name: `role ${String(n)}`,
      position: n - 40,
      permissions: [],
      everyone: n === 40,
      hoist,
    });
    let sampleReads = 0;
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        "/api/v1/users/@me/communities": () =>
          json({
            data: [aspen],
            included: {
              channels: [general],
              users: [me, bob],
              userCommunities: [
                { community: aspen.id, user: me.id, sortIndex: 0 },
                { community: aspen.id, user: bob.id, roles: [] },
              ],
              roles: [role(40, false), role(41, true), role(42, false)],
            },
          }),
        [`/api/v1/communities/${aspen.id}/members`]: () => {
          sampleReads += 1;
          return json({
            data: [me, bob],
            included: {
              userCommunities: [
                { community: aspen.id, user: me.id },
                { community: aspen.id, user: bob.id, roles: [id(41)] },
              ],
            },
            nextCursor: null,
          });
        },
      },
      () => 0,
      { random: () => 0 },
    );
    const socket = await goLive(sync);
    let sequence = 0;
    const hear = async (event: ServerEvent) => {
      sequence += 1;
      socket.frame({ type: "event", sequence, eventId: null, widensAccess: null, event });
      await settle();
    };
    await hear({ serverEvent: "role", type: "update", id: id(42), name: "renamed" });
    await hear({ serverEvent: "role", type: "update", id: id(42), position: 3 });
    expect(sampleReads).toBe(0);
    await hear({ serverEvent: "role", type: "update", id: id(42), hoist: true });
    expect(sampleReads).toBe(1);
    await hear({ serverEvent: "role", type: "update", id: id(41), position: 4 });
    expect(sampleReads).toBe(2);
    await hear({
      serverEvent: "userCommunity",
      type: "update",
      community: aspen.id,
      user: bob.id,
      roles: [id(41)],
    });
    // The sample already said Bob holds that role, so nothing changed.
    expect(sampleReads).toBe(2);
    await hear({
      serverEvent: "userCommunity",
      type: "update",
      community: aspen.id,
      user: bob.id,
      roles: [id(41), id(42)],
    });
    expect(sampleReads).toBe(3);
    sync.stop();
  });

  it("takes a window's ends from what the server says lies beyond each page, not its length", async () => {
    const anchor = message(500);
    const older = Array.from({ length: HISTORY_PAGE_SIZE }, (_, i) => message(300 + i));
    const newer = Array.from({ length: HISTORY_PAGE_SIZE }, (_, i) => message(502 + i));
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/channels/${general.id}/messages`]: (url) => {
        const included = { users: [], attachments: [] };
        if (url.searchParams.has("before")) {
          // A full page that reaches the channel's oldest message.
          return json({ data: older, included, moreBefore: false, moreAfter: true });
        }
        if (url.searchParams.has("after")) {
          // A full page that reaches the channel's newest.
          return json({ data: newer, included, moreBefore: true, moreAfter: false });
        }
        if (url.searchParams.has("around")) {
          // Both sides short of the radius, with more beyond each.
          return json({
            data: [message(499), anchor, message(501)],
            included,
            moreBefore: true,
            moreAfter: true,
          });
        }
        // A latest page shorter than was asked for, with more before it.
        return json({ data: [message(551)], included, moreBefore: true, moreAfter: false });
      },
    });
    await goLive(sync);
    await sync.loadLatest(general.id);
    expect(sync.store.messages(general.id)).toMatchObject({ hasOlder: true, atLatest: true });

    await sync.loadAround(general.id, anchor.id);
    expect(sync.store.messages(general.id)).toMatchObject({ hasOlder: true, atLatest: false });

    await sync.loadOlder(general.id);
    expect(sync.store.messages(general.id)).toMatchObject({ hasOlder: false, atLatest: false });
    expect(sync.store.messages(general.id)?.ids[0]).toBe(message(300).id);

    await sync.loadNewer(general.id);
    expect(sync.store.messages(general.id)).toMatchObject({ hasOlder: false, atLatest: true });
    expect(sync.store.messages(general.id)?.ids.at(-1)).toBe(newer.at(-1)?.id);
    sync.stop();
  });

  it("takes a window's ends from its pages' lengths when the deployment does not say", async () => {
    const anchor = message(500);
    const full = (from: number) =>
      Array.from({ length: HISTORY_PAGE_SIZE }, (_, i) => message(from + i));
    let short = false;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/channels/${general.id}/messages`]: (url) => {
        const included = { users: [], attachments: [] };
        if (url.searchParams.has("before")) {
          return json({ data: short ? [message(100)] : full(300), included });
        }
        if (url.searchParams.has("after")) {
          return json({ data: short ? [message(700)] : full(502), included });
        }
        return json({
          data: [
            ...Array.from({ length: MESSAGE_AROUND_RADIUS }, (_, i) => message(400 + i)),
            anchor,
            ...Array.from({ length: MESSAGE_AROUND_RADIUS }, (_, i) => message(501 + i)),
          ],
          included,
        });
      },
    });
    await goLive(sync);
    await sync.loadAround(general.id, anchor.id);
    expect(sync.store.messages(general.id)).toMatchObject({ hasOlder: true, atLatest: false });
    // Full pages are taken to have more beyond them.
    await sync.loadOlder(general.id);
    await sync.loadNewer(general.id);
    expect(sync.store.messages(general.id)).toMatchObject({ hasOlder: true, atLatest: false });
    // Short ones are the ends.
    short = true;
    await sync.loadOlder(general.id);
    await sync.loadNewer(general.id);
    expect(sync.store.messages(general.id)).toMatchObject({ hasOlder: false, atLatest: true });
    sync.stop();
  });

  it("extends a window forwards and reaches the latest on a short page", async () => {
    const anchor = message(500);
    const around = [message(499), anchor, message(501)];
    const newer = [message(502), message(503)];
    const { sync, calls } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/channels/${general.id}/messages`]: (url) =>
        url.searchParams.has("after")
          ? json({ data: newer, included: { users: [], attachments: [] } })
          : json({ data: around, included: { users: [], attachments: [] } }),
    });
    await goLive(sync);
    await sync.loadAround(general.id, anchor.id);
    // Both sides came back short of the radius, so the window already is at the latest.
    expect(sync.store.messages(general.id)?.atLatest).toBe(true);
    sync.store.replaceWindow(general.id, around, { hasOlder: false, atLatest: false });
    await sync.loadNewer(general.id);
    expect(calls.find((u) => u.searchParams.has("after"))?.searchParams.get("after")).toBe(
      message(501).id,
    );
    expect(sync.store.messages(general.id)).toMatchObject({ atLatest: true });
    expect(sync.store.messages(general.id)?.ids.at(-1)).toBe(message(503).id);
  });

  it("marks a window loaded around an old message as not at the latest", async () => {
    const anchor = message(500);
    const around = [
      ...Array.from({ length: MESSAGE_AROUND_RADIUS }, (_, i) => message(400 + i)),
      anchor,
      ...Array.from({ length: MESSAGE_AROUND_RADIUS }, (_, i) => message(501 + i)),
    ];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/channels/${general.id}/messages`]: (url) => {
        expect(url.searchParams.get("around")).toBe(anchor.id);
        return json({ data: around, included: { users: [], attachments: [] } });
      },
    });
    await goLive(sync);
    await sync.loadAround(general.id, anchor.id);
    expect(sync.store.messages(general.id)).toMatchObject({ hasOlder: true, atLatest: false });
  });

  it("loads around a message asked for while a page of history is on its way", async () => {
    const page = Array.from({ length: MESSAGE_PAGE_SIZE }, (_, i) => message(600 + i));
    const anchor = message(100);
    let giveOlder: (response: Response) => void = () => undefined;
    const { sync, calls } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/channels/${general.id}/messages`]: (url) => {
        if (url.searchParams.has("before")) {
          return new Promise<Response>((resolve) => {
            giveOlder = resolve;
          });
        }
        // Around the anchor lie a full page of newer messages, so that read is not at the latest.
        const around = [anchor, ...page.slice(0, MESSAGE_AROUND_RADIUS)];
        return json({
          data: url.searchParams.has("around") ? around : page,
          included: { users: [], attachments: [] },
        });
      },
    });
    await goLive(sync);
    await sync.loadLatest(general.id);
    const older = sync.loadOlder(general.id);
    await settle();
    const around = sync.loadAround(general.id, anchor.id);
    await settle();
    expect(calls.some((u) => u.searchParams.has("around"))).toBe(false);
    giveOlder(json({ data: [message(599)], included: { users: [], attachments: [] } }));
    await older;
    await around;
    expect(calls.find((u) => u.searchParams.has("around"))?.searchParams.get("around")).toBe(
      anchor.id,
    );
    expect(sync.store.messages(general.id)?.ids).toEqual([
      anchor.id,
      ...page.slice(0, MESSAGE_AROUND_RADIUS).map((m) => m.id),
    ]);
    expect(sync.store.messages(general.id)?.atLatest).toBe(false);
  });

  it("loads the latest asked for after a link, both while a page of history is on its way", async () => {
    const page = Array.from({ length: MESSAGE_PAGE_SIZE }, (_, i) => message(600 + i));
    const anchor = message(100);
    let giveOlder: (response: Response) => void = () => undefined;
    const reads: string[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/channels/${general.id}/messages`]: (url) => {
        if (url.searchParams.has("before")) {
          return new Promise<Response>((resolve) => {
            giveOlder = resolve;
          });
        }
        reads.push(url.searchParams.has("around") ? "around" : "latest");
        const around = [anchor, ...page.slice(0, MESSAGE_AROUND_RADIUS)];
        return json({
          data: url.searchParams.has("around") ? around : page,
          included: { users: [], attachments: [] },
        });
      },
    });
    await goLive(sync);
    await sync.loadLatest(general.id);
    const older = sync.loadOlder(general.id);
    await settle();
    // A link is opened, then Jump to latest pressed, before the page lands.
    const around = sync.loadAround(general.id, anchor.id);
    const latest = sync.loadLatest(general.id);
    await settle();
    giveOlder(json({ data: [message(599)], included: { users: [], attachments: [] } }));
    await Promise.all([older, around, latest]);
    // Each read ran, in the order asked, and the window is the one asked for last.
    expect(reads).toEqual(["latest", "around", "latest"]);
    expect(sync.store.messages(general.id)?.atLatest).toBe(true);
    expect(sync.store.messages(general.id)?.ids).toEqual(page.map((m) => m.id));
  });

  it("fetches an unknown author once when a message event names one", async () => {
    let userReads = 0;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/users/${bob.id}`]: () => {
        userReads += 1;
        return json(bob);
      },
    });
    const socket = await goLive(sync);
    socket.frame({
      type: "event",
      sequence: 1,
      eventId: null,
      widensAccess: null,
      event: { serverEvent: "message", type: "create", ...message(1, bob.id) },
    });
    socket.frame({
      type: "event",
      sequence: 2,
      eventId: null,
      widensAccess: null,
      event: { serverEvent: "message", type: "create", ...message(2, bob.id) },
    });
    await settle();
    expect(userReads).toBe(1);
    expect(sync.store.user(bob.id)).toEqual(bob);
  });

  it("creates, lists, and revokes invites through the store", async () => {
    const invite = {
      code: "abc123",
      community: aspen.id,
      createdBy: me.id,
      createdAt: "2026-09-25T12:00:00Z",
      expiresAt: null,
    };
    let revoked = false;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/communities/${aspen.id}/invites`]: (url) =>
        url.searchParams.size === 0 && revoked ? paged([]) : paged([invite]),
      "/api/v1/invites/abc123": () => {
        revoked = true;
        return new Response(null, { status: 204 });
      },
    });
    await goLive(sync);
    await sync.loadInvites(aspen.id);
    expect(sync.store.invites(aspen.id)).toEqual([invite]);
    await sync.revokeInvite("abc123");
    expect(sync.store.invites(aspen.id)).toEqual([]);
  });

  it("looks up an invite with its community and joins", async () => {
    const cedar: Community = { id: id(12), name: "Cedar", icon: null, owner: null };
    const lobby: Channel = { ...general, id: id(40), community: cedar.id, name: "lobby" };
    const invite = {
      code: "join-me",
      community: cedar.id,
      createdBy: bob.id,
      createdAt: "2026-09-25T12:00:00Z",
      expiresAt: "2026-09-25T13:00:00Z",
    };
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        "/api/v1/invites/join-me": (url) => {
          expect(url.searchParams.get("include")).toBe("community");
          return json({ data: invite, included: { communities: [cedar] } });
        },
        [`/api/v1/communities/${cedar.id}/members/@me`]: () =>
          json({ community: cedar.id, user: me.id, sortIndex: 0 }, 201),
        [`/api/v1/communities/${cedar.id}`]: (url) => {
          expect(url.searchParams.get("include")).toBe(
            "channels,categories,members,voice,readStates,mutes,collapses,roles,notifications,emoji",
          );
          return json({
            data: cedar,
            included: {
              channels: [lobby],
              categories: [],
              users: [me, bob],
              userCommunities: [
                { community: cedar.id, user: me.id, sortIndex: 0 },
                { community: cedar.id, user: bob.id, sortIndex: 0 },
              ],
            },
          });
        },
      },
      () => Date.parse("2026-09-25T12:30:00Z"),
    );
    const socket = await goLive(sync);
    const lookup = await sync.lookupInvite("join-me");
    expect(lookup).toEqual({ invite, community: cedar, expired: false, member: false });
    // Whether it has expired is the server's clock's to say: here the device runs an hour slow.
    socket.frame(ready({ resumed: true, serverTime: "2026-09-25T13:30:00Z" }));
    expect((await sync.lookupInvite("join-me")).expired).toBe(true);
    // And here two hours fast, which alone would call the invite expired.
    socket.frame(ready({ resumed: true, serverTime: "2026-09-25T10:30:00Z" }));
    expect((await sync.lookupInvite("join-me")).expired).toBe(false);
    await sync.joinCommunity(cedar.id, "join-me");
    expect(sync.store.communities().map((c) => c.name)).toEqual(["Aspen", "Cedar"]);
    expect(sync.store.channels(cedar.id)).toEqual([lobby]);
    expect(sync.store.memberIds(cedar.id)).toEqual([me.id, bob.id]);
    expect((await sync.lookupInvite("join-me")).member).toBe(true);
  });

  it("creates a community, joins it locally, and loads its channels", async () => {
    const cedar: Community = { id: id(12), name: "Cedar", icon: null, owner: null };
    const lobby: Channel = { ...general, id: id(40), community: cedar.id, name: "lobby" };
    const { sync, calls } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/communities": () => json(cedar, 201),
      [`/api/v1/communities/${cedar.id}`]: () =>
        json({
          data: cedar,
          included: {
            channels: [lobby],
            categories: [],
            users: [me],
            userCommunities: [{ community: cedar.id, user: me.id, sortIndex: 0 }],
          },
        }),
    });
    await goLive(sync);
    expect(await sync.createCommunity("Cedar")).toEqual(cedar);
    expect(sync.store.communities().map((c) => c.name)).toEqual(["Aspen", "Cedar"]);
    expect(sync.store.channels(cedar.id)).toEqual([lobby]);
    const create = calls.find((u) => u.pathname === "/api/v1/communities");
    expect(create).toBeDefined();
  });

  it("creates a channel after the community's last sort index", async () => {
    const created: Channel = {
      id: id(41),
      community: aspen.id,
      parentCategory: null,
      name: "random",
      sortIndex: 1,
      ty: "text",
      replyCount: 0,
      recipients: [],
      lastReplyAt: null,
      parentChannel: null,
      pluginType: null,
      starterMessage: null,
    };
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/channels": () => json(created, 201),
    });
    await goLive(sync);
    const channel = await sync.createChannel(aspen.id, {
      name: "random",
      ty: "text",
      parentCategory: null,
    });
    expect(channel).toEqual(created);
    expect(sync.store.channels(aspen.id).map((c) => c.name)).toEqual(["general", "random"]);
  });

  it("creates a category after the community's last sort index", async () => {
    const created: Category = { id: id(42), community: aspen.id, name: "Work", sortIndex: 0 };
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/communities/${aspen.id}/categories`]: () => json(created, 201),
    });
    await goLive(sync);
    expect(await sync.createCategory(aspen.id, "Work")).toEqual(created);
    expect(sync.store.categories(aspen.id)).toEqual([created]);
  });

  it("edits and deletes messages, updating the window at once", async () => {
    const original = message(7);
    const edited = { ...original, content: "edited" };
    let deleted = false;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/channels/${general.id}/messages`]: () =>
        json({ data: [original], included: { users: [], attachments: [] } }),
      [`/api/v1/messages/${original.id}`]: () => {
        if (deleted) {
          return new Response(null, { status: 204 });
        }
        deleted = true;
        return json(edited);
      },
    });
    const socket = await goLive(sync);
    await sync.loadLatest(general.id);
    expect(await sync.editMessage(original.id, "edited")).toEqual({
      kind: "edited",
      message: edited,
    });
    // The response is not written to the cache; the update event is what changes it.
    expect(sync.store.message(original.id)?.content).toBe(original.content);
    socket.frame({
      type: "event",
      sequence: 5,
      eventId: null,
      widensAccess: null,
      event: { serverEvent: "message", type: "update", id: original.id, content: "edited" },
    });
    expect(sync.store.message(original.id)?.content).toBe("edited");
    expect(sync.store.messages(general.id)?.ids).toEqual([original.id]);
    await sync.deleteMessage(original.id);
    expect(sync.store.message(original.id)).toBeUndefined();
    expect(sync.store.messages(general.id)?.ids).toEqual([]);
  });

  it("keeps an edit a busy channel holds, and lets it go when cancelled", async () => {
    const original = message(8);
    const held = {
      id: id(81),
      channelId: general.id,
      content: "a much longer edit",
      attachments: [],
      echoToParent: false,
      heldAt: "2026-10-18T12:00:00Z",
      waiting: "mana",
      kind: "edit",
      target: original.id,
    };
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/messages/${original.id}`]: () => json(held, 202),
      [`/api/v1/users/@me/held-messages/${held.id}`]: () => new Response(null, { status: 204 }),
    });
    await goLive(sync);
    expect(await sync.editMessage(original.id, "a much longer edit")).toEqual({
      kind: "held",
      held,
    });
    expect(sync.store.heldMessage(held.id)?.message).toEqual(held);
    await sync.cancelHeld(held.id);
    expect(sync.store.heldMessage(held.id)).toBeUndefined();
  });

  it("keeps what is scheduled for later as the stream tells it, until it is posted", async () => {
    const scheduled = {
      id: id(82),
      channelId: general.id,
      content: "good morning",
      attachments: [],
      replyTo: null,
      tagReplied: false,
      sendAt: "2026-11-06T09:00:00Z",
      status: "scheduled" as const,
      failure: null,
    };
    const earlier = { ...scheduled, id: id(83), sendAt: "2026-11-05T18:00:00Z" };
    const requests: { method: string; path: string; body: unknown }[] = [];
    const note = async (url: URL, request: Request) => {
      const text = await request.text();
      requests.push({
        method: request.method,
        path: url.pathname,
        body: text === "" ? null : (JSON.parse(text) as unknown),
      });
    };
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/scheduled-messages": () => listed([earlier]),
      [`/api/v1/channels/${general.id}/scheduled-messages`]: async (url, request) => {
        await note(url, request);
        return json(scheduled, 201);
      },
      [`/api/v1/users/@me/scheduled-messages/${scheduled.id}`]: async (url, request) => {
        await note(url, request);
        return json({ ...scheduled, sendAt: "2026-11-07T09:00:00Z" });
      },
      [`/api/v1/users/@me/scheduled-messages/${scheduled.id}/send`]: async (url, request) => {
        await note(url, request);
        return json(scheduled);
      },
      [`/api/v1/users/@me/scheduled-messages/${earlier.id}`]: async (url, request) => {
        await note(url, request);
        return new Response(null, { status: 204 });
      },
    });
    const socket = await goLive(sync);
    // What the bootstrap read is held, and what is scheduled joins it in the order due.
    expect(sync.store.scheduledMessages(general.id)).toEqual([earlier]);
    const sendAt = new Date("2026-11-06T09:00:00Z");
    await sync.scheduleMessage(general.id, "good morning", [], sendAt, {
      reply: { to: id(1001), tag: false },
    });
    expect(requests.at(-1)?.body).toEqual({
      content: "good morning",
      attachments: [],
      sendAt: "2026-11-06T09:00:00.000Z",
      replyTo: id(1001),
      tagReplied: false,
    });
    expect(sync.store.scheduledMessages(general.id)).toEqual([earlier, scheduled]);

    // Another time is asked for, and held only once the stream says so.
    await sync.rescheduleMessage(scheduled.id, new Date("2026-11-07T09:00:00Z"));
    expect(requests.at(-1)).toEqual({
      method: "PATCH",
      path: `/api/v1/users/@me/scheduled-messages/${scheduled.id}`,
      body: { sendAt: "2026-11-07T09:00:00.000Z" },
    });
    expect(sync.store.scheduledMessage(scheduled.id)?.sendAt).toBe(scheduled.sendAt);
    socket.frame({
      type: "event",
      sequence: 5,
      eventId: null,
      widensAccess: null,
      event: {
        serverEvent: "scheduledMessageChanged",
        scheduled: { ...scheduled, sendAt: "2026-11-07T09:00:00Z" },
      },
    });
    expect(sync.store.scheduledMessage(scheduled.id)?.sendAt).toBe("2026-11-07T09:00:00Z");

    // Its time comes in a busy channel, then it fails, and each is told whole.
    socket.frame({
      type: "event",
      sequence: 6,
      eventId: null,
      widensAccess: null,
      event: {
        serverEvent: "scheduledMessageChanged",
        scheduled: { ...scheduled, status: "waitingForMana" },
      },
    });
    expect(sync.store.scheduledMessage(scheduled.id)?.status).toBe("waitingForMana");
    socket.frame({
      type: "event",
      sequence: 7,
      eventId: null,
      widensAccess: null,
      event: {
        serverEvent: "scheduledMessageChanged",
        scheduled: { ...scheduled, status: "failed", failure: "You can no longer post here." },
      },
    });
    expect(sync.store.scheduledMessage(scheduled.id)).toMatchObject({
      status: "failed",
      failure: "You can no longer post here.",
    });

    // Sent now, it leaves when the stream says it was posted.
    await sync.sendScheduledNow(scheduled.id);
    expect(requests.at(-1)?.method).toBe("POST");
    expect(sync.store.scheduledMessage(scheduled.id)).toBeDefined();
    socket.frame({
      type: "event",
      sequence: 8,
      eventId: null,
      widensAccess: null,
      event: {
        serverEvent: "heldMessagePosted",
        held: scheduled.id,
        channel: general.id,
        message: id(1009),
      },
    });
    expect(sync.store.scheduledMessages(general.id)).toEqual([earlier]);
    // A response that arrives after its posting was told does not bring it back.
    sync.store.fillScheduledMessage(scheduled);
    expect(sync.store.scheduledMessage(scheduled.id)).toBeUndefined();

    // Deleted here, it is let go at once.
    await sync.deleteScheduled(earlier.id);
    expect(requests.at(-1)).toEqual({
      method: "DELETE",
      path: `/api/v1/users/@me/scheduled-messages/${earlier.id}`,
      body: null,
    });
    expect(sync.store.scheduledMessages(general.id)).toEqual([]);
  });

  it("lets a scheduled message go when another device deletes it or the server drops it", async () => {
    const scheduled = {
      id: id(84),
      channelId: general.id,
      content: "later",
      attachments: [],
      replyTo: null,
      tagReplied: false,
      sendAt: "2026-11-06T09:00:00Z",
      status: "scheduled",
      failure: null,
    };
    const dropped = { ...scheduled, id: id(85) };
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/scheduled-messages": () => listed([scheduled, dropped]),
    });
    const socket = await goLive(sync);
    socket.frame({
      type: "event",
      sequence: 5,
      eventId: null,
      widensAccess: null,
      event: { serverEvent: "heldMessageCancelled", held: scheduled.id, channel: general.id },
    });
    expect(sync.store.scheduledMessages(general.id)).toEqual([dropped]);
    socket.frame({
      type: "event",
      sequence: 6,
      eventId: null,
      widensAccess: null,
      event: {
        serverEvent: "heldMessageFailed",
        held: dropped.id,
        channel: general.id,
        detail: "You can no longer post here, so this was not posted.",
      },
    });
    expect(sync.store.scheduledMessages(general.id)).toEqual([]);
    // It was never among the messages held for their previews, so nothing waits to be resent.
    expect(sync.store.heldMessages(general.id)).toEqual([]);
  });

  it("takes a scheduled message back with its files' records, deleting it there", async () => {
    const file = {
      id: id(901),
      fileName: "plan.txt",
      mimeType: "text/plain",
      downloadUrl: "https://files.test/attachments/901",
    };
    const scheduled = {
      id: id(86),
      channelId: general.id,
      content: "see the plan",
      attachments: [file.id],
      replyTo: null,
      tagReplied: false,
      sendAt: "2026-11-06T09:00:00Z",
      status: "failed",
      failure: "No.",
    };
    const methods: string[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/scheduled-messages": () => listed([scheduled]),
      [`/api/v1/users/@me/scheduled-messages/${scheduled.id}`]: (url, request) => {
        methods.push(request.method);
        if (request.method === "DELETE") {
          return new Response(null, { status: 204 });
        }
        expect(url.searchParams.get("include")).toBe("attachments");
        return json({ data: scheduled, included: { attachments: [file] } });
      },
    });
    await goLive(sync);
    expect(await sync.unschedule(scheduled.id)).toEqual({ scheduled, attachments: [file] });
    expect(methods).toEqual(["GET", "DELETE"]);
    expect(sync.store.scheduledMessages(general.id)).toEqual([]);
  });

  it("uploads an attachment in two phases and caches the record", async () => {
    const record = {
      id: id(900),
      fileName: "note.txt",
      mimeType: "text/plain",
      downloadUrl: "https://files.test/attachments/900",
    };
    const uploads: { url: string; method: string; type: string | null; body: string }[] = [];
    const reservations: unknown[] = [];
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        "/api/v1/attachments": async (_url, request) => {
          const reservation = (await request.json()) as { mimeType: string };
          reservations.push(reservation);
          return json(
            {
              id: record.id,
              uploadUrl: "https://store.test/put/900?sig=1",
              expiresAt: "2026-09-25T13:00:00Z",
              // A page is uploaded as a file to save; a deployment that predates the field
              // leaves it out for everything else.
              ...(reservation.mimeType === "text/html"
                ? { contentType: "application/octet-stream" }
                : {}),
            },
            201,
          );
        },
        [`/api/v1/attachments/${record.id}/confirm`]: () => json(record),
      },
      undefined,
      {
        uploadFetch: async (input, init) => {
          const request = new Request(input, init);
          uploads.push({
            url: request.url,
            method: request.method,
            type: request.headers.get("content-type"),
            body: await request.text(),
          });
          return new Response(null, { status: 200 });
        },
      },
    );
    await goLive(sync);
    const upload = (file: File, size?: { width: number; height: number }) =>
      sync.uploads.settled(sync.uploads.add(file, size).key);
    const file = new File(["hello"], "note.txt", { type: "text/plain" });
    expect(await upload(file)).toEqual(record);
    expect(uploads).toEqual([
      { url: "https://store.test/put/900?sig=1", method: "PUT", type: "text/plain", body: "hello" },
    ]);
    expect(sync.store.attachment(record.id)).toEqual(record);
    // A picture's size goes with its reservation; a file that is no picture has none.
    await upload(new File(["png"], "pic.png", { type: "image/png" }), { width: 640, height: 480 });
    expect(reservations).toEqual([
      { fileName: "note.txt", mimeType: "text/plain", byteSize: 5 },
      { fileName: "pic.png", mimeType: "image/png", byteSize: 3, width: 640, height: 480 },
    ]);
    // The upload is sent as the type the deployment signed its URL for.
    await upload(new File(["<p>hi</p>"], "page.html", { type: "text/html" }));
    expect(uploads.at(-1)?.type).toBe("application/octet-stream");
  });

  it("fetches an attachment record a message names but the cache lacks, once", async () => {
    const record = {
      id: id(901),
      fileName: "pic.png",
      mimeType: "image/png",
      downloadUrl: "https://files.test/attachments/901",
    };
    let reads = 0;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/attachments/${record.id}`]: () => {
        reads += 1;
        return json(record);
      },
    });
    await goLive(sync);
    sync.ensureAttachment(record.id);
    sync.ensureAttachment(record.id);
    await settle();
    expect(reads).toBe(1);
    expect(sync.store.attachment(record.id)).toEqual(record);
  });

  it("takes a record as missing only on the server's own notFound", async () => {
    let answer = (): Response => new Response("Not Found", { status: 404 });
    let reads = 0;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/icons/${id(902)}`]: () => {
        reads += 1;
        return answer();
      },
    });
    await goLive(sync);
    sync.ensureIcon(id(902));
    await settle();
    // A 404 that is not the API's says nothing of the icon, so it is asked for again.
    expect(sync.store.missing("icon", id(902))).toBe(false);
    answer = () => json({ code: "notFound", title: "Not found", status: 404 }, 404);
    sync.ensureIcon(id(902));
    await settle();
    expect(sync.store.missing("icon", id(902))).toBe(true);
    sync.ensureIcon(id(902));
    await settle();
    expect(reads).toBe(2);
  });

  it("adds and removes the caller's reaction, updating the cache at once", async () => {
    const target = message(3);
    let removed = false;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/channels/${general.id}/messages`]: () =>
        json({ data: [target], included: { users: [], attachments: [] } }),
      [`/api/v1/messages/${target.id}/reactions/👍/@me`]: () => {
        if (removed) {
          return new Response(null, { status: 204 });
        }
        removed = true;
        return json({ messageId: target.id, emoji: "👍", userId: me.id }, 201);
      },
    });
    await goLive(sync);
    await sync.loadLatest(general.id);
    await sync.addReaction(target.id, "👍");
    expect(sync.store.reactions(target.id).get("👍")).toEqual({
      count: 1,
      me: true,
      users: [me.id],
    });
    await sync.removeReaction(target.id, "👍");
    expect(sync.store.reactions(target.id).size).toBe(0);
  });

  it("blocks someone and reads again what the server counts without them", async () => {
    const bob = id(2);
    const target = message(3);
    const blocks: string[] = [];
    const routes = bootstrapResponses();
    const bootstrapCommunities = routes["/api/v1/users/@me/communities"];
    if (bootstrapCommunities === undefined) {
      throw new Error("the bootstrap reads the community list");
    }
    const { sync } = makeSync({
      ...routes,
      "/api/v1/users/@me/communities": (url) =>
        url.searchParams.get("include") === "readStates"
          ? json({
              data: [aspen],
              included: {
                readStates: [
                  { channel: general.id, lastRead: id(1000), lastMessage: null, mentions: 0 },
                ],
              },
            })
          : bootstrapCommunities(url),
      [`/api/v1/channels/${general.id}/messages`]: (url) =>
        url.searchParams.get("around") === null
          ? json({
              data: [target],
              included: {
                users: [],
                attachments: [],
                reactions: [
                  { messageId: target.id, emoji: "👍", count: 1, me: false, users: [bob] },
                ],
              },
            })
          : json({ data: [target], included: { reactions: [] } }),
      [`/api/v1/users/@me/blocks/${bob}`]: (_url, request) => {
        blocks.push(request.method);
        return request.method === "PUT"
          ? json({ user: bob, createdAt: "2026-09-28T12:00:00Z" }, 201)
          : new Response(null, { status: 204 });
      },
    });
    await goLive(sync);
    await sync.loadLatest(general.id);
    expect(sync.store.unread(general.id)).toBe(true);
    expect(sync.store.reactions(target.id).size).toBe(1);
    await sync.blockUser(bob);
    await settle();
    expect(sync.store.blocked(bob)).toBe(true);
    expect(sync.store.unread(general.id)).toBe(false);
    expect(sync.store.reactions(target.id).size).toBe(0);
    await sync.unblockUser(bob);
    expect(sync.store.blocked(bob)).toBe(false);
    expect(blocks).toEqual(["PUT", "DELETE"]);
  });

  it("reads a long window's reactions again in as many reads as the server's cap takes", async () => {
    const bob = id(2);
    const carol = id(3);
    const held = Array.from({ length: 250 }, (_, n) => message(n));
    const summaries = (users: string[]) =>
      held.map((m) => ({ messageId: m.id, emoji: "👍", count: users.length, me: false, users }));
    const asked: number[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/communities": (url) =>
        url.searchParams.get("include") === "readStates"
          ? json({ data: [aspen], included: { readStates: [] } })
          : json({ data: [aspen], included: { channels: [general], users: [me] } }),
      [`/api/v1/channels/${general.id}/messages`]: (url) => {
        const around = url.searchParams.get("around");
        if (around === null) {
          return json({
            data: held,
            included: { users: [], attachments: [], reactions: summaries([bob, carol]) },
          });
        }
        // As the server answers: a limit over its most is refused, and each side is capped.
        const limit = Number(url.searchParams.get("limit"));
        asked.push(limit);
        if (limit > limits.messagesPerRead) {
          return json({ code: "validation", title: "Invalid", status: 400 }, 400);
        }
        const radius = Math.min(limit, AROUND_RADIUS_MAX);
        const at = held.findIndex((m) => m.id === around);
        const data = held.slice(Math.max(at - radius, 0), at + radius + 1);
        const returned = new Set(data.map((m) => m.id));
        return json({
          data,
          included: { reactions: summaries([carol]).filter((r) => returned.has(r.messageId)) },
        });
      },
      [`/api/v1/users/@me/blocks/${bob}`]: () =>
        json({ user: bob, createdAt: "2026-09-28T12:00:00Z" }, 201),
    });
    await goLive(sync);
    await sync.loadLatest(general.id);
    expect(sync.store.messages(general.id)?.ids).toHaveLength(held.length);
    await sync.blockUser(bob);
    await settle();
    expect(asked.sort((a, b) => a - b)).toEqual([24, AROUND_RADIUS_MAX]);
    // Every message, the window's ends among them, counts carol's reaction and not bob's.
    for (const m of held) {
      expect(sync.store.reactions(m.id).get("👍")?.users).toEqual([carol]);
    }
  });

  it("opens polls, votes, and fetches a poll on demand with the caller's votes", async () => {
    const lunch = {
      id: id(3001),
      channelId: general.id,
      messageId: id(1001),
      createdBy: me.id,
      createdAt: "2026-09-25T12:00:00Z",
      closesAt: "2026-09-25T13:00:00Z",
      closedAt: null,
      question: "Lunch?",
      options: [{ label: "Pizza", emoji: "🍕" }, { label: "Sushi" }],
      multipleChoice: false,
      allowWriteIns: true,
      writeIns: [],
      anonymous: true,
      results: [
        { count: 0, voters: null },
        { count: 0, voters: null },
      ],
    };
    const other = { ...lunch, id: id(3002), messageId: id(1002) };
    const votes: string[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/channels/${general.id}/polls`]: () => json(lunch, 201),
      [`/api/v1/polls/${lunch.id}/votes/1/@me`]: () => {
        votes.push("put");
        return json({ ...lunch, results: [{ count: 0 }, { count: 1 }] }, 201);
      },
      [`/api/v1/polls/${lunch.id}/votes/0/@me`]: () => {
        votes.push("delete");
        return new Response(null, { status: 204 });
      },
      [`/api/v1/polls/${other.id}`]: (url) => {
        expect(url.searchParams.get("include")).toBe("votes");
        return json({ data: other, included: { pollVotes: [{ poll: other.id, option: 0 }] } });
      },
    });
    await goLive(sync);
    const created = await sync.createPoll(general.id, {
      question: "Lunch?",
      options: [{ label: "Pizza", emoji: "🍕" }, { label: "Sushi" }],
      multipleChoice: false,
      anonymous: true,
      allowWriteIns: true,
      durationSeconds: 3600,
    });
    expect(created).toEqual({ kind: "posted", poll: lunch });
    expect(sync.store.poll(lunch.id)).toEqual(lunch);

    await sync.vote(lunch.id, 1);
    expect(Array.from(sync.store.myVotes(lunch.id))).toEqual([1]);
    // The tally is left to the event the server published before answering.
    expect(sync.store.poll(lunch.id)?.results[1]?.count).toBe(0);
    await sync.unvote(lunch.id, 0);
    expect(votes).toEqual(["put", "delete"]);

    sync.ensurePoll(other.id);
    sync.ensurePoll(other.id);
    await settle();
    expect(sync.store.poll(other.id)).toEqual(other);
    expect(Array.from(sync.store.myVotes(other.id))).toEqual([0]);
  });

  it("writes in an answer, or votes for the one the poll already has, and removes it", async () => {
    const lunch = {
      id: id(3001),
      channelId: general.id,
      messageId: id(1001),
      createdBy: me.id,
      createdAt: "2026-09-25T12:00:00Z",
      closesAt: "2026-09-25T13:00:00Z",
      closedAt: null,
      question: "Lunch?",
      options: [{ label: "Pizza" }, { label: "Sushi" }],
      multipleChoice: false,
      allowWriteIns: true,
      writeIns: [],
      anonymous: true,
      results: [
        { count: 0, voters: null },
        { count: 0, voters: null },
      ],
    };
    // The first answer is new; the second matches one the poll already has.
    const answers = [json({ option: 2, poll: lunch }, 201), json({ option: 0, poll: lunch }, 200)];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/polls/${lunch.id}/write-ins`]: () => answers.shift() ?? json({}, 500),
      [`/api/v1/polls/${lunch.id}/write-ins/2`]: () => new Response(null, { status: 204 }),
    });
    await goLive(sync);
    sync.store.addPoll(lunch);

    expect(await sync.writeIn(lunch.id, "Tacos")).toBe(2);
    expect(Array.from(sync.store.myWriteIns(lunch.id))).toEqual([2]);
    expect(Array.from(sync.store.myVotes(lunch.id))).toEqual([2]);

    // The poll already had it: a vote, not a write-in of the caller's.
    expect(await sync.writeIn(lunch.id, "pizza")).toBe(0);
    expect(Array.from(sync.store.myWriteIns(lunch.id))).toEqual([2]);
    expect(Array.from(sync.store.myVotes(lunch.id))).toEqual([0]);

    await sync.removeWriteIn(lunch.id, 2);
    expect(Array.from(sync.store.myWriteIns(lunch.id))).toEqual([]);
  });

  it("searches a community's members without making them its member sample", async () => {
    const queries: URLSearchParams[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/communities/${aspen.id}/members`]: (url) => {
        queries.push(url.searchParams);
        return json({
          data: [bob],
          included: {
            userCommunities: [{ community: aspen.id, user: bob.id, sortIndex: 0, roles: [id(41)] }],
          },
          nextCursor: null,
        });
      },
    });
    await goLive(sync);
    const found = await sync.searchMembers(aspen.id, "bo");
    expect(found.data.map((u) => u.id)).toEqual([bob.id]);
    expect(found.nextCursor).toBeNull();
    expect(queries[0]?.get("filter[name]")).toBe("bo");
    expect(queries[0]?.get("limit")).toBe(String(MEMBER_SEARCH_PAGE));
    expect(queries[0]?.has("cursor")).toBe(false);
    expect(sync.store.user(bob.id)).toEqual(bob);
    expect(sync.store.memberRoles(aspen.id, bob.id)).toEqual([id(41)]);
    // The sample is still the community read's.
    expect(sync.store.members(aspen.id).map((u) => u.id)).toEqual([me.id]);
    sync.stop();
  });

  // Lists of people read by cursor. Each stub answers one person a page, far fewer than the
  // page asked for, with a cursor until the last: whether another page follows is the
  // cursor's to say.
  const cursorReads: {
    name: string;
    path: string;
    limit: number;
    read: (sync: AspenSync, cursor?: string) => Promise<UserPage>;
  }[] = [
    {
      name: "an emoji's reactors",
      path: `/api/v1/messages/${id(1003)}/reactions/👍`,
      limit: REACTORS_PAGE,
      read: (sync, cursor) => sync.loadReactors(id(1003), "👍", cursor),
    },
    {
      name: "an answer's voters",
      path: `/api/v1/polls/${id(900)}/votes/1`,
      limit: VOTERS_PAGE,
      read: (sync, cursor) => sync.loadVoters(id(900), 1, cursor),
    },
    {
      name: "a member search",
      path: `/api/v1/communities/${aspen.id}/members`,
      limit: MEMBER_SEARCH_PAGE,
      read: (sync, cursor) => sync.searchMembers(aspen.id, "o", cursor),
    },
  ];
  it.each(cursorReads)(
    "pages $name by the cursor each answer gives, to the answer without one",
    async ({ path, limit, read }) => {
      const pages: Record<string, { data: User[]; nextCursor: string | null }> = {
        "": { data: [me], nextCursor: "after-me" },
        "after-me": { data: [bob], nextCursor: null },
      };
      const queries: URLSearchParams[] = [];
      const { sync } = makeSync({
        ...bootstrapResponses(),
        [path]: (url) => {
          queries.push(url.searchParams);
          const page = pages[url.searchParams.get("cursor") ?? ""];
          return page === undefined
            ? json({ code: "validation", title: "Not a cursor", status: 400 }, 400)
            : json({ ...page, included: { userCommunities: [] } });
        },
      });
      await goLive(sync);

      const first = await read(sync);
      expect(first.data.map((u) => u.id)).toEqual([me.id]);
      // One person where many were asked for, and another page follows all the same.
      expect(first.data.length).toBeLessThan(limit);
      expect(first.nextCursor).toBe("after-me");
      expect(queries[0]?.get("limit")).toBe(String(limit));
      expect(queries[0]?.has("cursor")).toBe(false);

      const second = await read(sync, first.nextCursor ?? undefined);
      expect(second.data.map((u) => u.id)).toEqual([bob.id]);
      expect(second.nextCursor).toBeNull();
      expect(queries[1]?.get("cursor")).toBe("after-me");
      expect(queries[1]?.get("limit")).toBe(String(limit));
      // The cursor is all that says where the page begins.
      expect(queries.every((query) => !query.has("after"))).toBe(true);
      expect(sync.store.user(bob.id)).toEqual(bob);

      await expect(read(sync, "garbage")).rejects.toMatchObject({
        problem: { code: "validation" },
      });
      sync.stop();
    },
  );

  // A community's lists the store holds a page at a time. Each stub answers one record a page,
  // far fewer than the page asked for, with a cursor until the last.
  const ban = (user: string) => ({
    community: aspen.id,
    user,
    reason: null,
    bannedBy: me.id,
    bannedAt: "2026-09-25T12:00:00Z",
    until: null,
  });
  const voiceMute = (user: string) => ({
    community: aspen.id,
    user,
    mutedBy: me.id,
    mutedAt: "2026-09-25T12:00:00Z",
  });
  const invite = (code: string, createdAt: string) => ({
    code,
    community: aspen.id,
    createdBy: me.id,
    createdAt,
    expiresAt: null,
  });
  const storedLists: {
    name: string;
    path: string;
    topic: string;
    records: [unknown, unknown];
    load: (sync: AspenSync, more?: boolean) => Promise<void>;
    held: (sync: AspenSync) => number;
  }[] = [
    {
      name: "a community's bans",
      path: `/api/v1/communities/${aspen.id}/bans`,
      topic: `bans:${aspen.id}`,
      records: [ban(bob.id), ban(id(3))],
      load: (sync, more) => sync.loadBans(aspen.id, more),
      held: (sync) => sync.store.bans(aspen.id)?.length ?? 0,
    },
    {
      name: "a community's server mutes",
      path: `/api/v1/communities/${aspen.id}/voice-mutes`,
      topic: `voiceMutes:${aspen.id}`,
      records: [voiceMute(bob.id), voiceMute(id(3))],
      load: (sync, more) => sync.loadVoiceMutes(aspen.id, more),
      held: (sync) => sync.store.voiceMutes(aspen.id)?.length ?? 0,
    },
    {
      name: "a community's invites",
      path: `/api/v1/communities/${aspen.id}/invites`,
      topic: `invites:${aspen.id}`,
      records: [invite("newer", "2026-09-25T12:00:00Z"), invite("older", "2026-09-24T12:00:00Z")],
      load: (sync, more) => sync.loadInvites(aspen.id, more),
      held: (sync) => sync.store.invites(aspen.id).length,
    },
  ];
  it.each(storedLists)(
    "pages $name by the cursor each answer gives, to the answer without one",
    async ({ path, topic, records, load, held }) => {
      const pages: Record<string, { data: unknown[]; nextCursor: string | null }> = {
        "": { data: [records[0]], nextCursor: "after-first" },
        "after-first": { data: [records[1]], nextCursor: null },
      };
      const queries: URLSearchParams[] = [];
      const { sync } = makeSync({
        ...bootstrapResponses(),
        [path]: (url) => {
          queries.push(url.searchParams);
          const page = pages[url.searchParams.get("cursor") ?? ""];
          return page === undefined
            ? json({ code: "validation", title: "Not a cursor", status: 400 }, 400)
            : json(page);
        },
      });
      await goLive(sync);

      // More is not asked for before there is a first page to follow.
      await load(sync, true);
      expect(queries).toHaveLength(0);

      await load(sync);
      // One record where a hundred were asked for, and another page follows all the same.
      expect(held(sync)).toBe(1);
      expect(sync.store.listComplete(topic)).toBe(false);
      expect(queries[0]?.get("limit")).toBe(String(LIST_PAGE));
      expect(queries[0]?.has("cursor")).toBe(false);

      await load(sync, true);
      expect(held(sync)).toBe(2);
      expect(sync.store.listComplete(topic)).toBe(true);
      expect(queries[1]?.get("cursor")).toBe("after-first");
      // The cursor is all that says where the page begins.
      expect(queries.every((query) => !query.has("before") && !query.has("after"))).toBe(true);

      // The last answer gave no cursor, so there is nothing more to ask for.
      await load(sync, true);
      expect(queries).toHaveLength(2);
      sync.stop();
    },
  );

  it("takes a full page without a cursor as the last", async () => {
    const full = Array.from({ length: LIST_PAGE }, (_, n) => ban(id(5000 + n)));
    let reads = 0;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/communities/${aspen.id}/bans`]: () => {
        reads += 1;
        return paged(full);
      },
    });
    await goLive(sync);
    await sync.loadBans(aspen.id);
    expect(sync.store.bans(aspen.id)).toHaveLength(LIST_PAGE);
    expect(sync.store.listComplete(`bans:${aspen.id}`)).toBe(true);
    await sync.loadBans(aspen.id, true);
    expect(reads).toBe(1);
    sync.stop();
  });

  it("reads every held message at bootstrap, a page after each cursor", async () => {
    const held = (n: number) => ({
      id: id(80 + n),
      channelId: general.id,
      content: `held ${String(n)}`,
      attachments: [],
      echoToParent: false,
      heldAt: "2026-10-18T12:00:00Z",
      waiting: "mana",
      kind: "message",
      target: null,
    });
    const pages: Record<string, Response> = {
      "": paged([held(1)], "after-1"),
      // An empty page with a cursor is not the end either.
      "after-1": paged([], "after-nothing"),
      "after-nothing": paged([held(2)]),
    };
    const queries: URLSearchParams[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/held-messages": (url) => {
        queries.push(url.searchParams);
        return pages[url.searchParams.get("cursor") ?? ""] ?? json({ code: "validation" }, 400);
      },
    });
    await goLive(sync);
    expect(queries.map((query) => query.get("cursor"))).toEqual([null, "after-1", "after-nothing"]);
    expect(queries.every((query) => !query.has("after"))).toBe(true);
    expect(sync.store.heldMessage(id(81))).toBeDefined();
    expect(sync.store.heldMessage(id(82))).toBeDefined();
    sync.stop();
  });

  it("stops reading held messages at an answer that says nothing of a cursor", async () => {
    let reads = 0;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/held-messages": () => {
        reads += 1;
        return listed([]);
      },
    });
    await goLive(sync);
    expect(reads).toBe(1);
    sync.stop();
  });

  it("pages the DM list by the cursor each answer gives, to the answer without one", async () => {
    const dm = (n: number): Channel => ({
      ...general,
      id: id(50 + n),
      community: null,
      name: "",
      ty: "dm",
      recipients: [me.id, bob.id],
    });
    const pages: Record<string, { data: Channel[]; nextCursor: string | null }> = {
      "": { data: [dm(1)], nextCursor: "after-1" },
      "after-1": { data: [dm(2)], nextCursor: null },
    };
    const queries: URLSearchParams[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/dms": (url) => {
        queries.push(url.searchParams);
        const page = pages[url.searchParams.get("cursor") ?? ""];
        return page === undefined
          ? json({ code: "validation", title: "Not a cursor", status: 400 }, 400)
          : json({ ...page, included: { users: [me, bob] } });
      },
    });
    await goLive(sync);
    // One DM where a hundred were asked for, and another page follows all the same.
    expect(sync.store.dms().map((c) => c.id)).toEqual([dm(1).id]);
    expect(sync.store.dmsComplete()).toBe(false);

    await sync.loadMoreDms();
    expect(sync.store.dms().map((c) => c.id)).toEqual([dm(1).id, dm(2).id]);
    expect(sync.store.dmsComplete()).toBe(true);
    expect(queries[1]?.get("cursor")).toBe("after-1");
    expect(queries.every((query) => !query.has("before"))).toBe(true);

    await sync.loadMoreDms();
    expect(queries).toHaveLength(2);
    sync.stop();
  });

  it("pages saved messages by the cursor each answer gives, to the answer without one", async () => {
    const pages: Record<string, { data: Message[]; nextCursor: string | null }> = {
      "": { data: [message(1)], nextCursor: "after-1" },
      "after-1": { data: [message(2)], nextCursor: null },
    };
    const queries: URLSearchParams[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/saved-messages/messages": (url) => {
        queries.push(url.searchParams);
        const page = pages[url.searchParams.get("cursor") ?? ""];
        return page === undefined
          ? json({ code: "validation", title: "Not a cursor", status: 400 }, 400)
          : json({ ...page, included: {} });
      },
    });
    await goLive(sync);
    const first = await sync.loadSavedMessages();
    expect(first.data.map((m) => m.id)).toEqual([message(1).id]);
    expect(first.data.length).toBeLessThan(SAVED_PAGE);
    expect(first.nextCursor).toBe("after-1");
    const second = await sync.loadSavedMessages(first.nextCursor ?? undefined);
    expect(second.data.map((m) => m.id)).toEqual([message(2).id]);
    expect(second.nextCursor).toBeNull();
    expect(queries.map((query) => query.get("cursor"))).toEqual([null, "after-1"]);
    expect(queries.every((query) => !query.has("before"))).toBe(true);
    expect(sync.store.message(message(2).id)).toBeDefined();
    sync.stop();
  });

  it("pages a moderator's reading of someone's DMs by the cursor each answer gives", async () => {
    const dmOf = (n: number) => ({ ...general, id: id(900 + n), ty: "dm", recipients: [bob.id] });
    const pages: Record<string, { data: object[]; nextCursor: string | null }> = {
      "": { data: [dmOf(1)], nextCursor: "after-1" },
      "after-1": { data: [dmOf(2)], nextCursor: null },
    };
    const queries: URLSearchParams[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/admin/users/${bob.id}/dms`]: (url) => {
        queries.push(url.searchParams);
        return json(pages[url.searchParams.get("cursor") ?? ""]);
      },
    });
    await goLive(sync);
    const first = await sync.userDms(bob.id);
    expect(first.data.map((dm) => dm.id)).toEqual([id(901)]);
    expect(first.nextCursor).toBe("after-1");
    const second = await sync.userDms(bob.id, first.nextCursor ?? undefined);
    expect(second.data.map((dm) => dm.id)).toEqual([id(902)]);
    expect(second.nextCursor).toBeNull();
    expect(queries.map((query) => query.get("cursor"))).toEqual([null, "after-1"]);
    // Each is in the store, for the DM screen to show.
    expect(sync.store.channel(id(902))).toBeDefined();
    sync.stop();
  });

  it("pages the activity feed by the cursor each answer gives, to the answer without one", async () => {
    const pages: Record<string, { data: Message[]; nextCursor: string | null }> = {
      "": { data: [message(3)], nextCursor: "after-3" },
      // A page as long as was asked for, and the last.
      "after-3": {
        data: Array.from({ length: ACTIVITY_PAGE }, (_, i) => message(100 + i)),
        nextCursor: null,
      },
    };
    const queries: URLSearchParams[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/activity": (url) => {
        queries.push(url.searchParams);
        const page = pages[url.searchParams.get("cursor") ?? ""];
        return page === undefined
          ? json({ code: "validation", title: "Not a cursor", status: 400 }, 400)
          : json({ ...page, included: {} });
      },
    });
    await goLive(sync);
    const filter = { view: "mentions", dms: true, unread: false } as const;
    const first = await sync.readActivity(filter);
    expect(first.data.map((m) => m.id)).toEqual([message(3).id]);
    expect(first.nextCursor).toBe("after-3");
    const second = await sync.readActivity({ ...filter, cursor: "after-3" });
    expect(second.data).toHaveLength(ACTIVITY_PAGE);
    expect(second.nextCursor).toBeNull();
    expect(queries.map((query) => query.get("cursor"))).toEqual([null, "after-3"]);
    expect(queries.every((query) => !query.has("before"))).toBe(true);
    expect(queries.every((query) => query.get("filter[view]") === "mentions")).toBe(true);
    expect(sync.store.message(message(100).id)).toBeDefined();
    sync.stop();
  });

  it("takes an activity feed that gives no cursor as read to its end", async () => {
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/activity": () =>
        json({
          data: Array.from({ length: ACTIVITY_PAGE }, (_, i) => message(100 + i)),
          included: {},
        }),
    });
    await goLive(sync);
    const page = await sync.readActivity({ view: "all", dms: true, unread: false });
    expect(page.data).toHaveLength(ACTIVITY_PAGE);
    expect(page.nextCursor).toBeNull();
    sync.stop();
  });

  it("asks the dashboard's lists for each page by the cursor the one before gave", async () => {
    const queries = new Map<string, URLSearchParams[]>();
    const answering = (body: object) => (url: URL) => {
      queries.set(url.pathname, [...(queries.get(url.pathname) ?? []), url.searchParams]);
      return json({ ...body, nextCursor: url.searchParams.has("cursor") ? null : "after-first" });
    };
    const cases = {
      cases: [],
      users: [],
      messages: [],
      channels: [],
      communities: [],
      categories: [],
      attachments: [],
    };
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/admin/moderation-log": answering({ data: [] }),
      "/api/v1/admin/file-transfers": answering({ data: [] }),
      "/api/v1/admin/reports": answering(cases),
    });
    await goLive(sync);
    const reads: [string, (cursor?: string) => Promise<{ nextCursor: string | null }>][] = [
      ["/api/v1/admin/moderation-log", (cursor) => sync.admin.moderationLog(cursor)],
      ["/api/v1/admin/file-transfers", (cursor) => sync.admin.fileTransferLog(cursor, bob.id)],
      [
        "/api/v1/admin/reports",
        (cursor) => sync.admin.reportCases("resolved", cursor === undefined ? {} : { cursor }),
      ],
    ];
    for (const [path, read] of reads) {
      // An empty page, and another follows all the same.
      const first = await read();
      expect(first.nextCursor).toBe("after-first");
      const second = await read(first.nextCursor ?? undefined);
      expect(second.nextCursor).toBeNull();
      const asked = queries.get(path) ?? [];
      expect(asked.map((query) => query.get("cursor"))).toEqual([null, "after-first"]);
      expect(asked.every((query) => !query.has("before"))).toBe(true);
    }
    expect(queries.get("/api/v1/admin/file-transfers")?.[1]?.get("filter[user]")).toBe(bob.id);
    expect(queries.get("/api/v1/admin/reports")?.[1]?.get("filter[status]")).toBe("resolved");
    sync.stop();
  });

  it("learns at bootstrap what the caller may do across the deployment, and searches its users", async () => {
    const searches: string[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/admin": () =>
        json({ permissions: ["viewDashboard"], roles: [], inclusions: [] }),
      "/api/v1/admin/users": (url) => {
        searches.push(url.search);
        return listed([]);
      },
    });
    await goLive(sync);
    expect(Array.from(sync.store.deploymentPermissions())).toEqual(["viewDashboard"]);
    await sync.admin.adminUsers({ name: "  kate " });
    await sync.admin.adminUsers({ name: " ", sort: "-name", offset: 30, limit: 15 });
    expect(searches.map((s) => new URLSearchParams(s))).toEqual([
      new URLSearchParams({ "filter[name]": "kate" }),
      new URLSearchParams({ sort: "-name", offset: "30", limit: "15" }),
    ]);
    sync.stop();
    expect(sync.store.deploymentPermissions().size).toBe(0);
  });

  it("reports reading once for everything read meanwhile, and never backwards", async () => {
    const reports: unknown[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/channels/${general.id}/read-states/@me`]: async (_url, request) => {
        reports.push(await request.json());
        return new Response(null, { status: 204 });
      },
    });
    await goLive(sync);
    expect(sync.store.unread(general.id)).toBe(true);
    sync.markRead(general.id, id(1001));
    sync.markRead(general.id, id(1002));
    // Behind the position already recorded: nothing to report.
    sync.markRead(general.id, id(1000));
    expect(sync.store.readState(general.id)?.lastRead).toBe(id(1002));
    expect(sync.store.unread(general.id)).toBe(false);
    sync.flushReads();
    await settle();
    expect(reports).toEqual([{ lastRead: id(1002) }]);
    sync.flushReads();
    await settle();
    expect(reports).toHaveLength(1);
  });

  it("marks many channels read in one request, leaving out what was read already", async () => {
    const reports: unknown[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/read-states": async (_url, request) => {
        reports.push(await request.json());
        return new Response(null, { status: 204 });
      },
    });
    await goLive(sync);
    expect(sync.store.unread(general.id)).toBe(true);
    await sync.markManyRead([
      { channelId: general.id, messageId: id(1002) },
      // Behind the position already recorded: nothing to report.
      { channelId: general.id, messageId: id(1000) },
    ]);
    expect(sync.store.unread(general.id)).toBe(false);
    expect(reports).toEqual([{ positions: [{ channel: general.id, lastRead: id(1002) }] }]);
    await sync.markManyRead([{ channelId: general.id, messageId: id(1002) }]);
    expect(reports).toHaveLength(1);
  });

  it("reads a channel's read state again when its newest message is deleted", async () => {
    let reads = 0;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/channels/${general.id}/read-states/@me`]: () => {
        reads += 1;
        return json({ channel: general.id, lastRead: id(1000), lastMessage: id(999), mentions: 0 });
      },
    });
    const socket = await goLive(sync);
    socket.frame({
      type: "event",
      sequence: 1,
      eventId: null,
      widensAccess: null,
      event: { serverEvent: "message", type: "delete", id: id(1001) },
    });
    await settle();
    expect(reads).toBe(0);
    socket.frame({
      type: "event",
      sequence: 2,
      eventId: null,
      widensAccess: null,
      event: { serverEvent: "message", type: "delete", id: id(1002) },
    });
    await settle();
    expect(reads).toBe(1);
    expect(sync.store.unread(general.id)).toBe(false);
  });

  it("asks again for what it was refused, and reads the community, when the server says access grew", async () => {
    const hidden: Channel = { ...general, id: id(25), name: "staff" };
    const linked = id(700);
    let communityReads = 0;
    let channelAnswer = (): Response =>
      json({ code: "notFound", title: "Not found", status: 404 }, 404);
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        [`/api/v1/channels/${hidden.id}`]: () => channelAnswer(),
        [`/api/v1/communities/${aspen.id}`]: () => {
          communityReads += 1;
          return json({ data: aspen, included: { channels: [general, hidden] } });
        },
      },
      () => 0,
      { random: () => 0 },
    );
    const socket = await goLive(sync);
    sync.ensureChannel(hidden.id);
    await settle();
    expect(sync.store.missing("channel", hidden.id)).toBe(true);
    sync.store.ingest({
      linkedMessages: [{ id: linked, state: "unavailable", community: null }],
    });
    const override = {
      serverEvent: "channelOverride",
      type: "create",
      channel: hidden.id,
      role: id(40),
      allow: ["viewChannel"],
      deny: [],
    } satisfies ServerEvent;
    // An event the server does not say widens the caller's access asks nothing again.
    socket.frame({
      type: "event",
      sequence: 1,
      eventId: null,
      widensAccess: null,
      event: override,
    });
    await settle();
    expect(communityReads).toBe(0);
    expect(sync.store.missing("channel", hidden.id)).toBe(true);
    // One it says does: the refusals are forgotten, so what shows them asks again, and the
    // community is read again.
    channelAnswer = () => json(hidden);
    socket.frame({
      type: "event",
      sequence: 2,
      eventId: null,
      widensAccess: aspen.id,
      event: override,
    });
    await settle();
    expect(communityReads).toBe(1);
    expect(sync.store.missing("channel", hidden.id)).toBe(false);
    expect(sync.store.linkedMessage(linked)).toBeUndefined();
    expect(sync.store.channel(hidden.id)?.name).toBe("staff");
    // A copy of an event about the caller already handed on still says so, since the copy the
    // server judged need not be the first.
    const membership = {
      serverEvent: "userCommunity",
      type: "update",
      user: me.id,
      community: aspen.id,
      roles: [id(40)],
    } satisfies ServerEvent;
    socket.frame({
      type: "event",
      sequence: 3,
      eventId: "e",
      widensAccess: null,
      event: membership,
    });
    socket.frame({
      type: "event",
      sequence: 4,
      eventId: "e",
      widensAccess: aspen.id,
      event: membership,
    });
    await settle();
    expect(communityReads).toBe(2);
    // A read of the community sent after the widening was heard makes another needless.
    socket.frame({
      type: "event",
      sequence: 5,
      eventId: null,
      widensAccess: aspen.id,
      event: override,
    });
    void sync.loadCommunity(aspen.id);
    await settle();
    expect(communityReads).toBe(3);
  });

  it("reads a community again when told something announced about it did not happen", async () => {
    let communityReads = 0;
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        [`/api/v1/communities/${aspen.id}`]: () => {
          communityReads += 1;
          return json({ data: aspen, included: { channels: [general] } });
        },
      },
      () => 0,
      { random: () => 0 },
    );
    const socket = await goLive(sync);
    socket.frame({
      type: "event",
      sequence: 1,
      eventId: null,
      widensAccess: null,
      event: { serverEvent: "communityResync", community: aspen.id },
    });
    await settle();
    expect(communityReads).toBe(1);
  });

  it("reads everything again when told something announced to the user did not happen", async () => {
    let bootstraps = 0;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/admin": () => {
        bootstraps += 1;
        return json({ permissions: [], roles: [], inclusions: [] });
      },
    });
    const socket = await goLive(sync);
    expect(bootstraps).toBe(1);
    socket.frame({
      type: "event",
      sequence: 1,
      eventId: null,
      widensAccess: null,
      event: { serverEvent: "userResync", user: me.id },
    });
    await settle();
    expect(bootstraps).toBe(2);
    expect(sync.status).toBe("live");
  });

  it("renumbers only the communities and channels whose position changed", async () => {
    const birch: Community = { id: id(11), name: "Birch", icon: null, owner: null };
    const dev: Channel = { ...general, id: id(21), name: "dev", sortIndex: 1 };
    const patched: string[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/communities": () =>
        json({
          data: [aspen, birch],
          included: {
            channels: [general, dev],
            categories: [],
            users: [me],
            userCommunities: [
              { community: aspen.id, user: me.id, sortIndex: 0 },
              { community: birch.id, user: me.id, sortIndex: 0 },
            ],
          },
        }),
      [`/api/v1/communities/${aspen.id}/members/@me`]: () => {
        patched.push("aspen");
        return json({ community: aspen.id, user: me.id, sortIndex: 1 });
      },
      [`/api/v1/communities/${birch.id}/members/@me`]: () => {
        patched.push("birch");
        return json({ community: birch.id, user: me.id, sortIndex: 0 });
      },
      [`/api/v1/channels/${general.id}`]: () => {
        patched.push("general");
        return json({ ...general, sortIndex: 1 });
      },
      [`/api/v1/channels/${dev.id}`]: () => {
        patched.push("dev");
        return json({ ...dev, sortIndex: 0 });
      },
    });
    await goLive(sync);
    // Both memberships start at 0: aspen already sits at 0, so only birch needs a patch.
    await sync.reorderCommunities([aspen.id, birch.id]);
    expect(patched).toEqual(["birch"]);
    await sync.reorderCommunities([birch.id, aspen.id]);
    expect(sync.store.communities().map((c) => c.name)).toEqual(["Birch", "Aspen"]);
    expect(patched).toEqual(["birch", "birch", "aspen"]);
    await sync.arrangeChannels([dev.id, general.id], null);
    expect(sync.store.channels(aspen.id).map((c) => c.name)).toEqual(["dev", "general"]);
    expect(patched.slice(3).sort()).toEqual(["dev", "general"]);
  });

  it("puts back what a failed arrangement wrote, so arranging again sends it again", async () => {
    const dev: Channel = { ...general, id: id(21), name: "dev", sortIndex: 1 };
    const patched: string[] = [];
    let refuse = true;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/communities": () =>
        json({
          data: [aspen],
          included: {
            channels: [general, dev],
            categories: [],
            users: [me],
            userCommunities: [{ community: aspen.id, user: me.id, sortIndex: 0 }],
          },
        }),
      [`/api/v1/channels/${general.id}`]: () => {
        patched.push("general");
        return json({ ...general, sortIndex: 1 });
      },
      [`/api/v1/channels/${dev.id}`]: () => {
        patched.push("dev");
        return refuse
          ? json({ code: "rateLimited", title: "Slow down", status: 429 }, 429)
          : json({ ...dev, sortIndex: 0 });
      },
    });
    await goLive(sync);
    await expect(sync.arrangeChannels([dev.id, general.id], null)).rejects.toMatchObject({
      code: "rateLimited",
    });
    // The server moved general and not dev, and the cache says the same.
    expect(sync.store.channel(general.id)?.sortIndex).toBe(1);
    expect(sync.store.channel(dev.id)?.sortIndex).toBe(1);
    refuse = false;
    patched.length = 0;
    await sync.arrangeChannels([dev.id, general.id], null);
    expect(patched).toEqual(["dev"]);
    expect(sync.store.channel(dev.id)?.sortIndex).toBe(0);
  });

  it("moves a channel into another group when the arrangement names it there", async () => {
    const dev: Channel = { ...general, id: id(21), name: "dev", sortIndex: 1 };
    const { sync, calls } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/communities": () =>
        json({
          data: [aspen],
          included: {
            channels: [general, dev],
            categories: [{ id: id(30), community: aspen.id, name: "Work", sortIndex: 0 }],
            users: [me],
            userCommunities: [{ community: aspen.id, user: me.id, sortIndex: 0 }],
          },
        }),
      [`/api/v1/channels/${general.id}`]: () => json({ ...general, parentCategory: id(30) }),
    });
    await goLive(sync);
    // The Work category is empty; dropping `general` into it files it there at position 0.
    await sync.arrangeChannels([general.id], id(30));
    expect(sync.store.channel(general.id)?.parentCategory).toBe(id(30));
    const patch = calls.find((u) => decodeURIComponent(u.pathname).endsWith(general.id));
    expect(patch).toBeDefined();
    // Arranging the top level afterwards renumbers only `dev`, which now sits alone at 0.
    expect(sync.store.channels(aspen.id).filter((c) => c.parentCategory == null)).toHaveLength(1);
  });

  it("arranges categories, patching only those whose position changed", async () => {
    const work = { id: id(30), community: aspen.id, name: "Work", sortIndex: 0 };
    const play = { id: id(31), community: aspen.id, name: "Play", sortIndex: 1 };
    const rest = { id: id(32), community: aspen.id, name: "Rest", sortIndex: 2 };
    const patched: string[] = [];
    const patch = (category: typeof work) => () => {
      patched.push(category.name);
      return json(category);
    };
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me/communities": () =>
        json({
          data: [aspen],
          included: {
            channels: [general],
            categories: [work, play, rest],
            users: [me],
            userCommunities: [{ community: aspen.id, user: me.id, sortIndex: 0 }],
          },
        }),
      [`/api/v1/categories/${work.id}`]: patch(work),
      [`/api/v1/categories/${play.id}`]: patch(play),
      [`/api/v1/categories/${rest.id}`]: patch(rest),
    });
    await goLive(sync);
    await sync.arrangeCategories([play.id, work.id, rest.id]);
    expect(sync.store.categories(aspen.id).map((c) => c.name)).toEqual(["Play", "Work", "Rest"]);
    expect(patched.sort()).toEqual(["Play", "Work"]);
  });

  it("uploads an icon in two phases and patches a community with it", async () => {
    const icon = { id: id(7000), mimeType: "image/png", downloadUrl: "https://store/icons/x" };
    let putBody: Blob | null = null;
    const uploadFetch = (_input: RequestInfo | URL, init?: RequestInit) => {
      putBody = init?.body as Blob;
      return Promise.resolve(new Response(null, { status: 200 }));
    };
    const { sync, calls } = makeSync(
      {
        ...bootstrapResponses(),
        "/api/v1/icons": () =>
          json(
            { id: icon.id, uploadUrl: "https://store/put", expiresAt: "2030-01-01T00:00:00Z" },
            201,
          ),
        [`/api/v1/icons/${icon.id}/confirm`]: () => json(icon),
        [`/api/v1/communities/${aspen.id}`]: () => json({ ...aspen, icon: icon.id }),
      },
      () => 0,
      { uploadFetch },
    );
    await goLive(sync);
    const blob = new Blob([new Uint8Array([1, 2, 3])], { type: "image/png" });
    const uploaded = await sync.uploadIcon(blob, "image/png");
    expect(uploaded).toEqual(icon);
    expect(putBody).toBe(blob);
    expect(sync.store.icon(icon.id)).toEqual(icon);
    const updated = await sync.updateCommunity(aspen.id, { icon: icon.id });
    expect(updated.icon).toBe(icon.id);
    expect(decodeURIComponent(calls.at(-1)?.pathname ?? "")).toBe(
      `/api/v1/communities/${aspen.id}`,
    );
    // The cache waits for the event.
    expect(sync.store.community(aspen.id)?.icon).toBeNull();
    sync.store.applyEvent({
      serverEvent: "community",
      type: "update",
      id: aspen.id,
      icon: icon.id,
    });
    expect(sync.store.community(aspen.id)?.icon).toBe(icon.id);
  });

  it("sends profile changes as a merge patch and leaves the cache to the event", async () => {
    // The bootstrap reads the profile first; the patch is the next request to the same path.
    let requests = 0;
    const { sync, calls } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/users/@me": () => {
        requests += 1;
        return requests === 1
          ? json(me)
          : json({ ...me, displayName: "Kate", status: { text: "hi", emoji: "👋" } });
      },
    });
    await goLive(sync);
    const updated = await sync.updateProfile({
      displayName: "Kate",
      pronouns: null,
      status: { text: "hi", emoji: "👋" },
    });
    expect(updated.displayName).toBe("Kate");
    expect(decodeURIComponent(calls.at(-1)?.pathname ?? "")).toBe("/api/v1/users/@me");
    expect(sync.store.me()?.displayName).toBeNull();
    sync.store.applyEvent({
      serverEvent: "user",
      type: "update",
      id: me.id,
      displayName: "Kate",
      pronouns: null,
      status: { text: "hi", emoji: "👋" },
    });
    expect(sync.store.me()?.displayName).toBe("Kate");
    expect(sync.store.me()?.status?.emoji).toBe("👋");
  });

  it("caches a sent message immediately and stops on sign-out", async () => {
    const sent = message(7);
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/channels/${general.id}/messages`]: (url) =>
        url.searchParams.has("include")
          ? json({ data: [], included: { users: [], attachments: [] } })
          : json(sent, 201),
    });
    await goLive(sync);
    await sync.loadLatest(general.id);
    await sync.sendMessage(general.id, "hello");
    expect(sync.store.messages(general.id)?.ids).toEqual([sent.id]);
    sync.stop();
    expect(sync.status).toBe("stopped");
    expect(sync.store.communities()).toEqual([]);
  });
});

/** Bootstraps and connects, answering `ready` with `frame`; returns the socket and the count. */
async function connectWith(frame: ReadyFrame, now: () => number = () => 0) {
  let listings = 0;
  const { sync, calls } = makeSync(
    {
      ...bootstrapResponses(),
      "/api/v1/users/@me/communities": () => {
        listings += 1;
        return json({ data: [aspen], included: { channels: [general] } });
      },
      [`/api/v1/channels/${general.id}/messages`]: () => json({ data: [message(1)], included: {} }),
    },
    now,
  );
  sync.start();
  await settle();
  const socket = FakeSocket.instances[0];
  if (socket === undefined) {
    throw new Error("stream did not connect");
  }
  socket.onopen?.();
  socket.frame(frame);
  return { sync, socket, calls, listings: () => listings };
}

describe("AspenSync and the replay a connection starts with", () => {
  it("reads everything again when the server left events out of the replay", async () => {
    const { sync, listings } = await connectWith(ready({ replayComplete: false }));
    expect(sync.status).toBe("resyncing");
    await settle();
    expect(listings()).toBe(2);
    expect(sync.status).toBe("live");
    sync.stop();
  });

  it("reads everything again when the replay begins after the bootstrap did", async () => {
    const T = 1_760_000_000_000;
    const late = await connectWith(
      ready({ replayedSince: new Date(T + 1_000).toISOString() }),
      () => T,
    );
    expect(late.sync.status).toBe("resyncing");
    await settle();
    expect(late.listings()).toBe(2);
    late.sync.stop();
    // A replay that begins well before the bootstrap covers it, however long the bootstrap took.
    const early = await connectWith(
      ready({ replayedSince: new Date(T - 10_000).toISOString() }),
      () => T,
    );
    expect(early.sync.status).toBe("live");
    expect(early.listings()).toBe(1);
    early.sync.stop();
  });

  it("judges where the replay begins by the server's clock on a device whose own is wrong", async () => {
    const T = 1_760_000_000_000;
    const at = (ms: number) => new Date(ms).toISOString();
    // A device a minute fast: the replay begins a second after the bootstrap did, which the
    // device's own clock would put most of a minute before it.
    const fast = await connectWith(
      ready({ replayedSince: at(T + 1_000), serverTime: at(T) }),
      () => T + 60_000,
    );
    expect(fast.sync.clock.offsetMs).toBe(-60_000);
    expect(fast.sync.status).toBe("resyncing");
    await settle();
    expect(fast.listings()).toBe(2);
    fast.sync.stop();
    // A device a minute slow: the replay begins ten seconds before the bootstrap did, and
    // covers it, where the device's own clock would put it after.
    const slow = await connectWith(
      ready({ replayedSince: at(T - 10_000), serverTime: at(T) }),
      () => T - 60_000,
    );
    expect(slow.sync.status).toBe("live");
    expect(slow.listings()).toBe(1);
    slow.sync.stop();
  });

  it("tells of a message posted since the sync began, by the server's clock", async () => {
    const T = Date.parse("2026-09-25T12:00:00Z");
    const at = (ms: number) => new Date(ms).toISOString();
    const arrivals = async (deviceNow: number, postedAt: number) => {
      const { sync, socket } = await connectWith(ready({ serverTime: at(T) }), () => deviceNow);
      const arrived: string[] = [];
      sync.onArrival((arrival) => arrived.push(arrival.id));
      socket.frame({
        type: "event",
        sequence: 1,
        eventId: null,
        widensAccess: null,
        event: {
          serverEvent: "message",
          type: "create",
          ...message(7, bob.id),
          timestamp: at(postedAt),
        },
      });
      sync.stop();
      return arrived;
    };
    // Ten minutes fast, a message posted a second after the sync began is news.
    expect(await arrivals(T + 600_000, T + 1_000)).toEqual([message(7).id]);
    // Ten minutes slow, one the replay brings from half a minute before it is not.
    expect(await arrivals(T - 600_000, T - 30_000)).toEqual([]);
  });

  it("goes live, and reads windows, only once the replay has been delivered", async () => {
    const { sync, socket, calls } = await connectWith(ready({ catchUpFollows: true }));
    expect(sync.status).toBe("connecting");
    const load = sync.loadLatest(general.id);
    await settle();
    const reads = () =>
      calls.filter((u) => u.pathname === `/api/v1/channels/${general.id}/messages`).length;
    expect(reads()).toBe(0);
    socket.frame({ type: "caughtUp" });
    expect(sync.status).toBe("live");
    await load;
    expect(reads()).toBe(1);
    expect(sync.store.messages(general.id)?.ids).toEqual([message(1).id]);
    sync.stop();
  });

  it("is live at once on a server whose ready promises no caughtUp", async () => {
    const older = { type: "ready", userId: me.id, resumed: false } as ServerMessage;
    const { sync, listings } = await connectWith(older as ReadyFrame);
    expect(sync.status).toBe("live");
    expect(listings()).toBe(1);
    sync.stop();
  });
});

describe("AspenSync and the plugin catalogue", () => {
  const filter = {
    id: "org.example.filter",
    version: "1.0.0",
    name: "Filter",
    description: "Filters",
    mode: "optIn" as const,
    dms: false,
    principal: null,
    principalPermissions: [],
    communitySettings: [],
    channelTypes: [],
    messages: { watched: "Watched" },
  };

  it("reads the catalogue again when told it changed, and drops what a gone plugin said", async () => {
    let catalogue = [filter];
    let reads = 0;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/plugins": () => {
        reads += 1;
        return listed(catalogue);
      },
    });
    const socket = await goLive(sync);
    const first = message(1);
    sync.store.replaceWindow(general.id, [first], { hasOlder: false, atLatest: true });
    sync.store.setAnnotations(
      [first.id],
      [
        {
          id: id(5001),
          message: first.id,
          plugin: filter.id,
          kind: "watched",
          severity: "notice",
          label: { key: "watched" },
          detail: null,
          link: null,
        },
      ],
    );
    expect(sync.store.annotations(first.id)).toHaveLength(1);
    catalogue = [];
    // The read `ready` started is still in flight, and may have been answered before the
    // change: one is sent after it. Three in all, with the bootstrap's.
    socket.frame({ type: "ephemeral", event: { type: "pluginCatalogueChanged" } });
    await settle();
    expect(reads).toBe(3);
    expect(sync.store.plugins()).toEqual([]);
    expect(sync.store.annotations(first.id)).toEqual([]);
    sync.stop();
  });

  it("reads the catalogue when a card names a plugin it does not know", async () => {
    let reads = 0;
    const { sync } = makeSync({
      ...bootstrapResponses(),
      "/api/v1/plugins": () => {
        reads += 1;
        return listed([]);
      },
    });
    const socket = await goLive(sync);
    await settle();
    const before = reads;
    socket.frame({
      type: "event",
      sequence: 1,
      eventId: null,
      widensAccess: null,
      event: {
        serverEvent: "message",
        type: "create",
        ...message(2),
        card: { plugin: "org.example.cards", title: null, buttons: [], fields: [] },
      },
    });
    await settle();
    expect(reads).toBe(before + 1);
    sync.stop();
  });
});

describe("AspenSync following the caller's other devices", () => {
  it("tells of another deployment the caller started or stopped using elsewhere", async () => {
    const { sync } = makeSync(bootstrapResponses());
    const socket = await goLive(sync);
    const notices: { domain: string; used: boolean }[] = [];
    sync.onForeignDeployments((notice) => notices.push(notice));
    socket.frame({
      type: "event",
      sequence: 1,
      eventId: null,
      widensAccess: null,
      event: {
        serverEvent: "foreignDeploymentsChanged",
        domain: "beta.localhost:8444",
        used: true,
      },
    });
    socket.frame({
      type: "event",
      sequence: 2,
      eventId: null,
      widensAccess: null,
      event: {
        serverEvent: "foreignDeploymentsChanged",
        domain: "beta.localhost:8444",
        used: false,
      },
    });
    expect(notices).toEqual([
      { domain: "beta.localhost:8444", used: true },
      { domain: "beta.localhost:8444", used: false },
    ]);
    sync.stop();
  });

  it("reads a community the caller joined, and not again one read since it heard", async () => {
    const cedar: Community = { id: id(12), name: "Cedar", icon: null, owner: null };
    const lobby: Channel = { ...general, id: id(40), community: cedar.id, name: "lobby" };
    const reads: string[] = [];
    const { sync } = makeSync({
      ...bootstrapResponses(),
      [`/api/v1/communities/${cedar.id}`]: () => {
        reads.push(cedar.id);
        return json({
          data: cedar,
          included: {
            channels: [lobby],
            categories: [],
            users: [me],
            userCommunities: [{ community: cedar.id, user: me.id, sortIndex: 1 }],
          },
        });
      },
      [`/api/v1/communities/${aspen.id}`]: () => {
        reads.push(aspen.id);
        return json({ data: aspen, included: { channels: [general] } });
      },
    });
    const socket = await goLive(sync);
    // The server says a join widens the caller's access, which reads the community.
    socket.frame({
      type: "event",
      sequence: 1,
      eventId: null,
      widensAccess: cedar.id,
      event: {
        serverEvent: "userCommunity",
        type: "create",
        community: cedar.id,
        user: me.id,
        sortIndex: 1,
        nickname: null,
        roles: [],
      },
    });
    await settle();
    expect(reads).toEqual([cedar.id]);
    expect(sync.store.communities().map((c) => c.name)).toEqual(["Aspen", "Cedar"]);
    expect(sync.store.channels(cedar.id)).toEqual([lobby]);
    // The joining device's own copy brings no second read: it read the community itself after
    // hearing of the join.
    socket.frame({
      type: "event",
      sequence: 2,
      eventId: null,
      widensAccess: aspen.id,
      event: {
        serverEvent: "userCommunity",
        type: "create",
        community: aspen.id,
        user: me.id,
        sortIndex: 0,
        nickname: null,
        roles: [],
      },
    });
    void sync.loadCommunity(aspen.id);
    await settle();
    expect(reads).toEqual([cedar.id, aspen.id]);
    sync.stop();
  });

  it("reads the caller's own status when their timed override runs out", async () => {
    const statusReads: string[] = [];
    // On a running clock, since the read is sent after the override's end changed the record.
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        "/api/v1/users/@me/presence-override": () =>
          json({ presenceOverride: "away", until: new Date(Date.now() + 20).toISOString() }),
        "/api/v1/users/statuses": (url) => {
          const ids = url.searchParams.get("ids") ?? "";
          statusReads.push(ids);
          return listed(ids.split(",").map((id) => ({ id, onlineStatus: "online" })));
        },
      },
      () => Date.now(),
    );
    await goLive(sync);
    expect(sync.store.me()?.onlineStatus).toBe("away");
    await new Promise((resolve) => setTimeout(resolve, 80));
    await settle();
    expect(sync.store.chosenPresence()).toBeNull();
    expect(statusReads).toEqual([me.id]);
    expect(sync.store.me()?.onlineStatus).toBe("online");
    sync.stop();
  });

  it("ends a timed override and a timed mute by the server's clock", async () => {
    // The device runs half an hour fast, so by its own clock both ends have long passed.
    const fast = 1_800_000;
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        "/api/v1/users/@me/presence-override": () =>
          json({ presenceOverride: "away", until: new Date(Date.now() + 60).toISOString() }),
        "/api/v1/users/statuses": (url) =>
          listed(
            (url.searchParams.get("ids") ?? "")
              .split(",")
              .map((id) => ({ id, onlineStatus: "online" })),
          ),
      },
      () => Date.now() + fast,
    );
    sync.start();
    await settle();
    const socket = FakeSocket.instances[0];
    if (socket === undefined) {
      throw new Error("stream did not connect");
    }
    socket.onopen?.();
    socket.frame(ready({ serverTime: new Date().toISOString() }));
    socket.frame({
      type: "event",
      sequence: 1,
      eventId: null,
      widensAccess: null,
      event: {
        serverEvent: "channelMuteChanged",
        channel: general.id,
        muted: true,
        until: new Date(Date.now() + 60).toISOString(),
      },
    });
    await settle();
    expect(sync.store.chosenPresence()?.presenceOverride).toBe("away");
    expect(sync.store.mute(general.id)).toBeDefined();
    await new Promise((resolve) => setTimeout(resolve, 120));
    await settle();
    expect(sync.store.chosenPresence()).toBeNull();
    expect(sync.store.mute(general.id)).toBeUndefined();
    sync.stop();
  });

  it("ends no timed override by an offset kept from the last run, only by this run's ready", async () => {
    // The last run left an offset half an hour ahead, by which the override's end has passed.
    const clockStore = new MemoryClockOffsetStore();
    clockStore.save(1_800_000);
    const { sync } = makeSync(
      {
        ...bootstrapResponses(),
        "/api/v1/users/@me/presence-override": () =>
          json({ presenceOverride: "away", until: new Date(Date.now() + 1_200_000).toISOString() }),
      },
      () => Date.now(),
      {},
      clockStore,
    );
    expect(sync.clock.offsetMs).toBe(1_800_000);
    sync.start();
    await settle();
    await new Promise((resolve) => setTimeout(resolve, 60));
    expect(sync.clock.heard).toBe(false);
    expect(sync.store.chosenPresence()?.presenceOverride).toBe("away");
    const socket = FakeSocket.instances[0];
    if (socket === undefined) {
      throw new Error("stream did not connect");
    }
    socket.onopen?.();
    socket.frame(ready({ serverTime: new Date().toISOString() }));
    await new Promise((resolve) => setTimeout(resolve, 60));
    expect(sync.store.chosenPresence()?.presenceOverride).toBe("away");
    expect(Math.abs(clockStore.load() ?? Number.NaN)).toBeLessThan(1_000);
    sync.stop();
  });
});
