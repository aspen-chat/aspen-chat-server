import { Ajv2020, type ValidateFunction } from "ajv/dist/2020.js";
import addFormats from "ajv-formats";
import eventSchema from "./generated/event_schema.json";
import type { ClientMessage, EphemeralEvent, ServerEvent, ServerMessage } from "./generated/events";
import { acceptLanguage } from "./languages";

export type { ClientMessage, EphemeralEvent, ServerEvent, ServerMessage };

/** The first reconnect waits up to this long, and each after it up to twice as long as the last. */
export const RECONNECT_BASE_MS = 1_000;
/** The longest a reconnect waits, unless the server asks for longer. */
export const RECONNECT_CAP_MS = 30_000;

/**
 * How long to wait before reconnecting after `attempt` failed attempts in a row: anywhere in a
 * window of `RECONNECT_BASE_MS`, doubling with each attempt up to `RECONNECT_CAP_MS`. Each wait
 * is spread over its whole window, so clients that lost their connections at one moment (a
 * server restarting, a network coming back after an outage) do not all come back at one moment,
 * and keep spreading out the longer the server cannot take them.
 */
export function reconnectDelayMs(attempt: number, random: () => number = Math.random): number {
  const window = Math.min(RECONNECT_BASE_MS * 2 ** Math.max(attempt, 0), RECONNECT_CAP_MS);
  return Math.floor(random() * window);
}

/**
 * How long to wait when the server said to wait at least `retryAfterMs`: that, and anywhere up to
 * as long again, so those it turned away together come back spread out.
 */
export function serverDelayMs(retryAfterMs: number, random: () => number = Math.random): number {
  return Math.floor(retryAfterMs * (1 + random()));
}

/** WebSocket close code the server uses when the `identify` token is rejected. */
const CLOSE_UNAUTHORIZED = 4401;
/**
 * WebSocket close code the server uses when the account was banned from the deployment, whose
 * sign-ins are revoked with it: the next attempt refreshes, which signs the client out.
 */
const CLOSE_BANNED = 4410;
/**
 * WebSocket close code the server uses when the deployment requires a second factor the account
 * lacks, at `identify` or when it starts requiring one while the stream is open.
 */
const CLOSE_ENROLLMENT_REQUIRED = 4403;
/**
 * WebSocket close code the server uses when the deployment requires a verified email address the
 * account lacks, at `identify` or when it starts requiring one while the stream is open.
 */
const CLOSE_VERIFICATION_REQUIRED = 4428;

export type EventStreamStatus = "connecting" | "open" | "reconnecting" | "closed";

export interface ReadyInfo {
  userId: string;
  /** Whether the server replayed everything since the last sequence this client had seen. */
  resumed: boolean;
  /**
   * Whether the replay holds everything this connection may read of the window it covers.
   * `false` when the server left out events it could not judge (those of a community from
   * before a change of the user's roles there, say): the cache must be rebuilt from REST,
   * resumed or not. A server that does not say is taken to have left nothing out.
   */
  replayComplete: boolean;
  /**
   * When the replayed window begins, as the server's clock had it, if it is shorter than the
   * usual minute; `null` when the whole minute was available, when the connection resumed, or
   * when the server does not say. A cache read from REST before this moment may lack events.
   */
  replayedSince: string | null;
  /**
   * Whether the server ends the replay with a `caughtUp` frame (`onCaughtUp`), so the caller
   * can tell the replay from live events. `false` from a server that writes none.
   */
  catchUpFollows: boolean;
  /** The build of the web client the server serves, or `null` when it names none. */
  webClientBuild: string | null;
  /**
   * The server's clock as it wrote the frame, which `ServerClock` takes its offset from; `null`
   * from a server that does not say.
   */
  serverTime: string | null;
}

export interface EventStreamHandlers {
  /** One decoded server event, after the connection is live. */
  onEvent?: (event: ServerEvent) => void;
  /**
   * An event let the user view or do something in `community` they could not before, as the
   * server judged it for them (the event frame's `widensAccess`). Fires after `onEvent` with
   * that event, and for a copy of an event already handed on, since which copy of an event
   * about a user the server judges is not the one that came first.
   */
  onAccessWidened?: (community: string) => void;
  /**
   * Something that happens and is never kept (who is typing): it has no sequence, is not
   * replayed after a reconnect, and what it told of is lost with the connection.
   */
  onEphemeral?: (event: EphemeralEvent) => void;
  /** The server accepted `identify`. Fires on the first connect and after every reconnect. */
  onReady?: (info: ReadyInfo) => void;
  /**
   * The replay the connection started with has all been delivered, and what follows is live.
   * Fires once per connection whose `ReadyInfo.catchUpFollows` was `true`, after `onReady`.
   */
  onCaughtUp?: () => void;
  /** The connection dropped or could not be made; reconnection is being attempted. */
  onConnectionLost?: (reason: string) => void;
  /**
   * Fires just before `onReady` when the server could not resume from the last sequence this
   * client processed: the cached state has a gap. Clear it and re-bootstrap from REST before
   * trusting subsequent events.
   */
  onResyncRequired?: () => void;
  /** A frame failed schema validation and was dropped. Only fires when `validate` is on. */
  onInvalidEvent?: (raw: unknown, errors: string) => void;
  /**
   * The server closed the stream because the deployment requires a second factor the account
   * lacks. Reconnection goes on, and succeeds once the account has one.
   */
  onEnrollmentRequired?: () => void;
  /**
   * The server closed the stream because the deployment requires a verified email address and
   * the account's is not. Reconnection goes on, and succeeds once it is verified.
   */
  onVerificationRequired?: () => void;
}

/** How many recent event ids are remembered for dropping repeated copies. */
const SEEN_EVENT_IDS = 4096;

export interface EventStreamOptions extends EventStreamHandlers {
  /** `wss://host/api/v1/events`; see `eventStreamUrl`. */
  url: string;
  /**
   * Supplies the session token for the `identify` frame. Called before every connection
   * attempt; `forceRefresh` is set when the server rejected the previous token, so the
   * implementation should obtain a new one rather than hand back the same value. Returning
   * `null` means there is no session and the stream stops.
   */
  authenticate: (options: { forceRefresh: boolean }) => Promise<string | null>;
  /**
   * Validate every incoming frame against `event_schema.json`. Costs some CPU per event; on by
   * default in development builds, off in production.
   */
  validate?: boolean;
  /** WebSocket constructor override for tests and non-browser shells. */
  WebSocket?: typeof globalThis.WebSocket;
  /** Timer overrides for tests. */
  setTimeout?: typeof globalThis.setTimeout;
  clearTimeout?: typeof globalThis.clearTimeout;
  /** Uniform in [0, 1); spreads reconnects (`reconnectDelayMs`). Tests replace it. */
  random?: () => number;
}

/**
 * Consumes the server's event stream with automatic reconnection and exact resumption.
 *
 * On every connection the first frame sent is `identify`, carrying the session token and, on
 * reconnects, the sequence of the last event processed. The server replies `ready`, after
 * which `event` frames flow: first the replay of what the connection may have missed, ended by
 * `caughtUp` (`onCaughtUp`) when `ready` promised one, then live events. If the server could not
 * resume from that sequence it says so in `ready`, and `onResyncRequired` fires so the caller
 * can rebuild from REST. Frames of a type this client does not know are dropped, since a newer
 * server may write some.
 *
 * A dropped connection enters an outage: `onConnectionLost` fires once, reconnection follows
 * `reconnectDelayMs`, or the server's `retryAfterSeconds` when it turned the stream away as busy
 * or too frequent (`serverDelayMs`), and `onReady` fires again when the handshake succeeds. A
 * `4401` close,
 * or a `4410` for a ban from the deployment, makes the next `authenticate` call ask for a fresh
 * token; a `4403` fires `onEnrollmentRequired`, and a `4428` `onVerificationRequired`.
 */
export class EventStream {
  #status: EventStreamStatus = "closed";
  #socket: WebSocket | null = null;
  #attempt = 0;
  #inOutage = false;
  #tokenRejected = false;
  /** How long the server said to wait before connecting again, from its last `error` frame. */
  #retryAfterMs: number | null = null;
  /** Sequence of the last event handed to `onEvent`; `null` until the first one. */
  #lastSequence: number | null = null;
  /** Ids of recent events, so a copy already applied is dropped; see `SEEN_EVENT_IDS`. */
  readonly #seenIds = new Set<string>();
  readonly #seenOrder: string[] = [];
  #timer: ReturnType<typeof setTimeout> | null = null;
  /** Increments on every start/stop so a stale async connect attempt can notice and bail. */
  #generation = 0;
  readonly #options: EventStreamOptions;
  readonly #validator: ValidateFunction<ServerMessage> | null;

  constructor(options: EventStreamOptions) {
    this.#options = options;
    this.#validator = options.validate === true ? compileValidator() : null;
  }

  get status(): EventStreamStatus {
    return this.#status;
  }

  /** Sequence to resume from on the next connection, for callers that persist it. */
  get lastSequence(): number | null {
    return this.#lastSequence;
  }

  /**
   * Tells the server the user is using the app. Sent only on a connection that has identified;
   * returns whether it was.
   */
  sendActivity(): boolean {
    const socket = this.#socket;
    if (this.#status !== "open" || socket === null || socket.readyState !== socket.OPEN) {
      return false;
    }
    const frame: ClientMessage = { type: "activity" };
    socket.send(JSON.stringify(frame));
    return true;
  }

  /**
   * Tells the server whether the user is in front of the app on this connection, which keeps
   * their phones from being woken while it is. Sent only on a connection that has identified;
   * returns whether it was.
   */
  sendAttending(attending: boolean): boolean {
    const socket = this.#socket;
    if (this.#status !== "open" || socket === null || socket.readyState !== socket.OPEN) {
      return false;
    }
    const frame: ClientMessage = { type: attending ? "attending" : "stoppedAttending" };
    socket.send(JSON.stringify(frame));
    return true;
  }

  /**
   * Tells the server the user is typing in a channel, or (`typing` false) has stopped. Sent only
   * on a connection that has identified; returns whether it was.
   */
  sendTyping(channelId: string, typing: boolean): boolean {
    const socket = this.#socket;
    if (this.#status !== "open" || socket === null || socket.readyState !== socket.OPEN) {
      return false;
    }
    const frame: ClientMessage = typing
      ? { type: "typing", channelId }
      : { type: "stoppedTyping", channelId };
    socket.send(JSON.stringify(frame));
    return true;
  }

  /**
   * Tells the server which channels the app has open where it shows who is typing, the only
   * ones it then hears typing in. Sent only on a connection that has identified; returns
   * whether it was.
   */
  sendViewing(channelIds: readonly string[]): boolean {
    const socket = this.#socket;
    if (this.#status !== "open" || socket === null || socket.readyState !== socket.OPEN) {
      return false;
    }
    const frame: ClientMessage = { type: "viewing", channelIds: [...channelIds] };
    socket.send(JSON.stringify(frame));
    return true;
  }

  /**
   * Tells the server whose presence the app shows, the most wanted first, the only ones it is
   * then told of changes to. Sent only on a connection that has identified; returns whether it
   * was.
   */
  sendWatchPresence(userIds: readonly string[]): boolean {
    const socket = this.#socket;
    if (this.#status !== "open" || socket === null || socket.readyState !== socket.OPEN) {
      return false;
    }
    const frame: ClientMessage = { type: "watchPresence", userIds: [...userIds] };
    socket.send(JSON.stringify(frame));
    return true;
  }

  start(): void {
    if (this.#status !== "closed") {
      return;
    }
    this.#status = "connecting";
    this.#attempt = 0;
    this.#inOutage = false;
    this.#generation += 1;
    void this.#connect(this.#generation);
  }

  stop(): void {
    this.#status = "closed";
    this.#generation += 1;
    if (this.#timer !== null) {
      (this.#options.clearTimeout ?? clearTimeout)(this.#timer);
      this.#timer = null;
    }
    const socket = this.#socket;
    this.#socket = null;
    if (socket !== null) {
      socket.onopen = socket.onmessage = socket.onclose = socket.onerror = null;
      socket.close();
    }
  }

  async #connect(generation: number): Promise<void> {
    let token: string | null;
    try {
      token = await this.#options.authenticate({ forceRefresh: this.#tokenRejected });
    } catch (error) {
      if (generation === this.#generation) {
        this.#onDropped(error instanceof Error ? error.message : String(error));
      }
      return;
    }
    if (generation !== this.#generation) {
      return;
    }
    if (token === null) {
      // Nobody is logged in; there is nothing to stream and no point retrying.
      this.#status = "closed";
      this.#options.onConnectionLost?.("no session");
      return;
    }
    this.#tokenRejected = false;
    const WS = this.#options.WebSocket ?? globalThis.WebSocket;
    let socket: WebSocket;
    try {
      socket = new WS(withLocale(this.#options.url));
    } catch (error) {
      this.#onDropped(error instanceof Error ? error.message : String(error));
      return;
    }
    this.#socket = socket;
    socket.onopen = () => {
      if (this.#socket !== socket) {
        return;
      }
      const identify: ClientMessage = { type: "identify", sessionToken: token };
      if (this.#lastSequence !== null) {
        identify.resumeAfter = this.#lastSequence;
      }
      socket.send(JSON.stringify(identify));
    };
    socket.onmessage = (message: MessageEvent) => {
      if (this.#socket !== socket) {
        return;
      }
      this.#dispatch(message.data);
    };
    socket.onclose = (event: CloseEvent) => {
      if (this.#socket !== socket) {
        return;
      }
      if (event.code === CLOSE_UNAUTHORIZED || event.code === CLOSE_BANNED) {
        this.#tokenRejected = true;
      }
      if (event.code === CLOSE_ENROLLMENT_REQUIRED) {
        this.#options.onEnrollmentRequired?.();
      }
      if (event.code === CLOSE_VERIFICATION_REQUIRED) {
        this.#options.onVerificationRequired?.();
      }
      this.#onDropped(
        event.reason.length > 0 ? event.reason : `connection closed (${String(event.code)})`,
      );
    };
    socket.onerror = () => {
      // The browser follows every error with a close event, which carries the reason.
    };
  }

  #onDropped(reason: string): void {
    if (this.#status === "closed") {
      return;
    }
    this.#socket = null;
    if (!this.#inOutage) {
      this.#inOutage = true;
      this.#options.onConnectionLost?.(reason);
    }
    this.#status = "reconnecting";
    const random = this.#options.random ?? Math.random;
    const delay = Math.max(
      reconnectDelayMs(this.#attempt, random),
      this.#retryAfterMs === null ? 0 : serverDelayMs(this.#retryAfterMs, random),
    );
    this.#retryAfterMs = null;
    this.#attempt += 1;
    const generation = this.#generation;
    this.#timer = (this.#options.setTimeout ?? setTimeout)(() => {
      this.#timer = null;
      if (this.#status === "reconnecting" && generation === this.#generation) {
        void this.#connect(generation);
      }
    }, delay);
  }

  #dispatch(data: unknown): void {
    if (typeof data !== "string") {
      return;
    }
    let parsed: unknown;
    try {
      parsed = JSON.parse(data);
    } catch {
      this.#options.onInvalidEvent?.(data, "frame is not JSON");
      return;
    }
    if (this.#validator !== null && !this.#validator(parsed)) {
      this.#options.onInvalidEvent?.(
        parsed,
        (this.#validator.errors ?? [])
          .map((e) => `${e.instancePath} ${e.message ?? ""}`)
          .join("; "),
      );
      return;
    }
    const frame = parsed as ServerMessage;
    switch (frame.type) {
      case "ready": {
        const hadCache = this.#lastSequence !== null;
        this.#status = "open";
        this.#attempt = 0;
        this.#inOutage = false;
        if (hadCache && !frame.resumed) {
          // The server could not replay the gap; whatever we hold is now unreliable.
          this.#lastSequence = null;
          this.#options.onResyncRequired?.();
        }
        // A server from before these fields replays the whole minute it holds, leaves nothing
        // out of it, and writes no `caughtUp`; one from before the rest leaves them out.
        const older: Partial<
          Pick<
            typeof frame,
            "replayComplete" | "catchUpFollows" | "replayedSince" | "webClientBuild" | "serverTime"
          >
        > = frame;
        this.#options.onReady?.({
          userId: frame.userId,
          resumed: frame.resumed,
          replayComplete: older.replayComplete ?? true,
          replayedSince: older.replayedSince ?? null,
          catchUpFollows: older.catchUpFollows ?? false,
          webClientBuild: older.webClientBuild ?? null,
          serverTime: older.serverTime ?? null,
        });
        break;
      }
      case "caughtUp":
        this.#options.onCaughtUp?.();
        break;
      case "event":
        this.#lastSequence = frame.sequence;
        // An event about a user reaches this connection once per community shared with them,
        // each copy with the same id; every copy after the first is dropped.
        if (frame.eventId != null) {
          if (this.#seenIds.has(frame.eventId)) {
            if (frame.widensAccess != null) {
              this.#options.onAccessWidened?.(frame.widensAccess);
            }
            break;
          }
          this.#seenIds.add(frame.eventId);
          this.#seenOrder.push(frame.eventId);
          if (this.#seenOrder.length > SEEN_EVENT_IDS) {
            const oldest = this.#seenOrder.shift();
            if (oldest !== undefined) {
              this.#seenIds.delete(oldest);
            }
          }
        }
        this.#options.onEvent?.(frame.event);
        if (frame.widensAccess != null) {
          this.#options.onAccessWidened?.(frame.widensAccess);
        }
        break;
      case "ephemeral":
        this.#options.onEphemeral?.(frame.event);
        break;
      case "error":
        // The server closes right after this; the close handler drives reconnection, after as
        // long as the frame says when it says, and, for `unauthorized` and `banned`, the token
        // refresh.
        if (frame.code === "unauthorized" || frame.code === "banned") {
          this.#tokenRejected = true;
        }
        if (frame.retryAfterSeconds != null) {
          this.#retryAfterMs = frame.retryAfterSeconds * 1000;
        }
        break;
    }
  }
}

let cachedValidator: ValidateFunction<ServerMessage> | null = null;

/** Compiles the `ServerMessage` schema once; ajv compilation is not free. */
export function compileValidator(): ValidateFunction<ServerMessage> {
  if (cachedValidator === null) {
    const ajv = new Ajv2020({ allErrors: false, strict: false });
    addFormats(ajv);
    // schemars emits these formats for Rust's unsigned integers (JetStream sequence numbers,
    // vote counts, player dimensions) and its small ones (role hues), and ajv-formats has no
    // entry for them.
    const unsigned = {
      type: "number" as const,
      validate: (n: number) => Number.isInteger(n) && n >= 0,
    };
    ajv.addFormat("uint64", unsigned);
    ajv.addFormat("uint32", unsigned);
    ajv.addFormat("int16", {
      type: "number" as const,
      validate: (n: number) => Number.isInteger(n) && n >= -32_768 && n <= 32_767,
    });
    ajv.addSchema(eventSchema, "protocol");
    const validator = ajv.getSchema<ServerMessage>("protocol#/$defs/ServerMessage");
    if (validator === undefined) {
      throw new Error("event_schema.json has no ServerMessage definition; rerun codegen");
    }
    cachedValidator = validator;
  }
  return cachedValidator;
}

/** `url` naming the languages the user reads, so the server writes its errors in them. */
function withLocale(url: string): string {
  const languages = acceptLanguage();
  if (languages === null) {
    return url;
  }
  const located = new URL(url);
  located.searchParams.set("locale", languages);
  return located.toString();
}
