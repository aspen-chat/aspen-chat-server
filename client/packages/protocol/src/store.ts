/**
 * The client's cache of server records, normalized by type and id.
 *
 * Every record the UI renders comes from here. REST responses are ingested into it and server
 * events are applied to it as JSON Merge Patches, so a record has one representation whether it
 * arrived by bootstrap, by a sideloaded read, or by the event stream. Nothing in this file does
 * I/O: `AspenSync` decides what to fetch and when, and this store only holds the results.
 *
 * Reads are organised around topics (see `Topic`). Each getter is memoized under one topic and
 * returns the same reference until a write touches that topic, which is what React's
 * `useSyncExternalStore` needs to skip re-renders. Writes are batched: a single event may touch
 * several topics, and every listener is notified once, after the whole write has been applied.
 */

import { isDm } from "./channels";
import {
  isUnread,
  communityDefaultLevel,
  kindNotifies,
  levelOf,
  placeMentions,
  tagsMe,
  unreadChannels,
  unreadPlaces,
  type ActivityView,
  type UnreadChannel,
} from "./notifyRules";
import {
  dmAccess,
  memberAccess,
  type CommunityPermissions,
  type OverrideGrant,
  type PermissionSet,
} from "./permissions";
import type {
  Attachment,
  BulkBan,
  HeldEntry,
  HeldMessage,
  ScheduledMessage,
  BotCommands,
  FrequentEmojiEntry,
  ChannelMute,
  CategoryMute,
  MuteInForce,
  ChosenPresence,
  ChannelVoice,
  EmojiReactions,
  Icon,
  Included,
  KeptMessage,
  LinkedMessage,
  Listener,
  MessageWindow,
  MissingKind,
  NotificationLevel,
  NotificationSetting,
  Pin,
  PluginInfo,
  ReactionSummary,
  Reactions,
  ReadState,
  SavedMessage,
  Topic,
  VoiceParticipantState,
} from "./storeTypes";
import type {
  Category,
  CategoryOverride,
  Channel,
  ChannelOverride,
  Community,
  CommunityBan,
  CommunityPlugin,
  CustomEmoji,
  DeploymentPermission,
  Invite,
  Message,
  MessageAnnotation,
  Poll,
  Role,
  ServerEvent,
  VoiceMute,
  VoiceParticipant,
  VoiceRing,
  VoiceSession,
  User,
  UserAnnotation,
  UserCommunity,
} from "./generated/events";
import type { components } from "./generated/openapi";
import { identityOf } from "./identity";
import { type ChannelMana, manaFullAt } from "./mana";
import { compareIds, compareInstants } from "./order";

type UserOnlineStatus = components["schemas"]["UserOnlineStatus"];

/**
 * Where a held message is shown: its channel's id, or, for the first reply of a thread not made
 * yet, `thread-of:<message>`.
 */
/**
 * Whether a held message is shown where it will be posted, not yet sent, rather than waiting
 * above the message box: one sent while its files were still uploading, until they are there
 * and their previews made. Once it waits for its channel's mana it waits with the rest.
 */
export function heldInPlace(held: HeldMessage): boolean {
  return held.waiting === "uploads" || (held.waiting === "preview" && held.awaitedUploads === true);
}

export function heldPlace(entry: HeldEntry): string {
  return entry.startsThreadOf === null
    ? entry.message.channelId
    : `thread-of:${entry.startsThreadOf}`;
}

/**
 * The most messages a channel's window holds. Extending it past this at one end drops
 * messages, and their records, from the other end, so a long scroll through history never
 * holds more than this many messages in memory; what was dropped is read again on the way back.
 */
export const WINDOW_MAX_MESSAGES = 300;
/**
 * How many messages a window followed live may grow to before its oldest are dropped: twice
 * the cap, because the reader may be reading the oldest of a full window when a message
 * arrives, and dropping them from under the reader would move what they are reading; by the
 * time this many have arrived, they have long since left.
 */
export const LIVE_WINDOW_MAX_MESSAGES = WINDOW_MAX_MESSAGES * 2;
/**
 * The most channels whose windows are kept. Past it, the windows longest unshown are dropped,
 * never one something shows, and a channel opened again reads its latest page afresh. Without
 * it a long session holds a window for every channel it ever opened, each followed live.
 */
export const KEPT_WINDOWS_MAX = 30;
/**
 * The most messages kept that no window holds: those that arrived in channels not followed
 * live, a dropped or replaced window's, and those read one at a time (a link's, a pin's, a
 * saved one). Past it the oldest go, but none that is still needed (`#needed`). Without it a
 * client left running holds every message its communities post.
 */
export const LOOSE_MESSAGES_MAX = 1000;
/**
 * The most people kept. Past it, those put longest ago go, but none something shows (a
 * subscriber to their topic) or a record held names (`#namedUsers`), with what is kept of them
 * per community (their roles and nickname there) and what plugins say of them; one shown again
 * is read again. Without it a long session among busy communities holds everyone who posted
 * while it ran.
 */
export const USERS_KEPT_MAX = 5_000;
/**
 * Where a pass letting people go past `USERS_KEPT_MAX` stops, so that the pass, which reads
 * every record held to find whom they name, comes once per this many people put, not per person.
 */
const USERS_KEPT_AFTER_TRIM = 4_500;
/**
 * The most of what is kept of people per community (their roles and nicknames there), past
 * which what is kept of anyone no longer held goes too, though no one was let go: events about
 * members tell of people the store never held.
 */
const MEMBERSHIPS_KEPT_MAX = 20_000;
/**
 * The most members a community's sample holds: the server's sample (`MEMBERS_PER_COMMUNITY`,
 * 100) and those who joined while the session ran, up to this; later joiners are left to the
 * next read of the sample, as anyone outside it is. Without it a session in a community people
 * keep joining holds, and keeps (`#namedUsers`), every one of them.
 */
export const MEMBERS_SAMPLED_MAX = 1_000;
/**
 * The most unread tags of the caller remembered by message and channel (`unreadTagIn`). Past it
 * those already read go, then the oldest; an edit or deletion of one let go leaves its channel's
 * count as the server last said it until the channel's read state is next read.
 */
export const UNREAD_TAGS_MAX = 5_000;
/** Where a pass letting unread tags go past `UNREAD_TAGS_MAX` stops, as `USERS_KEPT_AFTER_TRIM`. */
const UNREAD_TAGS_AFTER_TRIM = 4_500;
/**
 * The most threads kept. Past it the oldest go, but none shown, followed, muted, read, holding
 * a message waiting to be sent, or started from a message held, whose summary shows it; one
 * opened again is read again. Without it a session holds every thread its communities start.
 */
export const THREADS_KEPT_MAX = 1_000;
/** Where a pass letting threads go past `THREADS_KEPT_MAX` stops, as `USERS_KEPT_AFTER_TRIM`. */
const THREADS_KEPT_AFTER_TRIM = 900;
/**
 * The most kept of each kind of record read one at a time and named by nothing else: refusals
 * (`markMissing`), what links find, icons, the messages warnings are about, whether one person
 * is banned or muted in a community, channels removed, and held messages settled. Past it the
 * oldest go, but none something shows; what is let go is read again when shown, or, for what
 * guards a read in flight, long outlived the read.
 */
export const ONE_AT_A_TIME_KEPT_MAX = 1_000;

const NO_VOICE: ChannelVoice = { session: null, participants: [], rings: [] };

/**
 * How a REST read's records are judged against the stream. The server publishes an event before
 * it answers the request that made the change, so a response can carry a record older than an
 * event this store has applied: a read never overwrites a record the stream changed since the
 * read began, and never brings back a message the stream deleted since. `since` is the store's
 * clock (`now`) when the request was sent; without it the read is installed whole, as a
 * bootstrap is, whose events are held back and applied after it.
 */
export interface ReadOptions {
  readonly since?: number;
}

/**
 * How long the store remembers when an event last changed each record, and when it deleted
 * each message, for judging reads: longer than any request stays in flight (the server answers
 * or refuses one within its `request_seconds`, a minute, and the client's own retry of a read
 * waits `RATE_LIMIT_RETRY_MAX_MS` at most). A read that outlasts it is installed as if nothing
 * had changed.
 */
export const TOUCH_MEMORY_MS = 120_000;
/**
 * The most records and deletions remembered at once, past which the oldest are forgotten
 * early, so a deployment busier than this costs memory bounded here rather than its event rate
 * times two minutes.
 */
export const TOUCHES_MAX = 20_000;

/** How many of an emoji's reactors a summary names, as the server's `SUMMARY_USERS`. */
export const REACTION_SUMMARY_USERS = 4;

/** What the topic of a channel's window starts with, before the channel's id. */
const WINDOW_TOPIC = "messages:";

const EMPTY_IDS: readonly string[] = [];
const NO_PERMISSIONS: PermissionSet = new Set();
/** How many arrivals `arrivedAt`, and departures `departedAt`, remember. */
const MAX_ARRIVALS = 200;

const EMPTY_OVERRIDES: readonly never[] = [];
const NO_ANNOTATIONS: readonly never[] = [];
const NO_PLUGINS: readonly PluginInfo[] = [];
const NO_TYPERS: readonly string[] = [];
/** The most channels whose mana the store keeps: those viewed lately while busy. */
const MANA_KEPT = 32;

/** How many bulk bans a store keeps, the latest by id. */
const BULK_BANS_HELD = 20;

/**
 * Whether `a` is a later state of its bulk ban than `b`: one that has ended is later than one
 * running, and of two running, the one that has come to more of its accounts.
 */
export function furtherAlong(a: BulkBan, b: BulkBan): boolean {
  const ended = (ban: BulkBan) => ban.status !== "running";
  if (ended(a) !== ended(b)) {
    return ended(a);
  }
  return a.banned + a.skipped > b.banned + b.skipped;
}
const EMPTY_REACTIONS: Reactions = new Map();
const EMPTY_VOTES: ReadonlySet<number> = new Set();

function compareBySortIndex<T extends { sortIndex: number; name: string }>(a: T, b: T): number {
  return a.sortIndex - b.sortIndex || a.name.localeCompare(b.name);
}

/** Index at which `id` is, or would be inserted, in an ascending list of ids. */
function lowerBound(ids: readonly string[], id: string): number {
  let low = 0;
  let high = ids.length;
  while (low < high) {
    const mid = (low + high) >>> 1;
    const candidate = ids[mid];
    if (candidate !== undefined && candidate < id) {
      low = mid + 1;
    } else {
      high = mid;
    }
  }
  return low;
}

/**
 * Applies a JSON Merge Patch: every field present in `patch` is written, including `null`,
 * which clears a nullable field; absent fields are left alone. `type` and `serverEvent` are the
 * event's own tags and never part of the record.
 */
function mergePatch<T extends object>(record: T, patch: object): T {
  const next: Record<string, unknown> = { ...(record as Record<string, unknown>) };
  for (const [key, value] of Object.entries(patch)) {
    if (key === "type" || key === "serverEvent" || value === undefined) {
      continue;
    }
    next[key] = value;
  }
  return next as T;
}

/** `indexes` in ascending order, as the sets of the caller's votes are kept. */
function ascending(indexes: readonly number[]): number[] {
  return Array.from(indexes).sort((a, b) => a - b);
}

/** The record carried by a `create` event, without the event's own tags. */
function created<T extends object>(event: T & { type: "create"; serverEvent: string }): T {
  const record: Record<string, unknown> = { ...(event as Record<string, unknown>) };
  delete record.type;
  delete record.serverEvent;
  return record as T;
}

export class RecordStore {
  readonly #now: () => number;
  readonly #users = new Map<string, User>();
  /** Records the server says do not exist, by kind, so no one waits on them. */
  readonly #missing = new Set<`${MissingKind}:${string}`>();
  readonly #communities = new Map<string, Community>();
  readonly #channels = new Map<string, Channel>();
  readonly #categories = new Map<string, Category>();
  readonly #messages = new Map<string, Message>();
  /** What the caller finds at each message another links to, by the linked message's id. */
  readonly #links = new Map<string, LinkedMessage>();
  /** The messages warnings are about, deleted or not, by id; read only with their warnings. */
  readonly #warned = new Map<string, KeptMessage>();
  readonly #attachments = new Map<string, Attachment>();
  /**
   * The attachments of messages forgotten or removed during the batch under way, which its end
   * forgets too unless something still names or shows them (`#forgetUnnamedAttachments`).
   */
  readonly #letGo = new Set<string>();
  /** The caller's held messages, by id, in the order they were held. */
  readonly #heldMessages = new Map<string, HeldEntry>();
  /**
   * Held messages already posted or dropped, which a `202` read after their event must not
   * bring back.
   */
  readonly #settledHeld = new Set<string>();
  /**
   * The messages the caller scheduled for later, by id: every one the server holds, at most
   * the hundred it lets one person schedule. Each leaves as the server's does, by the events
   * that end a held message, or when a bootstrap no longer reads it.
   */
  readonly #scheduledMessages = new Map<string, ScheduledMessage>();
  /**
   * The bulk bans the caller asked for that this device has heard of, by id, the latest
   * [`BULK_BANS_HELD`] of them: a dialog follows one as its job goes.
   */
  readonly #bulkBans = new Map<string, BulkBan>();
  readonly #icons = new Map<string, Icon>();
  readonly #voiceSessions = new Map<string, VoiceSession>();
  /** `session -> user -> participant`. */
  readonly #voiceParticipants = new Map<string, Map<string, VoiceParticipantState>>();
  /** Session id → rung user id → ring. */
  readonly #voiceRings = new Map<string, Map<string, VoiceRing>>();
  /** `community -> user ids`, the sample of members the server returns per community. */
  readonly #members = new Map<string, Set<string>>();
  /** `user -> community ids`, the reverse of `#members`, for invalidating member lists. */
  readonly #memberOf = new Map<string, Set<string>>();
  readonly #reactions = new Map<string, Reactions>();
  /** Every community's own emoji, by id. */
  readonly #customEmoji = new Map<string, CustomEmoji>();
  /** The standing bans of the communities whose bans a read has brought, by community then user. */
  readonly #bans = new Map<string, Map<string, CommunityBan>>();
  /**
   * The cursor of the page after those read of each paged list, by its topic (`bans:<id>`,
   * `voiceMutes:<id>`, `invites:<id>`): the last answer's `nextCursor`, `null` once the server
   * said there is no further page. A list never read has none and is taken as whole.
   */
  readonly #listCursor = new Map<string, string | null>();
  /**
   * Whether a moderator's mute of someone stands, by `<communityId>:<userId>`, as read for that
   * one person (`AspenSync.loadVoiceMute`) and kept by events.
   */
  readonly #voiceMuteOf = new Map<string, boolean>();
  /**
   * The ban of someone standing in a community, `null` for none, by `<communityId>:<userId>`, as
   * read for that one person (`AspenSync.loadBan`) and kept by events.
   */
  readonly #banOf = new Map<string, CommunityBan | null>();
  /**
   * The standing server mutes of the communities whose mutes a read has brought, by community
   * then user.
   */
  readonly #voiceMutes = new Map<string, Map<string, VoiceMute>>();
  readonly #polls = new Map<string, Poll>();
  /** `poll -> option indices` the calling user voted for, for polls read with their votes. */
  readonly #myVotes = new Map<string, ReadonlySet<number>>();
  /** The options the caller wrote in, by poll, which an anonymous poll's record never says. */
  readonly #myWriteIns = new Map<string, ReadonlySet<number>>();
  readonly #readStates = new Map<string, ReadState>();
  /**
   * Channels and threads marked unread, which the lists showing them leave unread rather than
   * marking read as they show them, until opened again or posted in.
   */
  readonly #unreadHolds = new Set<string>();
  /** The caller's own setting of each channel: a mute, or kept unmuted in a muted category. */
  readonly #mutes = new Map<string, ChannelMute>();
  readonly #categoryMutes = new Map<string, CategoryMute>();
  /** What the caller chose to show of their presence, while it lasts. */
  #chosenPresence: ChosenPresence | null = null;
  /** The caller's notification settings: per channel, and per community. */
  readonly #channelLevels = new Map<string, NotificationLevel>();
  readonly #communityLevels = new Map<string, NotificationLevel>();
  readonly #categoryLevels = new Map<string, NotificationLevel>();
  readonly #collapsed = new Set<string>();
  /** The users the caller has blocked. */
  readonly #blocked = new Set<string>();
  /**
   * People the caller blocked on any deployment, by `identityOf`, this deployment's domain,
   * which names its own users' identities, and the caller's home's, whose records alone are
   * believed about where a user is from; `silenced` reads them.
   */
  #blockedIdentities: ReadonlySet<string> = new Set();
  #domain = "";
  #home: string | null = null;
  readonly #roles = new Map<string, Role>();
  /** Overrides by `channel/role` and `category/role`. */
  readonly #channelOverrides = new Map<string, ChannelOverride>();
  readonly #categoryOverrides = new Map<string, CategoryOverride>();
  /** `channel -> message -> pin`, for the channels whose pins have been loaded. */
  readonly #pins = new Map<string, Map<string, Pin>>();
  /** The caller's saved messages, `message -> save id`. */
  readonly #saved = new Map<string, string>();
  /** The threads the caller follows, every reply in which tells them. */
  readonly #follows = new Set<string>();
  /**
   * How far the caller has read each thread whose position a read brought, by thread: kept
   * apart from channels' read states, which say what is unread in the lists of channels.
   */
  readonly #threadReads = new Map<string, string>();
  /** How many people are online in each channel whose count has been read. */
  readonly #channelOnline = new Map<string, number>();
  /** When the stream last told each channel's online count, by the sync's clock. */
  readonly #channelOnlineToldAt = new Map<string, number>();
  /**
   * Who is typing in each channel, `channel -> user -> until` (by `now()`), in the order they
   * began. Never read from the server: only the event stream's `ephemeral` frames tell of it.
   */
  readonly #typing = new Map<string, Map<string, number>>();
  /**
   * The mana of channels viewed while it was below full, as last told: never read from the
   * server, only from the event stream's `ephemeral` frames. Kept for `MANA_KEPT` channels at
   * most, the latest told; what is read from it is worked out from its time (`manaAt`), so one
   * that has filled since reads as full.
   */
  readonly #mana = new Map<string, ChannelMana>();
  /** When messages that arrived while the app was open came, for drawing them arriving. */
  readonly #arrivals = new Map<string, number>();
  /** When messages deleted while the app was open went, for drawing them going. */
  readonly #departures = new Map<string, number>();
  readonly #commands = new Map<string, readonly BotCommands[]>();
  /** The emoji the user reacts with most, by the community they are for (`""` for a DM). */
  readonly #frequentEmoji = new Map<string, FrequentEmojiEntry>();
  /** How many times the user's own reactions have changed, for telling a read overtaken. */
  #reactionChanges = 0;
  /** What plugins say about each message, by message and then by annotation id. */
  readonly #annotations = new Map<string, Map<string, MessageAnnotation>>();
  /** Which message each held annotation is about, for the events that name only the id. */
  readonly #annotated = new Map<string, string>();
  /** What plugins say about each person whose annotations were read, by person and id. */
  readonly #userAnnotations = new Map<string, Map<string, UserAnnotation>>();
  #plugins: readonly PluginInfo[] = NO_PLUGINS;
  /** A community's use of each plugin, by community and plugin, for its plugins' managers. */
  readonly #communityPlugins = new Map<string, Map<string, CommunityPlugin>>();
  /** `community/user -> role ids` each member holds besides everyone's, as far as known. */
  readonly #memberRoles = new Map<string, readonly string[]>();
  /** `community/user -> nickname` of each member known to have one there. */
  readonly #nicknames = new Map<string, string>();
  /** What the caller may do across the deployment. */
  #deployment: ReadonlySet<DeploymentPermission> = new Set();
  /** How many report cases await review, for a reviewer, once read; and each change to them. */
  #openReports: number | undefined = undefined;
  #reportsChanges = 0;
  #emailChanges = 0;
  #securityChanges = 0;
  /** Each channel's window, the one shown longest ago first (`#trimWindows`). */
  readonly #windows = new Map<string, MessageWindow>();
  /**
   * The messages that may be in no window, the one that came to be so longest ago first; one a
   * window has since taken in is found out when its turn to go comes (`#trimLoose`).
   */
  readonly #loose = new Set<string>();
  /**
   * Messages seen that tag the caller and were unread then, by id, with their channel, the
   * oldest first: an edit or deletion of one while it is still unread changes the channel's
   * count of unread tags, which `AspenSync` then reads again, whether or not the message is
   * still held.
   */
  readonly #unreadTags = new Map<string, string>();
  /** The threads held, the one put longest ago first (`#trimThreads`). */
  readonly #threads = new Set<string>();
  /**
   * Whether the batch under way put people past `USERS_KEPT_MAX`, or what is kept of them per
   * community past `#membershipsTrimAt`; its end lets some go (`#trimPeople`), once all it
   * installs is in, so nobody it names is let go before what names them arrives.
   */
  #peopleOver = false;
  #membershipsTrimAt = MEMBERSHIPS_KEPT_MAX;
  /** As `#peopleOver`, for threads past `THREADS_KEPT_MAX` (`#trimThreads`). */
  #threadsOver = false;
  /** Invites by code, for the communities whose invite lists have been loaded. */
  readonly #invites = new Map<string, Invite>();
  #myUserId: string | null = null;
  /**
   * Communities the calling user belongs to, tracked separately from `#members` because the
   * member sample is capped and need not contain the caller.
   */
  readonly #myCommunities = new Set<string>();
  /** `community -> sortIndex` from the caller's own memberships: the order of their list. */
  readonly #myOrder = new Map<string, number>();
  /** The caller's DMs in the order the server listed them, most recently active first. */
  #dmOrder: string[] = [];
  /** The DMs `#dmOrder` holds, for asking whether one is listed without a pass over it. */
  readonly #dmListed = new Set<string>();
  /**
   * The cursor of the page of DMs after those listed, the last answer's `nextCursor`: `null`
   * once the server has listed every DM.
   */
  #dmsCursor: string | null = null;
  /**
   * The newest activity seen in each DM since it was listed: the id of its latest message, or
   * the DM's own id when it was made. Both are UUIDv7, so they compare by time, and anything
   * seen live is newer than the listing.
   */
  readonly #dmActivity = new Map<string, string>();
  /**
   * Channels that were held and then removed (deleted, or a DM the caller left), so a screen
   * showing one can tell it is gone rather than not yet read.
   */
  readonly #removedChannels = new Set<string>();
  /**
   * When an event last changed each record (`message:<id>`, `user:<id>`, `channel:<id>`,
   * `community:<id>`, `category:<id>`, `poll:<id>`, `reactions:<id>`,
   * `member:<community>:<user>`, `read:<channel>`), by the store's clock, oldest first, for
   * judging reads (`ReadOptions`); forgotten after `TOUCH_MEMORY_MS` or past `TOUCHES_MAX`.
   */
  readonly #touchedAt = new Map<string, number>();
  /** When an event deleted each message, kept as `#touchedAt` is, so no read brings one back. */
  readonly #tombstones = new Map<string, number>();

  readonly #listeners = new Map<Topic, Set<Listener>>();
  readonly #changeListeners = new Set<(topics: readonly Topic[]) => void>();
  readonly #memo = new Map<Topic, unknown>();
  readonly #dirty = new Set<Topic>();
  #batchDepth = 0;
  /**
   * While a read is being installed (`#settlingAccess`), the communities whose access changed
   * and has yet to be acted on; `null` otherwise.
   */
  #accessUnsettled: Set<string> | null = null;

  /** `now` stamps when participants speak; tests pass a fake clock. */
  constructor(options: { now?: () => number } = {}) {
    this.#now = options.now ?? (() => Date.now());
  }

  // ---------------------------------------------------------------------------------------
  // Subscriptions

  /** Registers for changes to one topic and returns the unsubscribe function. */
  readonly subscribe = (topic: Topic, listener: Listener): (() => void) => {
    let set = this.#listeners.get(topic);
    if (set === undefined) {
      set = new Set();
      this.#listeners.set(topic, set);
    }
    set.add(listener);
    if (topic.startsWith(WINDOW_TOPIC)) {
      this.#noteWindowShown(topic.slice(WINDOW_TOPIC.length));
    }
    return () => {
      set.delete(listener);
      if (set.size === 0) {
        this.#listeners.delete(topic);
      }
    };
  };

  // ---------------------------------------------------------------------------------------
  // Reads

  get myUserId(): string | null {
    return this.#myUserId;
  }

  /** Topic `me`. */
  me(): User | null {
    return this.#myUserId === null ? null : (this.#users.get(this.#myUserId) ?? null);
  }

  user(id: string): User | undefined {
    return this.#users.get(id);
  }

  /**
   * A cached user of this deployment by username, ignoring case, as a person types one; those
   * of other deployments share names with it, so they are left out.
   */
  userNamed(name: string): User | undefined {
    const wanted = name.toLowerCase();
    for (const user of this.#users.values()) {
      if (user.homeDomain == null && user.name.toLowerCase() === wanted) {
        return user;
      }
    }
    return undefined;
  }

  /**
   * Whether the server said there is no such record of `kind`; topic `<kind>:<id>`, the one its
   * record would come on, so whatever waits for it hears the answer either way.
   */
  missing(kind: MissingKind, id: string): boolean {
    return this.#missing.has(`${kind}:${id}`);
  }

  /**
   * Forgets every refusal held, each record marked missing and each link found unavailable, so
   * whatever shows one asks the server again; for when the caller's access may have grown. A
   * record installed forgets its own mark as it comes.
   */
  forgetRefusals(): void {
    this.#batch(() => {
      for (const key of this.#missing) {
        this.#touch(key);
      }
      this.#missing.clear();
      for (const [id, link] of Array.from(this.#links)) {
        if (link.state === "unavailable") {
          this.#links.delete(id);
          this.#touch(`link:${id}`);
        }
      }
    });
  }

  /** Notes that the server knows no such record, which ends any wait for it. */
  markMissing(kind: MissingKind, id: string): void {
    const key = `${kind}:${id}` as const;
    if (!this.#missing.has(key)) {
      this.#batch(() => {
        this.#missing.add(key);
        this.#trimOldest(this.#missing, ONE_AT_A_TIME_KEPT_MAX, (missing) => missing);
        this.#touch(key);
      });
    }
  }

  community(id: string): Community | undefined {
    return this.#communities.get(id);
  }

  /**
   * Whether the caller belongs to the community, as their own memberships say, whether or not
   * its record is held.
   */
  isMember(communityId: string): boolean {
    return this.#myCommunities.has(communityId);
  }

  /** Topic `channel:<id>`: whether the channel was held and has since been removed. */
  channelRemoved(id: string): boolean {
    return this.#removedChannels.has(id);
  }

  channel(id: string): Channel | undefined {
    return this.#channels.get(id);
  }

  /** Topic `link:<id>`: what the caller finds at a message another links to, once read. */
  linkedMessage(id: string): LinkedMessage | undefined {
    return this.#links.get(id);
  }

  /** Topic `warned:<id>`: a message a warning is about, as the warning shows it, once read. */
  warnedMessage(id: string): KeptMessage | undefined {
    return this.#warned.get(id);
  }

  category(id: string): Category | undefined {
    return this.#categories.get(id);
  }

  message(id: string): Message | undefined {
    return this.#messages.get(id);
  }

  attachment(id: string): Attachment | undefined {
    return this.#attachments.get(id);
  }

  /**
   * Topic `held:<place>`: the caller's messages held for their previews where `place` is
   * (`heldPlace`), a channel or a thread not made yet.
   */
  heldMessages(place: string): readonly HeldEntry[] {
    return this.#memoized(`held:${place}`, () =>
      Array.from(this.#heldMessages.values()).filter((entry) => heldPlace(entry) === place),
    );
  }

  /** A held message's entry, when the store holds it. */
  heldMessage(id: string): HeldEntry | undefined {
    return this.#heldMessages.get(id);
  }

  /**
   * Keeps a message the server held, as a request's answer tells it, unless the stream told of
   * it first: its record there is the newer, and one already posted or dropped is not brought
   * back.
   */
  putHeldMessage(message: HeldMessage): void {
    if (this.#settledHeld.has(message.id) || this.#heldMessages.has(message.id)) {
      return;
    }
    this.#batch(() => {
      this.#heldMessages.set(message.id, { message, failure: null, startsThreadOf: null });
      this.#touch(`held:${message.channelId}`);
    });
  }

  /**
   * Replaces the held messages with those the server holds, keeping those it dropped, which
   * only this app still shows.
   */
  replaceHeldMessages(messages: readonly HeldMessage[]): void {
    this.#batch(() => {
      for (const [id, entry] of this.#heldMessages) {
        if (entry.failure === null) {
          this.#heldMessages.delete(id);
          this.#touch(`held:${heldPlace(entry)}`);
        }
      }
      for (const message of messages) {
        this.putHeldMessage(message);
      }
    });
  }

  /** Lets a dropped held message go, or one sent again. */
  forgetHeldMessage(id: string): void {
    const entry = this.#heldMessages.get(id);
    if (entry !== undefined) {
      this.#batch(() => {
        this.#heldMessages.delete(id);
        this.#touch(`held:${heldPlace(entry)}`);
      });
    }
  }

  /**
   * Topic `scheduled:<channelId>`: the messages the caller scheduled for later in a channel,
   * the soonest due first, those that failed and those waiting for the channel's mana among
   * them.
   */
  scheduledMessages(channelId: string): readonly ScheduledMessage[] {
    return this.#memoized(`scheduled:${channelId}`, () =>
      Array.from(this.#scheduledMessages.values())
        .filter((scheduled) => scheduled.channelId === channelId)
        .sort((a, b) => compareInstants(a.sendAt, b.sendAt) || compareIds(a.id, b.id)),
    );
  }

  scheduledMessage(id: string): ScheduledMessage | undefined {
    return this.#scheduledMessages.get(id);
  }

  /** Keeps a scheduled message as the stream told it, in place of what was held of it. */
  #putScheduledMessage(scheduled: ScheduledMessage): void {
    const held = this.#scheduledMessages.get(scheduled.id);
    this.#scheduledMessages.set(scheduled.id, scheduled);
    this.#touch(`scheduled:${scheduled.channelId}`);
    if (held !== undefined && held.channelId !== scheduled.channelId) {
      this.#touch(`scheduled:${held.channelId}`);
    }
  }

  /**
   * Keeps a scheduled message a request made, unless the stream told of it first: its record
   * there is the newer, and one already posted or deleted is not brought back.
   */
  fillScheduledMessage(scheduled: ScheduledMessage): void {
    if (this.#scheduledMessages.has(scheduled.id) || this.#settledHeld.has(scheduled.id)) {
      return;
    }
    this.#batch(() => {
      this.#putScheduledMessage(scheduled);
    });
  }

  /** Replaces the scheduled messages held with `scheduled`, the complete list a bootstrap read. */
  replaceScheduledMessages(scheduled: readonly ScheduledMessage[]): void {
    this.#batch(() => {
      for (const id of Array.from(this.#scheduledMessages.keys())) {
        this.forgetScheduledMessage(id);
      }
      for (const message of scheduled) {
        this.#putScheduledMessage(message);
      }
    });
  }

  /** Lets go of a scheduled message that was posted, deleted, or dropped. */
  forgetScheduledMessage(id: string): void {
    const scheduled = this.#scheduledMessages.get(id);
    if (scheduled !== undefined) {
      this.#batch(() => {
        this.#scheduledMessages.delete(id);
        this.#touch(`scheduled:${scheduled.channelId}`);
      });
    }
  }

  /** Topic `bulkBan:<id>`: a bulk ban the caller asked for, as far as its job has come. */
  bulkBan(id: string): BulkBan | undefined {
    return this.#bulkBans.get(id);
  }

  /**
   * Keeps a bulk ban as an event or a read told it, unless what is held is further along: its
   * counts only grow and it ends once, so the record further along is the newer, whichever
   * arrived last.
   */
  putBulkBan(bulkBan: BulkBan): void {
    const held = this.#bulkBans.get(bulkBan.id);
    if (held !== undefined && !furtherAlong(bulkBan, held)) {
      return;
    }
    this.#batch(() => {
      this.#bulkBans.set(bulkBan.id, bulkBan);
      this.#touch(`bulkBan:${bulkBan.id}`);
      if (this.#bulkBans.size > BULK_BANS_HELD) {
        const oldest = Array.from(this.#bulkBans.keys()).sort(compareIds)[0];
        if (oldest !== undefined) {
          this.#bulkBans.delete(oldest);
          this.#touch(`bulkBan:${oldest}`);
        }
      }
    });
  }

  /** Topic `voice:<channelId>`: the call on the channel and who is in it. */
  channelVoice(channelId: string): ChannelVoice {
    return this.#memoized(`voice:${channelId}`, () => {
      const session = Array.from(this.#voiceSessions.values()).find((s) => s.channel === channelId);
      if (session === undefined) {
        return NO_VOICE;
      }
      const participants = Array.from(this.#voiceParticipants.get(session.id)?.values() ?? []).sort(
        (a, b) => compareInstants(a.joinedAt, b.joinedAt),
      );
      const rings = Array.from(this.#voiceRings.get(session.id)?.values() ?? []);
      return { session, participants, rings };
    });
  }

  /**
   * Topic `rings`: the calls ringing the caller, in DMs and group DMs, including rings that have
   * run out by the clock (see `ChannelVoice.rings`).
   */
  myRings(): readonly VoiceRing[] {
    return this.#memoized("rings", () => {
      const me = this.#myUserId;
      return Array.from(this.#voiceRings.values()).flatMap((rings) =>
        Array.from(rings.values()).filter((ring) => ring.user === me),
      );
    });
  }

  /** Topic `roles:<communityId>`: the community's roles, lowest first. */
  roles(communityId: string): readonly Role[] {
    return this.#memoized(`roles:${communityId}`, () =>
      Array.from(this.#roles.values())
        .filter((r) => r.community === communityId)
        .sort((a, b) => a.position - b.position),
    );
  }

  /** Topic `emoji:<communityId>`: the community's own emoji, by name. */
  customEmoji(communityId: string): readonly CustomEmoji[] {
    return this.#memoized(`emoji:${communityId}`, () =>
      Array.from(this.#customEmoji.values())
        .filter((e) => e.community === communityId)
        .sort((a, b) => a.name.localeCompare(b.name)),
    );
  }

  /**
   * Topic `bans:<communityId>`: the community's standing bans, newest first, or `undefined`
   * before a read has brought them (`AspenSync.loadBans`); events then keep them.
   */
  bans(communityId: string): readonly CommunityBan[] | undefined {
    return this.#memoized(`bans:${communityId}`, () => {
      const held = this.#bans.get(communityId);
      return held === undefined
        ? undefined
        : Array.from(held.values()).sort((a, b) => compareInstants(b.bannedAt, a.bannedAt));
    });
  }

  /**
   * Topic `voiceMutes:<communityId>`: the community's standing server mutes, newest first, or
   * `undefined` before a read has brought them (`AspenSync.loadVoiceMutes`); events then keep
   * them.
   */
  voiceMutes(communityId: string): readonly VoiceMute[] | undefined {
    return this.#memoized(`voiceMutes:${communityId}`, () => {
      const held = this.#voiceMutes.get(communityId);
      return held === undefined
        ? undefined
        : Array.from(held.values()).sort((a, b) => compareInstants(b.mutedAt, a.mutedAt));
    });
  }

  /**
   * Whether the list of `topic` (`bans:<id>`, `voiceMutes:<id>`, `invites:<id>`) holds every
   * record the server has, so there is no further page to read.
   */
  listComplete(topic: string): boolean {
    return this.listCursor(topic) === null;
  }

  /**
   * The cursor that asks for the page after those read of the list of `topic`; `null` when the
   * server said there is none, or the list was never read.
   */
  listCursor(topic: string): string | null {
    return this.#listCursor.get(topic) ?? null;
  }

  /**
   * Keeps the first page of a community's standing server mutes in place of what was held;
   * `nextCursor` is the answer's, `null` when the page was the last.
   */
  replaceVoiceMutes(
    communityId: string,
    mutes: readonly VoiceMute[],
    nextCursor: string | null,
  ): void {
    this.#batch(() => {
      this.#voiceMutes.set(communityId, new Map(mutes.map((m) => [m.user, m])));
      this.#listCursor.set(`voiceMutes:${communityId}`, nextCursor);
      this.#touch(`voiceMutes:${communityId}`);
    });
  }

  /** Adds a later page of a community's standing server mutes to what is held. */
  appendVoiceMutes(
    communityId: string,
    mutes: readonly VoiceMute[],
    nextCursor: string | null,
  ): void {
    this.#batch(() => {
      const held = this.#voiceMutes.get(communityId) ?? new Map<string, VoiceMute>();
      for (const mute of mutes) {
        held.set(mute.user, mute);
      }
      this.#voiceMutes.set(communityId, held);
      this.#listCursor.set(`voiceMutes:${communityId}`, nextCursor);
      this.#touch(`voiceMutes:${communityId}`);
    });
  }

  /**
   * Topic `voiceMute:<communityId>:<userId>`: whether a moderator's mute of `userId` stands in
   * `communityId`, from the community's mutes when they say, or from a read of that one
   * person's; `undefined` while unknown.
   */
  voiceMuted(communityId: string, userId: string): boolean | undefined {
    const held = this.#voiceMutes.get(communityId);
    if (held?.has(userId) === true) {
      return true;
    }
    const known = this.#voiceMuteOf.get(`${communityId}:${userId}`);
    if (known !== undefined) {
      return known;
    }
    return held !== undefined && this.listComplete(`voiceMutes:${communityId}`) ? false : undefined;
  }

  /**
   * Topic `ban:<communityId>:<userId>`: the ban of `userId` standing in `communityId`, from the
   * community's ban list when it holds it, else as read for that one person; `null` when none
   * stands, `undefined` while unknown.
   */
  standingBan(communityId: string, userId: string): CommunityBan | null | undefined {
    const listed = this.#bans.get(communityId)?.get(userId);
    if (listed !== undefined) {
      return listed;
    }
    const known = this.#banOf.get(`${communityId}:${userId}`);
    if (known !== undefined) {
      return known;
    }
    return this.#bans.has(communityId) && this.listComplete(`bans:${communityId}`)
      ? null
      : undefined;
  }

  /** Keeps the ban of `userId` standing in `communityId`, or `null` for none, as read. */
  setStandingBan(communityId: string, userId: string, ban: CommunityBan | null): void {
    this.#batch(() => {
      this.#banOf.set(`${communityId}:${userId}`, ban);
      this.#touch(`ban:${communityId}:${userId}`);
      this.#trimOldest(this.#banOf, ONE_AT_A_TIME_KEPT_MAX, (key) => `ban:${key}`);
    });
  }

  /** Keeps whether a moderator's mute of `userId` stands in `communityId`, as read. */
  setVoiceMuted(communityId: string, userId: string, muted: boolean): void {
    this.#batch(() => {
      this.#voiceMuteOf.set(`${communityId}:${userId}`, muted);
      this.#touch(`voiceMute:${communityId}:${userId}`);
      this.#trimOldest(this.#voiceMuteOf, ONE_AT_A_TIME_KEPT_MAX, (key) => `voiceMute:${key}`);
    });
  }

  /**
   * Keeps the first page of a community's standing bans in place of what was held;
   * `nextCursor` is the answer's, `null` when the page was the last.
   */
  replaceBans(communityId: string, bans: readonly CommunityBan[], nextCursor: string | null): void {
    this.#batch(() => {
      this.#bans.set(communityId, new Map(bans.map((b) => [b.user, b])));
      this.#listCursor.set(`bans:${communityId}`, nextCursor);
      this.#touch(`bans:${communityId}`);
    });
  }

  /** Adds a later page of a community's standing bans to what is held. */
  appendBans(communityId: string, bans: readonly CommunityBan[], nextCursor: string | null): void {
    this.#batch(() => {
      const held = this.#bans.get(communityId) ?? new Map<string, CommunityBan>();
      for (const ban of bans) {
        held.set(ban.user, ban);
      }
      this.#bans.set(communityId, held);
      this.#listCursor.set(`bans:${communityId}`, nextCursor);
      this.#touch(`bans:${communityId}`);
    });
  }

  /** One custom emoji by id, under its community's `emoji:<communityId>` topic. */
  customEmojiById(id: string): CustomEmoji | undefined {
    return this.#customEmoji.get(id);
  }

  /**
   * Topic `roles:<communityId>`: the roles a member holds besides everyone's, or `undefined`
   * when no read has said.
   */
  memberRoles(communityId: string, userId: string): readonly string[] | undefined {
    return this.#memberRoles.get(`${communityId}/${userId}`);
  }

  /**
   * Topic `nicknames:<communityId>`: the name a member chose in the community, which it shows
   * in place of their display name, or `undefined` when they chose none or no read has said.
   */
  nickname(communityId: string, userId: string): string | undefined {
    return this.#nicknames.get(`${communityId}/${userId}`);
  }

  /** Topic `nicknames:<communityId>`: `user -> nickname` for every member known to have one. */
  nicknames(communityId: string): ReadonlyMap<string, string> {
    return this.#memoized(`nicknames:${communityId}`, () => {
      const prefix = `${communityId}/`;
      const found = new Map<string, string>();
      for (const [key, nickname] of this.#nicknames) {
        if (key.startsWith(prefix)) {
          found.set(key.slice(prefix.length), nickname);
        }
      }
      return found;
    });
  }

  /** Topic `overrides:<channelId>`. */
  channelOverrides(channelId: string): readonly ChannelOverride[] {
    return this.#memoized(`overrides:${channelId}`, () =>
      Array.from(this.#channelOverrides.values()).filter((o) => o.channel === channelId),
    );
  }

  /** Topic `overrides:<categoryId>`. */
  categoryOverrides(categoryId: string): readonly CategoryOverride[] {
    return this.#memoized(`overrides:${categoryId}`, () =>
      Array.from(this.#categoryOverrides.values()).filter((o) => o.category === categoryId),
    );
  }

  /**
   * Topic `access:<communityId>`: what `userId` (the caller by default) may do across a
   * community, or `null` when they are not known to be a member.
   */
  access(communityId: string, userId?: string): CommunityPermissions | null {
    const compute = (user: string | null): CommunityPermissions | null => {
      const community = this.#communities.get(communityId);
      if (community === undefined || user === null) {
        return null;
      }
      const holds = this.#memberRoles.get(`${communityId}/${user}`);
      const owner = community.owner === user;
      // Only the caller's moderation is known; anyone else is resolved as a member.
      const moderator = user === this.#myUserId && this.moderator;
      return memberAccess(holds, owner, moderator, () => this.roles(communityId));
    };
    if (userId !== undefined && userId !== this.#myUserId) {
      return compute(userId);
    }
    return this.#memoized(`access:${communityId}`, () => compute(this.#myUserId));
  }

  /**
   * What `userId` may do in a channel, given what they may do across its community: its
   * category's overrides and then its own, or its parent's for a thread. A category the store
   * does not hold is one whose own overrides hide it from the caller (the server sends no
   * other), so it counts as denying View channel, which the channel's own overrides may grant
   * again; what else it denies or allows is not known here, and the server decides.
   */
  permissionsIn(channelId: string, access: CommunityPermissions): PermissionSet {
    const channel = this.#channels.get(channelId);
    const governing =
      channel?.parentChannel != null ? this.#channels.get(channel.parentChannel) : channel;
    if (governing === undefined) {
      return NO_PERMISSIONS;
    }
    const category = governing.parentCategory;
    let categoryLayer: readonly OverrideGrant[] = EMPTY_OVERRIDES;
    if (category != null) {
      if (this.#categories.has(category)) {
        categoryLayer = this.categoryOverrides(category);
      } else {
        const everyone =
          governing.community == null
            ? undefined
            : this.roles(governing.community).find((r) => r.everyone);
        if (everyone !== undefined) {
          categoryLayer = [{ role: everyone.id, allow: [], deny: ["viewChannel"] }];
        }
      }
    }
    return access.inChannel(categoryLayer, this.channelOverrides(governing.id));
  }

  /**
   * Topic `channelAccess:<channelId>`: what the caller may do in a channel. In a DM (or a
   * thread in one) that is every channel permission; in a channel of a community they are not
   * known to be in, nothing.
   */
  channelAccess(channelId: string): PermissionSet {
    return this.#memoized(`channelAccess:${channelId}`, () => {
      const channel = this.#channels.get(channelId);
      if (channel === undefined) {
        return NO_PERMISSIONS;
      }
      if (channel.community == null) {
        // A moderator reading a DM they are not in may only look, and take things away.
        const parent =
          channel.parentChannel != null ? this.#channels.get(channel.parentChannel) : channel;
        const recipient =
          this.#myUserId !== null && (parent?.recipients ?? []).includes(this.#myUserId);
        // A block, or notices from the system account, leave a DM to be read and nothing more.
        const readOnly =
          recipient &&
          (this.blockedDmPeer(channelId) !== null || this.systemDmPeer(channelId) !== null);
        return dmAccess(recipient, readOnly, this.moderator);
      }
      const access = this.access(channel.community);
      return access === null ? NO_PERMISSIONS : this.permissionsIn(channelId, access);
    });
  }

  /**
   * Records the roles and nicknames of members a search or a read found, without making them
   * part of the community's member sample, which stays what the community read gave.
   */
  noteMemberships(memberships: readonly UserCommunity[], options: ReadOptions = {}): void {
    this.#batch(() => {
      for (const membership of memberships) {
        if (this.#fresh(`member:${membership.community}:${membership.user}`, options.since)) {
          this.#setMemberRoles(membership.community, membership.user, membership.roles);
          this.#setNickname(membership.community, membership.user, membership.nickname);
        }
      }
    });
  }

  /**
   * When a message arrived, if it came while the app was open, by the stream or as the caller
   * sent it, rather than with a read of history; for drawing it arriving.
   */
  arrivedAt(messageId: string): number | undefined {
    return this.#arrivals.get(messageId);
  }

  /** When a message was deleted, if that happened while the app was open; for drawing it going. */
  departedAt(messageId: string): number | undefined {
    return this.#departures.get(messageId);
  }

  /** Topic `pins:<channelId>`: the channel's pins in their order, or `undefined` until loaded. */
  pins(channelId: string): readonly Pin[] | undefined {
    return this.#memoized(`pins:${channelId}`, () => {
      const pins = this.#pins.get(channelId);
      return pins === undefined
        ? undefined
        : Array.from(pins.values()).sort((a, b) => a.sortIndex - b.sortIndex);
    });
  }

  /**
   * Topic `channel-online:<channelId>`: how many people who may view the channel are online,
   * or `undefined` until read.
   */
  channelOnline(channelId: string): number | undefined {
    return this.#channelOnline.get(channelId);
  }

  /**
   * Installs a channel's online count as read by a request sent at `since`, unless the stream
   * told a count after that, which is newer.
   */
  setChannelOnline(channelId: string, online: number, since: number): void {
    const told = this.#channelOnlineToldAt.get(channelId);
    if (told !== undefined && told > since) {
      return;
    }
    this.#installChannelOnline(channelId, online);
  }

  /** Installs a channel's online count as the stream told it at `at`. */
  noteChannelOnline(channelId: string, online: number, at: number): void {
    this.#channelOnlineToldAt.set(channelId, at);
    this.#installChannelOnline(channelId, online);
  }

  #installChannelOnline(channelId: string, online: number): void {
    if (this.#channelOnline.get(channelId) === online) {
      return;
    }
    this.#batch(() => {
      this.#channelOnline.set(channelId, online);
      this.#touch(`channel-online:${channelId}`);
    });
  }

  /** Installs a channel's pins as read, replacing what was held. */
  setPins(channelId: string, pins: readonly Pin[]): void {
    this.#batch(() => {
      this.#pins.set(channelId, new Map(pins.map((p) => [p.messageId, p])));
      this.#touch(`pins:${channelId}`);
    });
  }

  /**
   * What the plugins the deployment runs say about a message, oldest first. An annotation of a
   * plugin it no longer runs is passed over.
   */
  annotations(messageId: string): readonly MessageAnnotation[] {
    return this.#memoized(`annotations:${messageId}`, () => {
      const held = this.#annotations.get(messageId);
      if (held === undefined) {
        return NO_ANNOTATIONS;
      }
      return Array.from(held.values())
        .filter((a) => this.plugin(a.plugin) !== undefined)
        .sort((a, b) => compareIds(a.id, b.id));
    });
  }

  /** What the plugins the deployment runs say about a person; `undefined` until read. */
  userAnnotations(userId: string): readonly UserAnnotation[] | undefined {
    return this.#memoized(`userAnnotations:${userId}`, () => {
      const held = this.#userAnnotations.get(userId);
      if (held === undefined) {
        return undefined;
      }
      return Array.from(held.values())
        .filter((a) => this.plugin(a.plugin) !== undefined)
        .sort((a, b) => compareIds(a.id, b.id));
    });
  }

  /** The plugins the deployment runs, in its order. */
  plugins(): readonly PluginInfo[] {
    return this.#plugins;
  }

  plugin(id: string): PluginInfo | undefined {
    return this.#plugins.find((p) => p.id === id);
  }

  /**
   * The plugin that adds the kind of channel named `pluginType` (`Channel.pluginType`), and the
   * kind; `undefined` when no plugin the deployment runs does.
   */
  pluginKind(
    pluginType: string,
  ): { plugin: PluginInfo; kind: PluginInfo["channelTypes"][number] } | undefined {
    for (const plugin of this.#plugins) {
      const kind = plugin.channelTypes.find((k) => k.pluginType === pluginType);
      if (kind !== undefined) {
        return { plugin, kind };
      }
    }
    return undefined;
  }

  /** A community's use of each plugin, for its plugins' managers; `undefined` until read. */
  communityPlugins(communityId: string): readonly CommunityPlugin[] | undefined {
    return this.#memoized(`communityPlugins:${communityId}`, () => {
      const held = this.#communityPlugins.get(communityId);
      return held === undefined ? undefined : Array.from(held.values());
    });
  }

  /**
   * Topic `commands:<channelId>`: each bot that can see the channel and has commands, with
   * them, or `undefined` until loaded or once something that may change them has happened.
   */
  commands(channelId: string): readonly BotCommands[] | undefined {
    return this.#commands.get(channelId);
  }

  /** Installs a channel's commands as read. */
  setCommands(channelId: string, commands: readonly BotCommands[]): void {
    this.#batch(() => {
      this.#commands.set(channelId, commands);
      this.#touch(`commands:${channelId}`);
    });
  }

  /**
   * Drops every channel's commands, to be read again where they are shown. Which bots can see
   * a channel follows memberships, roles, and overrides, which the server resolves; a change
   * to any of them is rare enough that asking again beats resolving it here.
   */
  #forgetCommands(): void {
    for (const channelId of this.#commands.keys()) {
      this.#touch(`commands:${channelId}`);
    }
    this.#commands.clear();
  }

  /**
   * Topic `frequentEmoji:<community>`: the emoji the user reacts with most where they are, in
   * `communityId` or (`null`) a DM; `undefined` until read.
   */
  frequentEmoji(communityId: string | null): FrequentEmojiEntry | undefined {
    return this.#frequentEmoji.get(communityId ?? "");
  }

  /**
   * How many times the user's own reactions have changed, or may have (a bootstrap, which follows
   * whatever the stream missed); a read notes it as it starts.
   */
  get reactionChanges(): number {
    return this.#reactionChanges;
  }

  /**
   * Installs the emoji the user reacts with most in `communityId` (`null`: a DM), as read by a
   * request started when `reactionChanges` was `asOf`. A reaction that came or went while it
   * was answered may not be counted in it, so it is kept to show but read again.
   */
  setFrequentEmoji(communityId: string | null, emoji: readonly string[], asOf: number): void {
    const key = communityId ?? "";
    this.#batch(() => {
      this.#frequentEmoji.set(key, { emoji, stale: asOf !== this.#reactionChanges });
      this.#touch(`frequentEmoji:${key}`);
    });
  }

  /**
   * Marks every list of the user's most used emoji to be read again, keeping it to show
   * meanwhile: the server counts them from the user's reactions, one of which has just come
   * or gone, on this device or another, or may have while the stream was away.
   */
  #staleFrequentEmoji(): void {
    this.#reactionChanges += 1;
    for (const [key, entry] of this.#frequentEmoji) {
      if (!entry.stale) {
        this.#frequentEmoji.set(key, { ...entry, stale: true });
        this.#touch(`frequentEmoji:${key}`);
      }
    }
  }

  /** Topic `icon:<id>`. */
  icon(id: string): Icon | undefined {
    return this.#icons.get(id);
  }

  /** Caches an icon record read or uploaded by the caller. Icons never change once confirmed. */
  putIcon(icon: Icon): void {
    this.#batch(() => {
      this.#icons.delete(icon.id);
      this.#icons.set(icon.id, icon);
      this.#trimOldest(this.#icons, ONE_AT_A_TIME_KEPT_MAX, (id) => `icon:${id}`);
      this.#missing.delete(`icon:${icon.id}`);
      this.#touch(`icon:${icon.id}`);
    });
  }

  /** Topic `poll:<id>`. */
  poll(id: string): Poll | undefined {
    return this.#polls.get(id);
  }

  /** Topic `poll:<id>`: the options the calling user has voted for on the poll. */
  myVotes(pollId: string): ReadonlySet<number> {
    return this.#myVotes.get(pollId) ?? EMPTY_VOTES;
  }

  /** Topic `poll:<id>`: the options the calling user wrote in on the poll and still stand. */
  myWriteIns(pollId: string): ReadonlySet<number> {
    return this.#myWriteIns.get(pollId) ?? EMPTY_VOTES;
  }

  /** Topic `read:<channelId>`: how far the caller has read the channel, if it is tracked. */
  readState(channelId: string): ReadState | undefined {
    return this.#readStates.get(channelId);
  }

  /** Topic `read:<channelId>`: whether the channel holds a message by someone else not yet read. */
  unread(channelId: string): boolean {
    return isUnread(this.#readStates.get(channelId));
  }

  /**
   * Topic `read:<channelId>`: how many unread messages in the channel tag the caller. They
   * count in muted channels too, which is how a tag reaches someone through a mute.
   */
  mentions(channelId: string): number {
    return this.#readStates.get(channelId)?.mentions ?? 0;
  }

  /**
   * Topic `unread`: the unread tags of the caller across a community's channels, or across
   * their DMs with `UNREAD_DMS`.
   */
  placeMentions(place: string): number {
    return placeMentions(place, this.#readStates, this.#channels);
  }

  /**
   * Topic `notifications`: how much of a channel the caller wants to be told of (a thread
   * follows its parent): their setting for the channel, else for its category, else for its
   * community, else every message of a DM or of a small community's channel and tags in a large
   * one. `own` is the channel's own setting, if it has one, and `inherited` what the level
   * would be without it.
   */
  notificationLevel(channelId: string): {
    level: NotificationLevel;
    own: NotificationLevel | null;
    inherited: NotificationLevel;
  } {
    const channel = this.#channels.get(channelId);
    const place =
      channel?.parentChannel != null ? this.#channels.get(channel.parentChannel) : channel;
    const own = this.#channelLevels.get(place?.id ?? channelId) ?? null;
    const category =
      place?.parentCategory == null ? undefined : this.#categoryLevels.get(place.parentCategory);
    const community =
      place?.community == null ? undefined : this.#communityLevels.get(place.community);
    return levelOf(place, own, category, community, this.#small(place?.community));
  }

  /**
   * Topic `notifications`: the level a community's channels take when the caller has set
   * nothing for them or their category or community: every message in a small community,
   * tags in a large one.
   */
  communityDefaultNotificationLevel(communityId: string): NotificationLevel {
    return communityDefaultLevel(this.#small(communityId));
  }

  /** Whether a community is small, by its record; one not held counts as large. */
  #small(communityId: string | null | undefined): boolean {
    return communityId != null && this.#communities.get(communityId)?.small === true;
  }

  /** Topic `notifications`: the caller's setting for a community, if they made one. */
  communityNotificationLevel(communityId: string): NotificationLevel | null {
    return this.#communityLevels.get(communityId) ?? null;
  }

  /**
   * Topic `notifications`: the caller's setting for a category (`own`), if they made one, and
   * what its channels without one of their own take without it (`inherited`): the community's,
   * else the community's default.
   */
  categoryNotificationLevel(
    categoryId: string,
    communityId: string,
  ): { own: NotificationLevel | null; inherited: NotificationLevel } {
    return {
      own: this.#categoryLevels.get(categoryId) ?? null,
      inherited:
        this.#communityLevels.get(communityId) ??
        this.communityDefaultNotificationLevel(communityId),
    };
  }

  /**
   * Whether a message should notify the caller: someone else's, not someone they blocked here
   * or elsewhere, still unread, in a channel not muted, and at a level that asks for it or in a
   * thread they follow.
   */
  notifies(message: Message): boolean {
    if (message.author === this.#myUserId || this.silenced(message.author)) {
      return false;
    }
    if (!kindNotifies(message)) {
      return false;
    }
    const channel = this.#channels.get(message.channelId);
    const place = channel?.parentChannel ?? message.channelId;
    // A mute that ran out is gone already: `AspenSync` ends it by the clock.
    if (this.#muted(place)) {
      return false;
    }
    const read = this.#threadReads.get(message.channelId) ?? this.#readStates.get(place)?.lastRead;
    if (read !== undefined && message.id <= read) {
      return false;
    }
    if (this.#follows.has(message.channelId)) {
      return true;
    }
    const { level } = this.notificationLevel(message.channelId);
    return level === "all" || (level === "tags" && this.mentionsMe(message));
  }

  /**
   * Whether a message belongs to `view` of the caller's activity feed, as the server reads that
   * view (`ActivityView`): someone else's, not someone they blocked, saying something of its
   * own, in a channel not muted, and then by the view. `notifying` is `notifies`.
   */
  inActivity(message: Message, view: ActivityView): boolean {
    if (view === "notifying") {
      return this.notifies(message);
    }
    if (
      message.author === this.#myUserId ||
      this.silenced(message.author) ||
      !kindNotifies(message)
    ) {
      return false;
    }
    const channel = this.#channels.get(message.channelId);
    // A thread whose parent channel is gone went with it, as the server reads the feed.
    if (
      channel?.ty === "thread" &&
      (channel.parentChannel == null || !this.#channels.has(channel.parentChannel))
    ) {
      return false;
    }
    const place = channel?.parentChannel ?? message.channelId;
    if (this.#muted(place)) {
      return false;
    }
    switch (view) {
      case "all":
        return true;
      case "mentions":
        return this.mentionsMe(message);
      case "dms": {
        const home = this.#channels.get(place);
        return home !== undefined && home.community == null;
      }
      case "threads":
        return this.#follows.has(message.channelId);
    }
  }

  /**
   * Topic `presence`: what the caller chose to show of their presence in place of what their
   * connections say, while it lasts, if anything.
   */
  chosenPresence(): ChosenPresence | null {
    return this.#chosenPresence;
  }

  /**
   * Topic `presence`: whether the caller is in do not disturb, which keeps every notification,
   * ring, and unread mark from them.
   */
  doNotDisturb(): boolean {
    return this.#chosenPresence?.presenceOverride === "doNotDisturb";
  }

  /** When the caller's timed presence override ends, as milliseconds since the epoch; `null` with none. */
  chosenPresenceEnd(): number | null {
    const until = this.#chosenPresence?.until;
    return until == null ? null : Date.parse(until);
  }

  /**
   * Topic `mute:<channelId>`: the mute in force on the channel, by its own setting or else its
   * category's, while it lasts, if any. A thread has none of its own; ask of its parent.
   */
  mute(channelId: string): MuteInForce | undefined {
    return this.#memoized(`mute:${channelId}`, () => {
      const own = this.#mutes.get(channelId);
      if (own !== undefined) {
        return own.muted ? { until: own.until ?? null, category: null } : undefined;
      }
      const category = this.#channels.get(channelId)?.parentCategory;
      const byCategory = category == null ? undefined : this.#categoryMutes.get(category);
      return byCategory === undefined || category == null
        ? undefined
        : { until: byCategory.until ?? null, category };
    });
  }

  /**
   * Topic `mute:<channelId>`: the caller's own setting for the channel, a mute or kept unmuted
   * while its category is muted, if they made one.
   */
  ownMute(channelId: string): ChannelMute | undefined {
    return this.#mutes.get(channelId);
  }

  /** Topic `categoryMute:<categoryId>`: the caller's mute of the category while it lasts, if any. */
  categoryMute(categoryId: string): CategoryMute | undefined {
    return this.#categoryMutes.get(categoryId);
  }

  /** Whether `place` (a channel, not a thread) is muted for the caller, as `mute` says. */
  #muted(place: string): boolean {
    return this.mute(place) !== undefined;
  }

  /** Topic `saved`: the caller's saved messages, newest save first. */
  saves(): readonly SavedMessage[] {
    return this.#memoized("saved", () =>
      Array.from(this.#saved, ([message, id]) => ({ id, message })).sort((a, b) =>
        compareIds(b.id, a.id),
      ),
    );
  }

  /** Topic `saved:<messageId>`: whether the caller saved the message. */
  isSaved(messageId: string): boolean {
    return this.#saved.has(messageId);
  }

  /** Replaces every save held with `saves`, the complete list a bootstrap read. */
  replaceSaves(saves: readonly SavedMessage[]): void {
    this.#batch(() => {
      for (const message of Array.from(this.#saved.keys())) {
        this.#setSaved(message, null);
      }
      for (const save of saves) {
        this.#setSaved(save.message, save.id);
      }
    });
  }

  /** Topic `follow:<threadId>`: whether the caller follows the thread. */
  follows(threadId: string): boolean {
    return this.#follows.has(threadId);
  }

  /** Replaces every follow held with `threads`, the complete list a bootstrap read. */
  replaceFollows(threads: readonly string[]): void {
    this.#batch(() => {
      for (const thread of Array.from(this.#follows)) {
        this.#setFollowing(thread, false);
      }
      for (const thread of threads) {
        this.#setFollowing(thread, true);
      }
    });
  }

  /**
   * Topic `read:<threadId>`: how far the caller has read a thread, a position among its
   * message ids, when a read brought it.
   */
  threadRead(threadId: string): string | undefined {
    return this.#threadReads.get(threadId);
  }

  /**
   * Topic `read:<channelId>`: whether the caller marked the channel or thread unread, on this
   * device or another, and has neither opened it since nor posted in it. A list showing it
   * leaves it unread meanwhile.
   */
  unreadHeld(channelId: string): boolean {
    return this.#unreadHolds.has(channelId);
  }

  /**
   * Records that the caller marked a channel or thread unread, ahead of the server's
   * `channelMarkedUnread` or from it: its position moves to `state.lastRead`, back or forward,
   * and it is held unread (`unreadHeld`). A thread keeps only the position.
   */
  markUnread(state: ReadState): void {
    this.#batch(() => {
      this.#markUnread(state);
    });
  }

  /** Lets the lists showing a channel or thread mark it read again (`unreadHeld`). */
  releaseUnreadHold(channelId: string): void {
    this.#batch(() => {
      this.#releaseUnreadHold(channelId);
    });
  }

  /**
   * Records that the caller has read `threadId` up to `messageId`, ahead of the server's
   * `channelRead`. A position only moves forward.
   */
  setThreadRead(threadId: string, messageId: string): void {
    this.#batch(() => {
      this.#moveThreadRead(threadId, messageId);
    });
  }

  /**
   * Topic `block:<userId>`: whether the caller has blocked the user. Their messages are
   * collapsed, their reactions left out, and they are silenced and hidden in calls.
   */
  blocked(userId: string): boolean {
    return this.#blocked.has(userId);
  }

  /**
   * Topic `channelAccess:<channelId>`: the other person of a one-to-one DM (or of the DM a
   * thread is in) when the caller has blocked them, so neither may write there; otherwise
   * `null`. A block the other person made is theirs alone, and the server's refusal is the only
   * sign of it.
   */
  blockedDmPeer(channelId: string): string | null {
    const channel = this.#channels.get(channelId);
    const dm = channel?.parentChannel != null ? this.#channels.get(channel.parentChannel) : channel;
    if (dm?.ty !== "dm") {
      return null;
    }
    const other = dm.recipients.find((user) => user !== this.#myUserId);
    return other !== undefined && this.#blocked.has(other) ? other : null;
  }

  /**
   * Topic `channelAccess:<channelId>`: the system account, when it is the other person of a
   * one-to-one DM (or of the DM a thread is in), whose notices are read and not answered.
   */
  systemDmPeer(channelId: string): string | null {
    const channel = this.#channels.get(channelId);
    const dm = channel?.parentChannel != null ? this.#channels.get(channel.parentChannel) : channel;
    if (dm?.ty !== "dm") {
      return null;
    }
    const other = dm.recipients.find((user) => user !== this.#myUserId);
    return other !== undefined && this.#users.get(other)?.system === true ? other : null;
  }

  /**
   * Topic `bots`: the bots the caller owns, as far as the cache holds them, the oldest first.
   * `AspenSync.loadBots` reads them all.
   */
  ownedBots(): readonly User[] {
    return this.#memoized("bots", () =>
      Array.from(this.#users.values())
        .filter((user) => user.bot && user.botOwner != null && user.botOwner === this.#myUserId)
        .sort((a, b) => (a.id < b.id ? -1 : 1)),
    );
  }

  /** Forgets a user the caller deleted, such as their own bot, which no event may tell them of. */
  forgetUser(userId: string): void {
    this.#batch(() => {
      this.#removeUser(userId);
    });
  }

  /**
   * Topic `silenced`: whether the user is silenced and hidden in calls here, which a block made
   * here or on any other deployment the caller uses does (`setBlockedIdentities`). Only a block
   * made here does anything more.
   */
  silenced(userId: string): boolean {
    return this.#blocked.has(userId) || this.#blockedElsewhere(userId);
  }

  /**
   * Who the caller blocked on every deployment they use, by `identityOf`, with `domain`, the
   * name of this one, so its own users' identities can be told, and `home`, the caller's home's.
   */
  setBlockedIdentities(domain: string, home: string | null, identities: ReadonlySet<string>): void {
    const same =
      domain === this.#domain &&
      home === this.#home &&
      identities.size === this.#blockedIdentities.size &&
      [...identities].every((identity) => this.#blockedIdentities.has(identity));
    if (same) {
      return;
    }
    this.#batch(() => {
      this.#domain = domain;
      this.#home = home;
      this.#blockedIdentities = new Set(identities);
      this.#touch("silenced");
    });
  }

  #blockedElsewhere(userId: string): boolean {
    if (this.#blockedIdentities.size === 0) {
      return false;
    }
    const user = this.#users.get(userId);
    return this.#blockedIdentities.has(
      identityOf(user ?? { id: userId, homeDomain: null, homeId: null }, this.#domain, this.#home),
    );
  }

  /**
   * Topic `typing:<channelId>`: who is typing in the channel, in the order they began, leaving
   * out the caller and anyone they block on any deployment (`silenced`).
   */
  typers(channelId: string): readonly string[] {
    return this.#memoized(`typing:${channelId}`, () => {
      const typing = this.#typing.get(channelId);
      if (typing === undefined) {
        return NO_TYPERS;
      }
      return [...typing.keys()].filter((id) => id !== this.#myUserId && !this.silenced(id));
    });
  }

  /**
   * Notes that someone is typing in a channel until `until` (by `now()`), keeping their place
   * among those already typing, or, with `null`, that they stopped.
   */
  noteTyping(channelId: string, userId: string, until: number | null): void {
    this.#batch(() => {
      let typing = this.#typing.get(channelId);
      if (until === null) {
        if (typing?.delete(userId) !== true) {
          return;
        }
        if (typing.size === 0) {
          this.#typing.delete(channelId);
        }
      } else {
        if (typing === undefined) {
          typing = new Map();
          this.#typing.set(channelId, typing);
        }
        typing.set(userId, until);
      }
      this.#touch(`typing:${channelId}`);
    });
  }

  /**
   * Lets go of everyone whose typing ran out by `now`; returns when the next of those still
   * typing runs out, or `null` when nobody is.
   */
  expireTyping(now: number): number | null {
    let next: number | null = null;
    this.#batch(() => {
      for (const [channelId, typing] of this.#typing) {
        for (const [userId, until] of typing) {
          if (until <= now) {
            typing.delete(userId);
            this.#touch(`typing:${channelId}`);
          } else if (next === null || until < next) {
            next = until;
          }
        }
        if (typing.size === 0) {
          this.#typing.delete(channelId);
        }
      }
    });
    return next;
  }

  /** Forgets who is typing anywhere, once the connection that told of it is gone. */
  forgetTyping(): void {
    this.#batch(() => {
      for (const channelId of this.#typing.keys()) {
        this.#touch(`typing:${channelId}`);
      }
      this.#typing.clear();
    });
  }

  /**
   * Topic `mana:<channelId>`: the channel's mana as last told, or `undefined` while it is full
   * or was never told of.
   */
  mana(channelId: string): ChannelMana | undefined {
    const mana = this.#mana.get(channelId);
    return mana !== undefined && manaFullAt(mana) > this.#now() ? mana : undefined;
  }

  /**
   * Notes a channel's mana as the server told it. Frames come from whichever API server last
   * spent or saw the channel's mana, and one from another server may arrive after a later one,
   * so a frame older than the one held (by its `serverAt`) is dropped.
   */
  noteMana(channelId: string, mana: ChannelMana): void {
    const held = this.#mana.get(channelId);
    if (held !== undefined && mana.serverAt < held.serverAt) {
      return;
    }
    this.#batch(() => {
      this.#mana.delete(channelId);
      this.#mana.set(channelId, mana);
      for (const oldest of this.#mana.keys()) {
        if (this.#mana.size <= MANA_KEPT) {
          break;
        }
        this.#mana.delete(oldest);
        this.#touch(`mana:${oldest}`);
      }
      this.#touch(`mana:${channelId}`);
    });
  }

  /** Forgets every channel's mana, once the connection that told of it is gone. */
  forgetMana(): void {
    this.#batch(() => {
      for (const channelId of this.#mana.keys()) {
        this.#touch(`mana:${channelId}`);
      }
      this.#mana.clear();
    });
  }

  /** Topic `blocks`: everyone the caller has blocked. */
  blockedUsers(): readonly string[] {
    return this.#memoized("blocks", () => Array.from(this.#blocked));
  }

  /** The channels whose message windows are held. */
  heldWindows(): readonly string[] {
    return Array.from(this.#windows.keys());
  }

  /** Topic `admin`: what the caller may do across the deployment. */
  deploymentPermissions(): ReadonlySet<DeploymentPermission> {
    return this.#deployment;
  }

  /** Whether the caller moderates the deployment, and so reaches every community and DM. */
  get moderator(): boolean {
    return this.#deployment.has("moderateCommunities");
  }

  /** Topic `reports`: how many report cases await review, once a read or event has said. */
  get openReports(): number | undefined {
    return this.#openReports;
  }

  /** Topic `reports`: counts every change to what awaits review, for lists to read again. */
  get reportsChanges(): number {
    return this.#reportsChanges;
  }

  /**
   * Topic `email`: counts every change to the caller's email address or what they receive
   * there (`emailAccountChanged`), for the screen showing it to read it again.
   */
  get emailChanges(): number {
    return this.#emailChanges;
  }

  /**
   * Topic `security`: counts every change to what the caller's security settings show
   * (`securityChanged`), for the screen showing them to read them again.
   */
  get securityChanges(): number {
    return this.#securityChanges;
  }

  /** Records how many report cases are open, from a read or a `reportsChanged` event. */
  setOpenReports(open: number): void {
    this.#batch(() => {
      this.#openReports = open;
      this.#reportsChanges += 1;
      this.#touch("reports");
    });
  }

  /**
   * Records what the caller may do across the deployment, as the server says. Moderating it
   * changes what they may do everywhere.
   */
  setDeploymentPermissions(permissions: readonly DeploymentPermission[]): void {
    this.#batch(() => {
      this.#setDeploymentPermissions(permissions);
    });
  }

  #setDeploymentPermissions(permissions: readonly DeploymentPermission[]): void {
    const wasModerator = this.moderator;
    this.#deployment = new Set(permissions);
    this.#touch("admin");
    if (wasModerator !== this.moderator) {
      for (const id of this.#communities.keys()) {
        this.#accessChanged(id);
      }
      for (const channel of this.#channels.values()) {
        this.#touch(`channelAccess:${channel.id}`);
      }
    }
  }

  /** Topic `collapse:<categoryId>`: whether the caller has the category collapsed. */
  collapsed(categoryId: string): boolean {
    return this.#collapsed.has(categoryId);
  }

  /**
   * Whether a channel stays in view under its collapsed category: while it is unread and not
   * muted, or its call has someone in it. Reads topics `read:<channelId>`, `mute:<channelId>`,
   * and `voice:<channelId>`; `unread` covers the first two.
   */
  shownWhenCollapsed(channelId: string): boolean {
    return (
      (this.unread(channelId) && !this.#muted(channelId)) ||
      this.channelVoice(channelId).participants.length > 0
    );
  }

  /** When the first timed mute ends, as milliseconds since the epoch; `null` with none. */
  nextMuteEnd(): number | null {
    let next: number | null = null;
    for (const mute of [...this.#mutes.values(), ...this.#categoryMutes.values()]) {
      if (mute.until != null) {
        const end = Date.parse(mute.until);
        next = next === null ? end : Math.min(next, end);
      }
    }
    return next;
  }

  /**
   * Topic `unread`: the communities with an unread channel, and `UNREAD_DMS` when a DM is
   * unread. A muted channel counts for neither.
   */
  unreadPlaces(): ReadonlySet<string> {
    return this.#memoized("unread", () =>
      unreadPlaces(this.#readStates, this.#channels, (id) => this.#muted(id)),
    );
  }

  /**
   * Topic `unread`: the channels and DMs with something unread, never muted ones, newest
   * message first. Threads are not among them: their positions are kept apart.
   */
  unreadChannels(): readonly UnreadChannel[] {
    return unreadChannels(this.#readStates, this.#channels, (id) => this.#muted(id));
  }

  /** The tracked channels whose newest message by someone else is `messageId`. */
  channelsLastMessaged(messageId: string): string[] {
    const channels: string[] = [];
    for (const state of this.#readStates.values()) {
      if (state.lastMessage === messageId) {
        channels.push(state.channel);
      }
    }
    return channels;
  }

  /**
   * Topic `communities`: the calling user's communities in the order they arranged them, by
   * their membership's sort index, then by name.
   */
  communities(): readonly Community[] {
    return this.#memoized("communities", () => {
      const list: Community[] = [];
      for (const id of this.#myCommunities) {
        const community = this.#communities.get(id);
        if (community !== undefined) {
          list.push(community);
        }
      }
      return list.sort(
        (a, b) =>
          (this.#myOrder.get(a.id) ?? 0) - (this.#myOrder.get(b.id) ?? 0) ||
          a.name.localeCompare(b.name),
      );
    });
  }

  /** Where a community sits in the caller's list, as last told by the server or set locally. */
  communityOrder(communityId: string): number {
    return this.#myOrder.get(communityId) ?? 0;
  }

  /**
   * Records the caller's own arrangement of a community, as a drag and drop has just decided
   * it; the membership update event that follows is then a no-op.
   */
  setCommunityOrder(communityId: string, sortIndex: number): void {
    this.#batch(() => {
      this.#setMyOrder(communityId, sortIndex);
    });
  }

  /** Topic `channels:<communityId>`: every channel of the community, in sort order. */
  channels(communityId: string): readonly Channel[] {
    return this.#memoized(`channels:${communityId}`, () => {
      const list: Channel[] = [];
      for (const channel of this.#channels.values()) {
        // A thread records its community too, but belongs under its parent channel.
        if (channel.community === communityId && channel.ty !== "thread") {
          list.push(channel);
        }
      }
      return list.sort(compareBySortIndex);
    });
  }

  /**
   * How recently a DM was active, as the id of a message in it: the newest seen arrive, or, for
   * one only listed so far, the newer of its newest message by someone else and where the
   * caller read up to, which their own posts move. Message ids are UUIDv7s, ordered by time, so
   * these compare across deployments too, which is what the one DM list of every deployment
   * sorts by. `undefined` for a DM with nothing in it.
   */
  dmActivity(channelId: string): string | undefined {
    const state = this.#readStates.get(channelId);
    const candidates = [
      this.#dmActivity.get(channelId),
      state?.lastMessage ?? undefined,
      state?.lastRead ?? undefined,
    ].filter((id): id is string => id !== undefined && id !== "");
    return candidates.reduce<string | undefined>(
      (newest, id) => (newest === undefined || id > newest ? id : newest),
      undefined,
    );
  }

  /**
   * Topic `dms`: the caller's DMs and group DMs, those with activity seen since they were
   * listed first (newest first), then the rest in the server's order. A DM held that the caller
   * is not in (one a moderator reads) is not theirs, and is not among them.
   */
  dms(): readonly Channel[] {
    return this.#memoized("dms", () => {
      const list: Channel[] = [];
      for (const channel of this.#channels.values()) {
        if (
          isDm(channel) &&
          (this.#myUserId === null || channel.recipients.includes(this.#myUserId))
        ) {
          list.push(channel);
        }
      }
      const listed = new Map(this.#dmOrder.map((id, index) => [id, index]));
      return list.sort((a, b) => {
        const activeA = this.#dmActivity.get(a.id);
        const activeB = this.#dmActivity.get(b.id);
        if (activeA !== undefined || activeB !== undefined) {
          if (activeA === undefined) {
            return 1;
          }
          if (activeB === undefined) {
            return -1;
          }
          return compareIds(activeB, activeA);
        }
        return (listed.get(a.id) ?? Infinity) - (listed.get(b.id) ?? Infinity);
      });
    });
  }

  /**
   * Topic `people`: the ids of everyone in the caller's communities besides the caller, from
   * the member lists read so far, sorted.
   */
  people(): readonly string[] {
    return this.#memoized("people", () => {
      const ids = new Set<string>();
      for (const communityId of this.#myCommunities) {
        for (const userId of this.#members.get(communityId) ?? []) {
          if (userId !== this.#myUserId) {
            ids.add(userId);
          }
        }
      }
      return Array.from(ids).sort();
    });
  }

  /** Topic `categories:<communityId>`, in sort order. */
  categories(communityId: string): readonly Category[] {
    return this.#memoized(`categories:${communityId}`, () => {
      const list: Category[] = [];
      for (const category of this.#categories.values()) {
        if (category.community === communityId) {
          list.push(category);
        }
      }
      return list.sort(compareBySortIndex);
    });
  }

  /**
   * Topic `members:<communityId>`: ids of the members the server has told us about, in the
   * order it listed them (most recently seen first).
   */
  memberIds(communityId: string): readonly string[] {
    return this.#memoized(
      `members:${communityId}`,
      () => Array.from(this.#members.get(communityId) ?? EMPTY_IDS) as readonly string[],
    );
  }

  /**
   * Topic `members:<communityId>`: the member records themselves, in the same order. The topic
   * fires when the membership changes and when any listed member's record changes, so a list
   * grouped by online status regroups on a status event.
   */
  members(communityId: string): readonly User[] {
    return this.#memoized(`members-records:${communityId}`, () => {
      const list: User[] = [];
      for (const id of this.#members.get(communityId) ?? EMPTY_IDS) {
        const user = this.#users.get(id);
        if (user !== undefined) {
          list.push(user);
        }
      }
      return list;
    });
  }

  /** Topic `messages:<channelId>`; `undefined` until a window has been loaded. */
  messages(channelId: string): MessageWindow | undefined {
    return this.#windows.get(channelId);
  }

  /** Topic `reactions:<messageId>`: the message's reactions, emoji in the order first used. */
  reactions(messageId: string): Reactions {
    return this.#reactions.get(messageId) ?? EMPTY_REACTIONS;
  }

  /** Topic `invites:<communityId>`: the community's invites, newest first. */
  invites(communityId: string): readonly Invite[] {
    return this.#memoized(`invites:${communityId}`, () => {
      const list: Invite[] = [];
      for (const invite of this.#invites.values()) {
        if (invite.community === communityId) {
          list.push(invite);
        }
      }
      return list.sort((a, b) => compareInstants(b.createdAt, a.createdAt));
    });
  }

  /** Topic `invite:<code>`. */
  invite(code: string): Invite | undefined {
    return this.#invites.get(code);
  }

  // ---------------------------------------------------------------------------------------
  // Writes from REST

  /**
   * Installs the result of the bootstrap read (`GET /users/@me` and the caller's community list
   * with channels, categories, and members included) and reconciles the cache against it.
   * Communities, channels, categories, and member samples that the bootstrap did not mention
   * are dropped, because the bootstrap is complete for those types. Message windows are
   * discarded, since a resync means history may have gaps, and with them their messages'
   * attachments but those still named or shown (`#forgetUnnamedAttachments`); users and icons
   * are kept, since a stale one is harmless and will be patched by later reads and events.
   *
   * `deployment` is what the caller may do across the deployment, as the same bootstrap read
   * it. It is installed with the rest, so that what they may no longer see is decided once, by
   * the bootstrap's roles, memberships, and deployment permissions together.
   */
  setBootstrap(
    me: User,
    communities: readonly Community[],
    included: Included,
    deployment?: readonly DeploymentPermission[],
  ): void {
    this.#batch(() => {
      this.#settlingAccess(() => {
        if (deployment !== undefined) {
          this.#setDeploymentPermissions(deployment);
        }
        this.#installBootstrap(me, communities, included);
      });
    });
  }

  /** `setBootstrap`'s records; its caller runs it inside `#settlingAccess`. */
  #installBootstrap(me: User, communities: readonly Community[], included: Included): void {
    this.#batch(() => {
      this.#myUserId = me.id;
      this.#putUser(me);
      this.#touch("me");

      // Pins and bans are kept current by events, some of which may have been missed; they are
      // read afresh when next shown.
      for (const id of this.#pins.keys()) {
        this.#touch(`pins:${id}`);
      }
      this.#pins.clear();
      for (const id of this.#bans.keys()) {
        this.#touch(`bans:${id}`);
      }
      this.#bans.clear();
      for (const id of this.#voiceMutes.keys()) {
        this.#touch(`voiceMutes:${id}`);
      }
      this.#voiceMutes.clear();
      for (const one of this.#voiceMuteOf.keys()) {
        this.#touch(`voiceMute:${one}`);
      }
      this.#voiceMuteOf.clear();
      for (const one of this.#banOf.keys()) {
        this.#touch(`ban:${one}`);
      }
      this.#banOf.clear();
      // The emoji the caller reacts with most are counted from their own reactions, which may
      // have come or gone in what the stream missed; the lists stay shown while read again.
      this.#staleFrequentEmoji();
      for (const topic of Array.from(this.#listCursor.keys())) {
        if (!topic.startsWith("invites:")) {
          this.#listCursor.delete(topic);
        }
      }
      const listed = new Set(communities.map((c) => c.id));
      for (const id of this.#myCommunities) {
        if (!listed.has(id)) {
          this.#removeCommunity(id);
        }
      }
      this.#myCommunities.clear();
      for (const community of communities) {
        this.#myCommunities.add(community.id);
        this.#putCommunity(community);
      }
      this.#touch("communities");

      const keepChannels = new Set((included.channels ?? []).map((c) => c.id));
      for (const channel of Array.from(this.#channels.values())) {
        if (
          channel.community != null &&
          listed.has(channel.community) &&
          !keepChannels.has(channel.id)
        ) {
          this.#removeChannel(channel.id);
        }
      }
      const keepCategories = new Set((included.categories ?? []).map((c) => c.id));
      for (const category of Array.from(this.#categories.values())) {
        if (listed.has(category.community) && !keepCategories.has(category.id)) {
          this.#removeCategory(category.id);
        }
      }
      if (included.userCommunities !== undefined) {
        for (const id of listed) {
          this.#replaceMembers(id, []);
        }
      }
      this.#ingest(included, {}, true, listed);

      for (const channelId of this.#windows.keys()) {
        this.#touch(`messages:${channelId}`);
      }
      this.#windows.clear();
      for (const [messageId, message] of this.#messages) {
        this.#touch(`message:${messageId}`);
        this.#letGoOfAttachments(message.attachments);
      }
      this.#messages.clear();
      this.#loose.clear();
      for (const id of this.#links.keys()) {
        this.#touch(`link:${id}`);
      }
      this.#links.clear();
      for (const [id, kept] of this.#warned) {
        this.#touch(`warned:${id}`);
        this.#letGoOfAttachments(kept.message.attachments);
        this.#letGoOfAttachments(kept.removedAttachments);
      }
      this.#warned.clear();
      for (const messageId of this.#reactions.keys()) {
        this.#touch(`reactions:${messageId}`);
      }
      this.#reactions.clear();
      for (const messageId of Array.from(this.#annotations.keys())) {
        this.#clearAnnotations(messageId);
      }
      for (const userId of this.#userAnnotations.keys()) {
        this.#touch(`userAnnotations:${userId}`);
      }
      this.#userAnnotations.clear();
      for (const communityId of this.#communityPlugins.keys()) {
        this.#touch(`communityPlugins:${communityId}`);
      }
      this.#communityPlugins.clear();
      for (const pollId of this.#polls.keys()) {
        this.#touch(`poll:${pollId}`);
      }
      this.#polls.clear();
      this.#myVotes.clear();
      this.#myWriteIns.clear();
      // Calls are re-read with the communities; anything not in the bootstrap is over.
      for (const session of this.#voiceSessions.values()) {
        this.#touch(`voice:${session.channel}`);
      }
      this.#voiceSessions.clear();
      this.#voiceParticipants.clear();
      this.#voiceRings.clear();
      this.#touch("rings");
      this.#ingest(
        {
          voiceSessions: included.voiceSessions ?? [],
          voiceParticipants: included.voiceParticipants ?? [],
        },
        {},
        true,
      );
    });
  }

  /**
   * Stores the records a sideloading read returned under `included`, each but those the stream
   * changed since the read began (`options.since`, see `ReadOptions`). Read states move a
   * position only forward, as `putReadState` does.
   */
  ingest(included: Included, options: ReadOptions = {}): void {
    this.#batch(() => {
      this.#settlingAccess(() => {
        this.#ingest(included, options, false);
      });
    });
  }

  /**
   * `ingest`, with `replaceReadStates` for a bootstrap, whose read states stand whole: it is
   * what the store is rebuilt from, and the events held back meanwhile are applied after it.
   * Its callers run it inside `#settlingAccess`. `communities` are the ones the read was of,
   * whose lists it brings whole: the communities it carries, unless the caller names them.
   */
  #ingest(
    included: Included,
    options: ReadOptions,
    replaceReadStates: boolean,
    communities: Iterable<string> = (included.communities ?? []).map((c) => c.id),
  ): void {
    const { since } = options;
    this.#batch(() => {
      for (const community of included.communities ?? []) {
        if (this.#fresh(`community:${community.id}`, since)) {
          this.#putCommunity(community);
        }
      }
      for (const user of included.users ?? []) {
        if (this.#fresh(`user:${user.id}`, since)) {
          this.#putUser(user);
        }
      }
      for (const channel of included.channels ?? []) {
        if (this.#fresh(`channel:${channel.id}`, since)) {
          this.#putChannel(channel);
        }
      }
      // Messages outside any loaded window, such as the thread replies echoes show.
      for (const id of this.#installRead(included.messages ?? [], options)) {
        this.#noteLoose(id);
      }
      for (const link of included.linkedMessages ?? []) {
        this.#links.set(link.id, link);
        this.#touch(`link:${link.id}`);
      }
      this.#trimOldest(this.#links, ONE_AT_A_TIME_KEPT_MAX, (id) => `link:${id}`);
      for (const kept of included.warnedMessages ?? []) {
        // A deployment from before `removedAttachments` was always written leaves it out when
        // none were removed.
        const older: Partial<Pick<KeptMessage, "removedAttachments">> = kept;
        this.#warned.set(kept.message.id, {
          ...kept,
          removedAttachments: older.removedAttachments ?? [],
        });
        this.#touch(`warned:${kept.message.id}`);
      }
      this.#trimOldest(this.#warned, ONE_AT_A_TIME_KEPT_MAX, (id) => `warned:${id}`);
      for (const category of included.categories ?? []) {
        if (this.#fresh(`category:${category.id}`, since)) {
          this.#putCategory(category);
        }
      }
      for (const attachment of included.attachments ?? []) {
        this.#putAttachment(attachment);
      }
      for (const poll of included.polls ?? []) {
        if (this.#fresh(`poll:${poll.id}`, since)) {
          this.#putPoll(poll);
        }
      }
      for (const state of included.readStates ?? []) {
        if (this.#channels.get(state.channel)?.ty === "thread") {
          this.#moveThreadRead(state.channel, state.lastRead);
        } else if (replaceReadStates) {
          this.#putReadState(state);
        } else if (this.#fresh(`read:${state.channel}`, since)) {
          this.#mergeReadState(state);
        }
      }
      for (const mute of included.channelMutes ?? []) {
        this.#putMute(mute);
      }
      for (const mute of included.categoryMutes ?? []) {
        this.#putCategoryMute(mute);
      }
      for (const setting of included.notificationSettings ?? []) {
        this.#putNotificationSetting(setting, setting.level);
      }
      for (const { category } of included.categoryCollapses ?? []) {
        this.#setCollapsed(category, true);
      }
      if (included.roles !== undefined) {
        this.#replaceRoles(
          included.roles,
          included.channelOverrides ?? [],
          included.categoryOverrides ?? [],
        );
      }
      if (included.customEmoji !== undefined) {
        this.#replaceCustomEmoji(included.customEmoji, communities);
      }
      for (const session of included.voiceSessions ?? []) {
        this.#putVoiceSession(session);
      }
      // A read that brings participants brings all of them for the sessions it brings.
      if (included.voiceParticipants !== undefined) {
        for (const session of included.voiceSessions ?? []) {
          this.#voiceParticipants.set(session.id, new Map());
        }
        for (const participant of included.voiceParticipants) {
          this.#putVoiceParticipant(participant);
        }
        for (const session of included.voiceSessions ?? []) {
          this.#touch(`voice:${session.channel}`);
        }
      }
      // Rings likewise come whole for the sessions they come with.
      if (included.voiceRings !== undefined) {
        for (const session of included.voiceSessions ?? []) {
          this.#voiceRings.set(session.id, new Map());
        }
        for (const ring of included.voiceRings) {
          this.#putVoiceRing(ring);
        }
        this.#touch("rings");
      }
      // The caller's votes come with the polls they are on, and a poll with no vote listed
      // is one they have not voted on.
      if (included.pollVotes !== undefined) {
        const byPoll = new Map<string, Set<number>>();
        for (const poll of included.polls ?? []) {
          if (this.#fresh(`poll:${poll.id}`, since)) {
            byPoll.set(poll.id, new Set());
          }
        }
        for (const vote of included.pollVotes) {
          let options = byPoll.get(vote.poll);
          if (options === undefined) {
            // A poll the stream changed since the read began keeps the votes the stream gave.
            if (!this.#fresh(`poll:${vote.poll}`, since)) {
              continue;
            }
            options = new Set();
            byPoll.set(vote.poll, options);
          }
          options.add(vote.option);
        }
        for (const [pollId, votes] of byPoll) {
          this.#setMyVotes(pollId, votes);
        }
        // The caller's own write-ins come the same way, with the same polls.
        const written = new Map<string, Set<number>>();
        for (const poll of included.polls ?? []) {
          if (this.#fresh(`poll:${poll.id}`, since)) {
            written.set(poll.id, new Set());
          }
        }
        for (const own of included.ownWriteIns ?? []) {
          let options = written.get(own.poll);
          if (options === undefined) {
            if (!this.#fresh(`poll:${own.poll}`, since)) {
              continue;
            }
            options = new Set();
            written.set(own.poll, options);
          }
          options.add(own.option);
        }
        for (const [pollId, writeIns] of written) {
          this.#myWriteIns.set(pollId, writeIns);
          this.#touch(`poll:${pollId}`);
        }
      }
      const memberships = included.userCommunities;
      if (memberships !== undefined) {
        const byCommunity = new Map<string, string[]>();
        for (const membership of memberships) {
          let ids = byCommunity.get(membership.community);
          if (ids === undefined) {
            ids = [];
            byCommunity.set(membership.community, ids);
          }
          ids.push(membership.user);
          if (!this.#fresh(`member:${membership.community}:${membership.user}`, since)) {
            continue;
          }
          this.#setMemberRoles(membership.community, membership.user, membership.roles);
          this.#setNickname(membership.community, membership.user, membership.nickname);
          // Only the caller's own membership says where it sits in their list.
          if (membership.user === this.#myUserId && membership.sortIndex != null) {
            this.#setMyOrder(membership.community, membership.sortIndex);
          }
        }
        for (const [communityId, userIds] of byCommunity) {
          this.#replaceMembers(communityId, userIds);
        }
      }
    });
  }

  /**
   * Installs a freshly read window of a channel's history, replacing whatever was loaded. Pass
   * the messages in any order. A message the stream changed since the read began keeps the
   * stream's record, and one it deleted since is left out (`ReadOptions`); a window at the
   * latest also holds every message of the channel held that is newer than the read's newest,
   * which can only have come by event or the caller's own send since the read's snapshot.
   */
  replaceWindow(
    channelId: string,
    messages: readonly Message[],
    flags: { hasOlder: boolean; atLatest: boolean },
    options: ReadOptions = {},
  ): void {
    this.#batch(() => {
      const ids = this.#installRead(messages, options).sort();
      if (flags.atLatest) {
        ids.push(...this.#heldAfter(channelId, ids.at(-1) ?? ""));
      }
      const replaced = this.#windows.get(channelId);
      // Last, as the window shown most recently.
      this.#windows.delete(channelId);
      this.#windows.set(channelId, { ids, ...flags });
      for (const id of replaced?.ids ?? []) {
        if (ids[lowerBound(ids, id)] !== id) {
          this.#noteLoose(id);
        }
      }
      this.#touch(`messages:${channelId}`);
      this.#trimWindows();
    });
  }

  /**
   * Adds messages older than the window's oldest, as returned by a `before` read. Over
   * `WINDOW_MAX_MESSAGES`, the newest messages are dropped and the window is no longer at the
   * latest.
   */
  prependWindow(
    channelId: string,
    messages: readonly Message[],
    hasOlder: boolean,
    options: ReadOptions = {},
  ): void {
    this.#batch(() => {
      const window = this.#windows.get(channelId);
      if (window === undefined) {
        return;
      }
      const older = this.#installRead(messages, options).sort();
      const read = new Set(older);
      let ids = older.concat(window.ids.filter((id) => !read.has(id)));
      let atLatest = window.atLatest;
      if (ids.length > WINDOW_MAX_MESSAGES) {
        for (const id of ids.slice(WINDOW_MAX_MESSAGES)) {
          this.#evictMessage(id);
        }
        ids = ids.slice(0, WINDOW_MAX_MESSAGES);
        atLatest = false;
      }
      this.#windows.set(channelId, { ids, hasOlder, atLatest });
      this.#touch(`messages:${channelId}`);
    });
  }

  /**
   * Adds messages newer than the window's newest, as returned by an `after` read. Over
   * `WINDOW_MAX_MESSAGES`, the oldest messages are dropped and there are older ones to read.
   * A read that reaches the latest brings the held messages newer than its newest into the
   * window too, as `replaceWindow` does.
   */
  appendWindow(
    channelId: string,
    messages: readonly Message[],
    atLatest: boolean,
    options: ReadOptions = {},
  ): void {
    this.#batch(() => {
      const window = this.#windows.get(channelId);
      if (window === undefined) {
        return;
      }
      const newer = this.#installRead(messages, options).sort();
      if (atLatest) {
        newer.push(...this.#heldAfter(channelId, newer.at(-1) ?? window.ids.at(-1) ?? ""));
      }
      const read = new Set(newer);
      let ids = window.ids.filter((id) => !read.has(id)).concat(newer);
      let hasOlder = window.hasOlder;
      if (ids.length > WINDOW_MAX_MESSAGES) {
        const excess = ids.length - WINDOW_MAX_MESSAGES;
        for (const id of ids.slice(0, excess)) {
          this.#evictMessage(id);
        }
        ids = ids.slice(excess);
        hasOlder = true;
      }
      this.#windows.set(channelId, { ids, hasOlder, atLatest });
      this.#touch(`messages:${channelId}`);
    });
  }

  /**
   * Caches a message the caller just created, appending it to the channel's window when that
   * window is at the latest. If the event stream delivered the message first, the stored copy
   * is kept: events published while the request was in flight (a link preview fetched before
   * the response returned, for instance) are newer than the response.
   */
  addMessage(message: Message): void {
    this.#batch(() => {
      if (!this.#messages.has(message.id)) {
        this.#noteArrival(message.id);
        this.#putMessage(message);
      }
      if (!this.#appendToWindow(message)) {
        this.#noteLoose(message.id);
      }
      this.#noteDmActivity(message.channelId, message.id);
    });
  }

  /**
   * Caches a poll the caller just opened, unless the stream delivered it first, in which case
   * the streamed copy may already carry votes and is kept.
   */
  addPoll(poll: Poll): void {
    this.#batch(() => {
      if (!this.#polls.has(poll.id)) {
        this.#putPoll(poll);
        this.#setMyVotes(poll.id, new Set());
      }
    });
  }

  /**
   * Records the caller's own vote as cast or withdrawn. The tally itself arrives by event; this
   * only tracks which options are theirs, which an anonymous poll's record never says.
   */
  setMyVote(pollId: string, option: number, voted: boolean): void {
    this.#batch(() => {
      const poll = this.#polls.get(pollId);
      const current = this.myVotes(pollId);
      if (current.has(option) === voted) {
        return;
      }
      const next = voted && poll?.multipleChoice === false ? new Set([option]) : new Set(current);
      if (voted) {
        next.add(option);
      } else {
        next.delete(option);
      }
      this.#setMyVotes(pollId, next);
    });
  }

  /**
   * Records that the caller has read `channelId` up to `messageId`, ahead of the server's
   * `channelRead`. A position only moves forward.
   */
  setLastRead(channelId: string, messageId: string): void {
    this.#batch(() => {
      const state = this.#readStates.get(channelId);
      if (state !== undefined && messageId > state.lastRead) {
        this.#putReadState({ ...state, lastRead: messageId });
      }
    });
  }

  /** Replaces every notification setting held with `settings`, the complete list a bootstrap read. */
  replaceNotificationSettings(settings: readonly NotificationSetting[]): void {
    this.#batch(() => {
      this.#channelLevels.clear();
      this.#communityLevels.clear();
      this.#categoryLevels.clear();
      for (const setting of settings) {
        this.#putNotificationSetting(setting, setting.level);
      }
      this.#touch("notifications");
    });
  }

  /** Holds what the caller chose to show of their presence, as the server says it, or nothing. */
  setChosenPresence(chosen: ChosenPresence | null): void {
    this.#batch(() => {
      this.#putChosenPresence(chosen);
    });
  }

  /**
   * Ends the caller's presence override if its time is up at `now` (milliseconds since the
   * epoch), and answers whether it did. Their own status is left as it was shown until a read
   * says what their connections make it, since nothing here knows whether they are active.
   */
  expireChosenPresence(now: number): boolean {
    const end = this.chosenPresenceEnd();
    if (end === null || end > now) {
      return false;
    }
    this.#batch(() => {
      this.#chosenPresence = null;
      this.#touch("presence");
    });
    return true;
  }

  /**
   * Holds `chosen`, and shows the caller's own status by it at once rather than at the next
   * presence poll: the caller, connected here, is what they chose, or online.
   */
  #putChosenPresence(chosen: ChosenPresence | null): void {
    this.#chosenPresence = chosen;
    this.#touch("presence");
    const me = this.me();
    if (me !== null) {
      const onlineStatus: UserOnlineStatus = chosen?.presenceOverride ?? "online";
      if (me.onlineStatus !== onlineStatus) {
        this.#touchRecord(`user:${me.id}`);
        this.#putUser({ ...me, onlineStatus });
      }
    }
  }

  /**
   * Replaces every mute held, the channels' own settings with `mutes` and the categories' with
   * `categoryMutes`, the complete lists a bootstrap read, so a mute lifted while the stream was
   * away does not linger.
   */
  replaceMutes(mutes: readonly ChannelMute[], categoryMutes: readonly CategoryMute[]): void {
    this.#batch(() => {
      for (const channelId of Array.from(this.#mutes.keys())) {
        this.#removeMute(channelId);
      }
      for (const categoryId of Array.from(this.#categoryMutes.keys())) {
        this.#removeCategoryMute(categoryId);
      }
      for (const mute of mutes) {
        this.#putMute(mute);
      }
      for (const mute of categoryMutes) {
        this.#putCategoryMute(mute);
      }
    });
  }

  /**
   * Replaces every collapsed category held with `categories`, the complete list a bootstrap
   * read, so one expanded while the stream was away does not stay folded.
   */
  replaceCollapsed(categories: readonly string[]): void {
    this.#batch(() => {
      for (const category of Array.from(this.#collapsed)) {
        this.#setCollapsed(category, false);
      }
      for (const category of categories) {
        this.#setCollapsed(category, true);
      }
    });
  }

  /**
   * Replaces everyone blocked with `userIds`, the complete list a bootstrap read, so a block
   * lifted while the stream was away does not linger.
   */
  replaceBlocks(userIds: readonly string[]): void {
    this.#batch(() => {
      const listed = new Set(userIds);
      for (const userId of Array.from(this.#blocked)) {
        if (!listed.has(userId)) {
          this.#setBlocked(userId, false);
        }
      }
      for (const userId of userIds) {
        this.#setBlocked(userId, true);
      }
    });
  }

  /** Records that the caller blocked or unblocked someone. Returns whether that changed. */
  setBlocked(userId: string, blocked: boolean): boolean {
    let changed = false;
    this.#batch(() => {
      changed = this.#setBlocked(userId, blocked);
    });
    return changed;
  }

  /** Ends the mutes whose time is up at `now` (milliseconds since the epoch). */
  expireMutes(now: number): void {
    this.#batch(() => {
      for (const mute of Array.from(this.#mutes.values())) {
        if (mute.until != null && Date.parse(mute.until) <= now) {
          this.#removeMute(mute.channel);
        }
      }
      for (const mute of Array.from(this.#categoryMutes.values())) {
        if (mute.until != null && Date.parse(mute.until) <= now) {
          this.#removeCategoryMute(mute.category);
        }
      }
    });
  }

  /**
   * Stores a read state the server sent for one channel, replacing what was held but for a
   * position already further on, since a position only moves forward and this device may have
   * read on before telling the server.
   */
  putReadState(state: ReadState): void {
    this.#batch(() => {
      this.#mergeReadState(state);
    });
  }

  /** `putReadState`, inside a batch. */
  #mergeReadState(state: ReadState): void {
    const held = this.#readStates.get(state.channel);
    this.#putReadState(
      held !== undefined && held.lastRead > state.lastRead
        ? { ...state, lastRead: held.lastRead }
        : state,
    );
  }

  /** Records that the caller's write-in at `option` was added or removed. */
  setMyWriteIn(pollId: string, option: number, mine: boolean): void {
    this.#batch(() => {
      const next = new Set(this.myWriteIns(pollId));
      if (mine) {
        next.add(option);
      } else {
        next.delete(option);
      }
      this.#myWriteIns.set(pollId, next);
      this.#touch(`poll:${pollId}`);
    });
  }

  /**
   * Drops the caller's votes and write-ins on answers the poll no longer offers, which anyone
   * may have removed: a removed write-in keeps its index but loses its votes.
   */
  #forgetRemovedWriteIns(poll: Poll): void {
    const removed = (option: number) =>
      option >= poll.options.length && poll.writeIns[option - poll.options.length] == null;
    const votes = this.myVotes(poll.id);
    if (Array.from(votes).some(removed)) {
      this.#setMyVotes(poll.id, new Set(Array.from(votes).filter((o) => !removed(o))));
    }
    const writeIns = this.myWriteIns(poll.id);
    if (Array.from(writeIns).some(removed)) {
      this.#myWriteIns.set(poll.id, new Set(Array.from(writeIns).filter((o) => !removed(o))));
      this.#touch(`poll:${poll.id}`);
    }
  }

  /**
   * Installs the first page of a community's invites as read from the server, replacing what
   * was held; `nextCursor` is the answer's, `null` when the page was the last.
   */
  replaceInvites(communityId: string, invites: readonly Invite[], nextCursor: string | null): void {
    this.#batch(() => {
      for (const invite of Array.from(this.#invites.values())) {
        if (invite.community === communityId) {
          this.#removeInvite(invite.code);
        }
      }
      for (const invite of invites) {
        this.#putInvite(invite);
      }
      this.#listCursor.set(`invites:${communityId}`, nextCursor);
      this.#touch(`invites:${communityId}`);
    });
  }

  /** Adds a later page of a community's invites to what is held. */
  appendInvites(communityId: string, invites: readonly Invite[], nextCursor: string | null): void {
    this.#batch(() => {
      for (const invite of invites) {
        this.#putInvite(invite);
      }
      this.#listCursor.set(`invites:${communityId}`, nextCursor);
      this.#touch(`invites:${communityId}`);
    });
  }

  /** Stores an invite the caller just created; the matching event is then a no-op. */
  upsertInvite(invite: Invite): void {
    this.#batch(() => {
      this.#putInvite(invite);
    });
  }

  /** Drops an invite the caller just revoked; the matching event is then a no-op. */
  removeInvite(code: string): void {
    this.#batch(() => {
      this.#removeInvite(code);
    });
  }

  /**
   * Installs the first page of the caller's DMs as the server listed them, most recently active
   * first, dropping any the cache held that the page does not have; `nextCursor` is the
   * answer's, `null` when the page was the last.
   */
  setDms(dms: readonly Channel[], nextCursor: string | null): void {
    this.#batch(() => {
      const listed = new Set(dms.map((dm) => dm.id));
      for (const channel of Array.from(this.#channels.values())) {
        if (isDm(channel) && !listed.has(channel.id)) {
          this.#removeChannel(channel.id);
        }
      }
      this.#dmOrder = dms.map((dm) => dm.id);
      this.#dmListed.clear();
      for (const dm of dms) {
        this.#dmListed.add(dm.id);
      }
      this.#dmActivity.clear();
      this.#dmsCursor = nextCursor;
      for (const dm of dms) {
        this.#putChannel(dm);
      }
      this.#touch("dms");
    });
  }

  /**
   * Adds a later page of the caller's DMs after those listed, in the server's order;
   * `nextCursor` is the answer's, `null` when the page was the last. A DM already listed keeps
   * its place.
   */
  appendDms(dms: readonly Channel[], nextCursor: string | null): void {
    this.#batch(() => {
      for (const dm of dms) {
        if (!this.#dmListed.has(dm.id)) {
          this.#dmOrder.push(dm.id);
          this.#dmListed.add(dm.id);
        }
        this.#putChannel(dm);
      }
      this.#dmsCursor = nextCursor;
      this.#touch("dms");
    });
  }

  /** Whether every DM is listed, so there is no further page to read. */
  dmsComplete(): boolean {
    return this.#dmsCursor === null;
  }

  /** The cursor that asks for the page of DMs after those listed; `null` when there is none. */
  dmsCursor(): string | null {
    return this.#dmsCursor;
  }

  /** Forgets everything, for sign-out. */
  clear(): void {
    this.#batch(() => {
      for (const topic of this.#listeners.keys()) {
        this.#touch(topic);
      }
      this.#users.clear();
      this.#missing.clear();
      this.#communities.clear();
      this.#channels.clear();
      this.#categories.clear();
      this.#messages.clear();
      this.#loose.clear();
      this.#unreadTags.clear();
      this.#threads.clear();
      this.#links.clear();
      this.#warned.clear();
      this.#attachments.clear();
      this.#letGo.clear();
      this.#heldMessages.clear();
      this.#settledHeld.clear();
      this.#scheduledMessages.clear();
      this.#bulkBans.clear();
      this.#icons.clear();
      this.#voiceSessions.clear();
      this.#voiceParticipants.clear();
      this.#voiceRings.clear();
      this.#touch("rings");
      this.#members.clear();
      this.#memberOf.clear();
      this.#reactions.clear();
      this.#annotations.clear();
      this.#annotated.clear();
      this.#userAnnotations.clear();
      this.#communityPlugins.clear();
      this.#plugins = NO_PLUGINS;
      this.#polls.clear();
      this.#myVotes.clear();
      this.#myWriteIns.clear();
      this.#readStates.clear();
      this.#unreadHolds.clear();
      this.#mutes.clear();
      this.#categoryMutes.clear();
      this.#chosenPresence = null;
      this.#collapsed.clear();
      this.#blocked.clear();
      this.#roles.clear();
      this.#customEmoji.clear();
      this.#bans.clear();
      this.#voiceMutes.clear();
      this.#voiceMuteOf.clear();
      this.#banOf.clear();
      this.#listCursor.clear();
      this.#pins.clear();
      this.#saved.clear();
      this.#follows.clear();
      this.#threadReads.clear();
      this.#channelOnline.clear();
      this.#channelOnlineToldAt.clear();
      this.#typing.clear();
      this.#mana.clear();
      this.#arrivals.clear();
      this.#departures.clear();
      this.#channelLevels.clear();
      this.#communityLevels.clear();
      this.#categoryLevels.clear();
      this.#openReports = undefined;
      this.#forgetCommands();
      this.#staleFrequentEmoji();
      this.#frequentEmoji.clear();
      this.#channelOverrides.clear();
      this.#categoryOverrides.clear();
      this.#memberRoles.clear();
      this.#nicknames.clear();
      this.#deployment = new Set();
      this.#windows.clear();
      this.#invites.clear();
      this.#myCommunities.clear();
      this.#myOrder.clear();
      this.#dmOrder = [];
      this.#dmListed.clear();
      this.#dmsCursor = null;
      this.#dmActivity.clear();
      this.#removedChannels.clear();
      this.#touchedAt.clear();
      this.#tombstones.clear();
      this.#myUserId = null;
      this.#memo.clear();
    });
  }

  // ---------------------------------------------------------------------------------------
  // Writes from the event stream

  /**
   * Applies one server event. Updates for records the cache does not hold are ignored: there is
   * nothing to patch, and the record will arrive whole from the next read that needs it.
   * Deletes cascade locally, so a deleted community takes its channels, categories, and
   * messages with it without waiting for their own events.
   */
  applyEvent(event: ServerEvent): void {
    this.#batch(() => {
      switch (event.serverEvent) {
        case "user":
          this.#touchRecord(`user:${event.id}`);
          if (event.type === "create") {
            this.#putUser(created(event));
          } else if (event.type === "update") {
            const user = this.#users.get(event.id);
            if (user !== undefined) {
              this.#putUser(mergePatch(user, event));
            }
          } else {
            this.#removeUser(event.id);
          }
          break;
        case "community":
          this.#touchRecord(`community:${event.id}`);
          if (event.type === "create") {
            this.#putCommunity(created(event));
          } else if (event.type === "update") {
            const community = this.#communities.get(event.id);
            if (community !== undefined) {
              this.#putCommunity(mergePatch(community, event));
            }
          } else {
            this.#removeCommunity(event.id);
          }
          break;
        case "communityBan": {
          const one = `${event.community}:${event.user}`;
          if (this.#banOf.has(one)) {
            this.#banOf.set(one, event.type === "create" ? created(event) : null);
          }
          this.#touch(`ban:${one}`);
          // Only a community whose bans were read is followed; the rest are read when shown.
          const held = this.#bans.get(event.community);
          if (held !== undefined) {
            if (event.type === "create") {
              held.set(event.user, created(event));
            } else {
              held.delete(event.user);
            }
            this.#touch(`bans:${event.community}`);
          }
          break;
        }
        case "voiceMute": {
          const one = `${event.community}:${event.user}`;
          if (this.#voiceMuteOf.has(one)) {
            this.#voiceMuteOf.set(one, event.type === "create");
          }
          this.#touch(`voiceMute:${one}`);
          // Only a community whose mutes were read is followed; the rest are read when shown.
          const held = this.#voiceMutes.get(event.community);
          if (held !== undefined) {
            if (event.type === "create") {
              held.set(event.user, created(event));
            } else {
              held.delete(event.user);
            }
            this.#touch(`voiceMutes:${event.community}`);
          }
          break;
        }
        case "customEmoji":
          if (event.type === "create") {
            this.#putCustomEmoji(created(event));
          } else if (event.type === "update") {
            const emoji = this.#customEmoji.get(event.id);
            if (emoji !== undefined) {
              this.#putCustomEmoji(mergePatch(emoji, event));
            }
          } else {
            this.#removeCustomEmoji(event.id);
          }
          break;
        case "role":
          if (event.type === "create") {
            this.#putRole(created(event));
          } else if (event.type === "update") {
            const role = this.#roles.get(event.id);
            if (role !== undefined) {
              this.#putRole(mergePatch(role, event));
            }
          } else {
            this.#removeRole(event.id);
          }
          break;
        case "channelOverride":
          if (event.type === "delete") {
            this.#removeChannelOverride(event.channel, event.role);
          } else {
            const key = `${event.channel}/${event.role}`;
            const current = this.#channelOverrides.get(key) ?? {
              channel: event.channel,
              role: event.role,
              allow: [],
              deny: [],
            };
            this.#putChannelOverride(mergePatch(current, event));
          }
          break;
        case "categoryOverride":
          if (event.type === "delete") {
            this.#removeCategoryOverride(event.category, event.role);
          } else {
            const key = `${event.category}/${event.role}`;
            const current = this.#categoryOverrides.get(key) ?? {
              category: event.category,
              role: event.role,
              allow: [],
              deny: [],
            };
            this.#putCategoryOverride(mergePatch(current, event));
          }
          break;
        case "userCommunity":
          this.#touchRecord(`member:${event.community}:${event.user}`);
          if (event.type === "create") {
            this.#addMember(event.community, event.user);
            this.#setMemberRoles(event.community, event.user, event.roles);
            this.#setNickname(event.community, event.user, event.nickname);
            if (event.user === this.#myUserId) {
              this.#myCommunities.add(event.community);
              if (event.sortIndex != null) {
                this.#setMyOrder(event.community, event.sortIndex);
              }
              this.#touch("communities");
            }
          } else if (event.type === "update") {
            if (event.user === this.#myUserId && event.sortIndex != null) {
              this.#setMyOrder(event.community, event.sortIndex);
            }
            if (event.roles != null) {
              this.#setMemberRoles(event.community, event.user, event.roles);
            }
            if (event.nickname !== undefined) {
              this.#setNickname(event.community, event.user, event.nickname);
            }
          } else {
            this.#removeMember(event.community, event.user);
            this.#setMemberRoles(event.community, event.user, undefined);
            this.#setNickname(event.community, event.user, undefined);
            // Leaving, being removed, or being banned takes the whole community away: nothing
            // of it reaches the caller any more, so nothing held of it stays.
            if (event.user === this.#myUserId) {
              this.#removeCommunity(event.community);
            }
          }
          break;
        case "channel":
          this.#touchRecord(`channel:${event.id}`);
          if (event.type === "create") {
            this.#putChannel(created(event));
          } else if (event.type === "update") {
            const channel = this.#channels.get(event.id);
            if (channel !== undefined) {
              const updated = mergePatch(channel, event);
              // A DM whose recipients no longer include the caller is one they left.
              if (
                isDm(updated) &&
                this.#myUserId !== null &&
                !updated.recipients.includes(this.#myUserId)
              ) {
                this.#removeChannel(updated.id);
              } else {
                this.#putChannel(updated);
                // A move into another category may hide it: the server tells those who could
                // view it before the move, and then nothing more.
                if (
                  event.parentCategory !== undefined &&
                  updated.community != null &&
                  this.#decided(updated.community) &&
                  !this.channelAccess(updated.id).has("viewChannel")
                ) {
                  this.#removeChannel(updated.id);
                }
              }
            }
          } else {
            this.#removeChannel(event.id);
          }
          break;
        case "category":
          this.#touchRecord(`category:${event.id}`);
          if (event.type === "create") {
            this.#putCategory(created(event));
          } else if (event.type === "update") {
            const category = this.#categories.get(event.id);
            if (category !== undefined) {
              this.#putCategory(mergePatch(category, event));
            }
          } else {
            this.#removeCategory(event.id);
          }
          break;
        case "message":
          this.#touchRecord(`message:${event.id}`);
          if (event.type === "create") {
            const message = created(event);
            if (!this.#messages.has(message.id)) {
              this.#noteArrival(message.id);
            }
            this.#putMessage(message);
            if (!this.#appendToWindow(message)) {
              this.#noteLoose(message.id);
            }
            this.#noteDmActivity(message.channelId, message.id);
            this.#noteNewMessage(message);
            // Whoever posted has stopped typing it, whether or not they said so first.
            this.noteTyping(message.channelId, message.author, null);
          } else if (event.type === "update") {
            const message = this.#messages.get(event.id);
            if (message !== undefined) {
              const updated = mergePatch(message, event);
              this.#putMessage(updated);
              if (event.mentions != null) {
                this.#recountUnread(updated, false);
              }
            }
          } else {
            const message = this.#messages.get(event.id);
            if (message !== undefined) {
              this.#departures.set(event.id, this.#now());
              this.#trimArrivals(this.#departures);
            }
            this.#removeMessage(event.id);
            if (message !== undefined) {
              this.#recountUnread(message, true);
            }
          }
          break;
        case "react":
          this.#applyReaction(event.messageId, event.emoji, event.userId, event.type === "create");
          if (event.userId === this.#myUserId) {
            this.#staleFrequentEmoji();
          }
          break;
        case "invite":
          if (event.type === "create") {
            this.#putInvite(created(event));
          } else if (event.type === "update") {
            const invite = this.#invites.get(event.code);
            if (invite !== undefined) {
              this.#putInvite(mergePatch(invite, event));
            }
          } else {
            this.#removeInvite(event.code);
          }
          break;
        case "poll":
          this.#touchRecord(`poll:${event.id}`);
          if (event.type === "create") {
            this.#putPoll(created(event));
          } else if (event.type === "update") {
            const poll = this.#polls.get(event.id);
            if (poll !== undefined) {
              const next = mergePatch(poll, event);
              this.#putPoll(next);
              if (event.writeIns != null) {
                this.#forgetRemovedWriteIns(next);
              }
            }
          } else {
            this.#removePoll(event.id);
          }
          break;
        case "pollVotesChanged":
          // The caller's own votes and write-ins as they stand, from whichever of their devices
          // changed them; what this one recorded of its own write is the same, so applying both
          // is harmless.
          this.#touchRecord(`poll:${event.poll}`);
          this.#setMyVotes(event.poll, new Set(ascending(event.options)));
          this.#myWriteIns.set(event.poll, new Set(ascending(event.writeIns)));
          this.#touch(`poll:${event.poll}`);
          break;
        case "voiceSession":
          if (event.type === "create") {
            this.#putVoiceSession(created(event));
          } else {
            this.#removeVoiceSession(event.id);
          }
          break;
        case "voiceRing":
          if (event.type === "create") {
            this.#putVoiceRing(created(event));
          } else {
            this.#removeVoiceRing(event.session, event.user);
          }
          break;
        case "voiceParticipant":
          if (event.type === "create") {
            this.#putVoiceParticipant(created(event));
          } else if (event.type === "update") {
            const current = this.#voiceParticipants.get(event.session)?.get(event.user);
            if (current !== undefined) {
              this.#setVoiceParticipant({
                ...current,
                muted: event.muted ?? current.muted,
                sharingScreen: event.sharingScreen ?? current.sharingScreen,
                deafened: event.deafened ?? current.deafened,
                held: event.held ?? current.held,
              });
            }
          } else {
            this.#removeVoiceParticipant(event.session, event.user);
          }
          break;
        case "deploymentAccessChanged":
          this.setDeploymentPermissions(event.permissions);
          break;
        case "reportsChanged":
          this.setOpenReports(event.open);
          break;
        case "emailAccountChanged":
          // The address stays out of the stream; whoever shows it reads it again.
          this.#emailChanges += 1;
          this.#touch("email");
          break;
        case "securityChanged":
          // What changed stays out of the stream; whoever shows the settings reads them again.
          this.#securityChanges += 1;
          this.#touch("security");
          break;
        case "accountBanned":
          // The stream closes after this, and the sign-in with it; nothing here to keep.
          break;
        case "userBlockChanged":
          this.#setBlocked(event.user, event.blocked);
          break;
        case "categoryCollapseChanged":
          for (const category of event.categories) {
            this.#setCollapsed(category, event.collapsed);
          }
          break;
        case "notificationSettingChanged":
          this.#putNotificationSetting(event, event.level ?? null);
          break;
        case "presenceOverrideChanged":
          this.#putChosenPresence(
            event.presenceOverride == null
              ? null
              : { presenceOverride: event.presenceOverride, until: event.until ?? null },
          );
          break;
        case "channelMuteChanged":
          if (event.muted == null) {
            this.#removeMute(event.channel);
          } else {
            this.#putMute({
              channel: event.channel,
              until: event.until ?? null,
              muted: event.muted,
            });
          }
          break;
        case "categoryMuteChanged":
          if (event.muted) {
            this.#putCategoryMute({ category: event.category, until: event.until ?? null });
          } else {
            this.#removeCategoryMute(event.category);
          }
          break;
        case "savedMessageChanged":
          this.#setSaved(event.message, event.saved ?? null);
          break;
        case "threadFollowChanged":
          this.#setFollowing(event.thread, event.following);
          break;
        case "channelRead": {
          if (
            this.#threadReads.has(event.channel) ||
            this.#channels.get(event.channel)?.ty === "thread"
          ) {
            this.#moveThreadRead(event.channel, event.lastRead);
            break;
          }
          const state = this.#readStates.get(event.channel);
          if (state !== undefined && event.lastRead > state.lastRead) {
            this.#touchRecord(`read:${event.channel}`);
            this.#putReadState({ ...state, lastRead: event.lastRead });
          }
          break;
        }
        case "channelMarkedUnread":
          this.#touchRecord(`read:${event.channel}`);
          this.#markUnread({
            channel: event.channel,
            lastRead: event.lastRead,
            lastMessage: event.lastMessage ?? null,
            mentions: event.mentions,
          });
          break;
        case "voiceSpeaking": {
          const session = Array.from(this.#voiceSessions.values()).find(
            (s) => s.channel === event.channel,
          );
          const current = session && this.#voiceParticipants.get(session.id)?.get(event.user);
          if (current !== undefined && current.speaking !== event.speaking) {
            this.#setVoiceParticipant({
              ...current,
              speaking: event.speaking,
              lastSpokeAt: event.speaking ? this.#now() : current.lastSpokeAt,
            });
          }
          break;
        }
        case "voiceSessionEnded":
          // The reason is for whoever was in the call; the session's own delete follows.
          break;
        case "pin":
          if (event.type === "create") {
            // A pin names only its message; it is placed in that message's channel, when the
            // message and the channel's pins are both held. A message not held (an old one,
            // outside every window) may be in any channel, so every list held may now lack
            // a pin: all are dropped, to be read again where shown.
            const channelId = this.#messages.get(event.messageId)?.channelId;
            if (channelId === undefined) {
              for (const listed of this.#pins.keys()) {
                this.#touch(`pins:${listed}`);
              }
              this.#pins.clear();
              break;
            }
            const pins = this.#pins.get(channelId);
            if (pins !== undefined) {
              pins.set(event.messageId, created(event));
              this.#touch(`pins:${channelId}`);
            }
          } else if (event.type === "delete") {
            for (const [channelId, pins] of this.#pins) {
              if (pins.delete(event.messageId)) {
                this.#touch(`pins:${channelId}`);
              }
            }
          }
          break;
        case "botCommandsChanged":
        case "botCommandInvoked":
          // A bot's own stream hears of invocations; its commands follow below.
          break;
        case "messageAnnotation":
          if (event.type === "create") {
            this.#putAnnotation(created(event));
          } else {
            const messageId = this.#annotated.get(event.id);
            const held = messageId === undefined ? undefined : this.#annotations.get(messageId);
            const current = held?.get(event.id);
            if (messageId !== undefined && held !== undefined && current !== undefined) {
              if (event.type === "update") {
                held.set(event.id, mergePatch(current, event));
              } else {
                held.delete(event.id);
                this.#annotated.delete(event.id);
              }
              this.#touch(`annotations:${messageId}`);
            }
          }
          break;
        case "userAnnotation":
          if (event.type === "create") {
            const annotation = created(event);
            const held = this.#userAnnotations.get(annotation.user);
            if (held !== undefined) {
              held.set(annotation.id, annotation);
              this.#touch(`userAnnotations:${annotation.user}`);
            }
          } else {
            for (const [userId, held] of this.#userAnnotations) {
              const current = held.get(event.id);
              if (current === undefined) {
                continue;
              }
              if (event.type === "update") {
                held.set(event.id, mergePatch(current, event));
              } else {
                held.delete(event.id);
              }
              this.#touch(`userAnnotations:${userId}`);
            }
          }
          break;
        case "communityPlugin": {
          const held = this.#communityPlugins.get(event.community);
          if (held === undefined) {
            break;
          }
          if (event.type === "create") {
            held.set(event.plugin, created(event));
          } else if (event.type === "update") {
            const current = held.get(event.plugin);
            if (current !== undefined) {
              held.set(event.plugin, mergePatch(current, event));
            }
          } else {
            held.delete(event.plugin);
          }
          this.#touch(`communityPlugins:${event.community}`);
          break;
        }
        case "pluginEvent":
          // A plugin's own events are for views of its own, which this client does not run.
          break;
        case "attachmentPreviewed": {
          const attachment = this.#attachments.get(event.attachment);
          if (attachment !== undefined) {
            this.#attachments.set(attachment.id, { ...attachment, preview: event.preview });
            this.#touch(`attachment:${attachment.id}`);
          }
          break;
        }
        case "attachmentChanged": {
          const attachment = this.#attachments.get(event.attachment);
          if (attachment !== undefined) {
            this.#attachments.set(attachment.id, {
              ...attachment,
              description: event.description ?? null,
              spoiler: event.spoiler,
            });
            this.#touch(`attachment:${attachment.id}`);
          }
          break;
        }
        case "heldMessagePosted":
          // The message itself arrives by its own event.
          this.#settleHeld(event.held);
          this.forgetHeldMessage(event.held);
          this.forgetScheduledMessage(event.held);
          break;
        case "heldMessageCancelled":
          this.#settleHeld(event.held);
          this.forgetHeldMessage(event.held);
          this.forgetScheduledMessage(event.held);
          break;
        case "heldMessageChanged": {
          if (this.#settledHeld.has(event.held.id)) {
            break;
          }
          const entry = this.#heldMessages.get(event.held.id);
          const changed = {
            message: event.held,
            failure: entry?.failure ?? null,
            startsThreadOf: entry?.startsThreadOf ?? null,
          };
          this.#heldMessages.set(event.held.id, changed);
          this.#touch(`held:${heldPlace(changed)}`);
          break;
        }
        case "scheduledMessageChanged":
          this.#putScheduledMessage(event.scheduled);
          break;
        case "bulkBanChanged":
          this.putBulkBan(event.bulkBan);
          break;
        case "heldMessageFailed": {
          this.#settleHeld(event.held);
          // A scheduled message dropped rather than kept failed: its author can no longer see
          // where it would have gone.
          this.forgetScheduledMessage(event.held);
          const entry = this.#heldMessages.get(event.held);
          if (entry !== undefined) {
            this.#heldMessages.set(event.held, { ...entry, failure: event.detail });
            this.#touch(`held:${heldPlace(entry)}`);
          }
          break;
        }
        case "communityResync":
        case "userResync":
        case "userPreferencesChanged":
        case "foreignDeploymentsChanged":
        case "foreignDmJoined":
        case "pluginNotice":
          // `AspenSync` acts on these itself: it reads again, or tells the app.
          break;
        case "signInsEnded":
          // The stream closes after it (4401), and the session's end is told from there.
          break;
        default:
          // An event a newer deployment sends that this build has no record for: nothing held
          // here can be about it.
          event satisfies never;
      }
      if (this.#commands.size > 0 && this.#changesCommands(event)) {
        this.#forgetCommands();
      }
    });
  }

  /** Whether `event` may change which commands a channel offers. */
  #changesCommands(event: ServerEvent): boolean {
    switch (event.serverEvent) {
      case "botCommandsChanged":
      case "role":
      case "channelOverride":
      case "categoryOverride":
        return true;
      case "userCommunity":
        return (
          (event.type !== "update" || event.roles != null) &&
          this.#users.get(event.user)?.bot === true
        );
      case "channel":
        // A group DM's recipients, or a move, which puts the channel under another category's
        // overrides (`null` moves it out of one).
        return (
          event.type === "update" &&
          (event.recipients != null || event.parentCategory !== undefined)
        );
      case "category":
        // Its channels are no longer under its overrides.
        return event.type === "delete";
      case "communityResync":
      case "userResync":
        // Something announced did not happen, and what did is not known.
        return true;
      // Every other event is named, so that a new one is decided here before it compiles.
      case "accountBanned":
      case "attachmentChanged":
      case "attachmentPreviewed":
      case "botCommandInvoked":
      case "bulkBanChanged":
      case "categoryCollapseChanged":
      case "categoryMuteChanged":
      case "channelMarkedUnread":
      case "channelMuteChanged":
      case "channelRead":
      case "community":
      case "communityBan":
      case "communityPlugin":
      case "customEmoji":
      case "deploymentAccessChanged":
      case "emailAccountChanged":
      case "foreignDeploymentsChanged":
      case "foreignDmJoined":
      case "heldMessageCancelled":
      case "heldMessageChanged":
      case "heldMessageFailed":
      case "heldMessagePosted":
      case "invite":
      case "message":
      case "messageAnnotation":
      case "notificationSettingChanged":
      case "pin":
      case "pluginEvent":
      case "pluginNotice":
      case "poll":
      case "pollVotesChanged":
      case "presenceOverrideChanged":
      case "react":
      case "reportsChanged":
      case "savedMessageChanged":
      case "scheduledMessageChanged":
      case "securityChanged":
      case "signInsEnded":
      case "threadFollowChanged":
      case "user":
      case "userAnnotation":
      case "userBlockChanged":
      case "userPreferencesChanged":
      case "voiceMute":
      case "voiceParticipant":
      case "voiceRing":
      case "voiceSession":
      case "voiceSessionEnded":
      case "voiceSpeaking":
        return false;
    }
  }

  // ---------------------------------------------------------------------------------------
  // Internals

  /**
   * Keeps an attachment record. A preview is never taken away once made, so a record read
   * before its preview was made keeps the preview `attachmentPreviewed` brought meanwhile.
   */
  #putAttachment(attachment: Attachment): void {
    const preview = attachment.preview ?? this.#attachments.get(attachment.id)?.preview;
    this.#attachments.set(attachment.id, preview == null ? attachment : { ...attachment, preview });
    this.#missing.delete(`attachment:${attachment.id}`);
    this.#touch(`attachment:${attachment.id}`);
  }

  #letGoOfAttachments(ids: readonly string[]): void {
    for (const id of ids) {
      this.#letGo.add(id);
    }
  }

  /**
   * Forgets the attachments let go of during the batch ending (`#letGo`), but those a record
   * still held names or something shows. One file may be named by several records: its uploader
   * may post it again, and a held or scheduled message names its files until it is posted. One
   * forgotten is read again on demand by whatever shows it next (`AspenSync.ensureAttachment`).
   */
  #forgetUnnamedAttachments(): void {
    if (this.#letGo.size === 0) {
      return;
    }
    const named = new Set<string>();
    const name = (ids: readonly string[]) => {
      for (const id of ids) {
        named.add(id);
      }
    };
    for (const message of this.#messages.values()) {
      name(message.attachments);
    }
    for (const entry of this.#heldMessages.values()) {
      name(entry.message.attachments);
    }
    for (const scheduled of this.#scheduledMessages.values()) {
      name(scheduled.attachments);
    }
    for (const kept of this.#warned.values()) {
      name(kept.message.attachments);
      name(kept.removedAttachments);
    }
    for (const id of this.#letGo) {
      if (
        !named.has(id) &&
        !this.#listeners.has(`attachment:${id}`) &&
        this.#attachments.delete(id)
      ) {
        this.#touch(`attachment:${id}`);
      }
    }
    this.#letGo.clear();
  }

  #memoized<T>(topic: Topic, compute: () => T): T {
    if (this.#memo.has(topic)) {
      return this.#memo.get(topic) as T;
    }
    const value = compute();
    this.#memo.set(topic, value);
    return value;
  }

  /**
   * Marks `topic` changed. Its listeners are told when the batch around the write ends
   * (`#batch`), so every write that touches runs inside one, or nobody hears of it until some
   * later write flushes.
   */
  #touch(topic: Topic): void {
    this.#memo.delete(topic);
    this.#dirty.add(topic);
    // Who is shown typing leaves out whoever is silenced.
    if (topic === "silenced") {
      for (const channelId of this.#typing.keys()) {
        this.#touch(`typing:${channelId}`);
      }
    }
  }

  #batch(write: () => void): void {
    this.#batchDepth += 1;
    try {
      write();
    } finally {
      this.#batchDepth -= 1;
      if (this.#batchDepth === 0) {
        this.#forgetUnnamedAttachments();
        if (this.#threadsOver) {
          this.#trimThreads();
        }
        if (this.#peopleOver) {
          this.#trimPeople();
        }
        this.#flush();
      }
    }
  }

  #flush(): void {
    const topics = Array.from(this.#dirty);
    this.#dirty.clear();
    for (const topic of topics) {
      const listeners = this.#listeners.get(topic);
      if (listeners !== undefined) {
        for (const listener of Array.from(listeners)) {
          listener();
        }
      }
    }
    if (topics.length > 0) {
      for (const listener of Array.from(this.#changeListeners)) {
        listener(topics);
      }
    }
  }

  /**
   * The presence of users, as `GET /users/statuses` answered. The read leaves alone anyone the
   * stream changed since it began (`ReadOptions`), the caller's own chosen status among them.
   */
  applyStatuses(
    statuses: readonly { id: string; onlineStatus: UserOnlineStatus }[],
    options: ReadOptions = {},
  ): void {
    this.#setStatuses(statuses, options.since, false);
  }

  /** The presence of watched users, as a `presence` frame of the event stream told it. */
  noteStatuses(statuses: readonly { id: string; onlineStatus: UserOnlineStatus }[]): void {
    this.#setStatuses(statuses, undefined, true);
  }

  #setStatuses(
    statuses: readonly { id: string; onlineStatus: UserOnlineStatus }[],
    since: number | undefined,
    told: boolean,
  ): void {
    this.#batch(() => {
      for (const { id, onlineStatus } of statuses) {
        const user = this.#users.get(id);
        if (user === undefined || !this.#fresh(`user:${id}`, since)) {
          continue;
        }
        if (told) {
          this.#touchRecord(`user:${id}`);
        }
        if (user.onlineStatus !== onlineStatus) {
          this.#putUser({ ...user, onlineStatus });
        }
      }
    });
  }

  /**
   * The users whose presence to watch on the event stream, at most `limit`, the most wanted
   * first: the caller, whose own is shown in the user bar, everyone in a call, the members shown
   * for the `focus` communities (those on screen), then those of every other community.
   */
  presenceWatchList(focus: readonly string[], limit: number): string[] {
    const ids = new Set<string>();
    if (this.#myUserId !== null) {
      ids.add(this.#myUserId);
    }
    const communities = this.communities();
    for (const community of communities) {
      for (const channel of this.channels(community.id)) {
        for (const participant of this.channelVoice(channel.id).participants) {
          ids.add(participant.user);
        }
      }
    }
    const focused = new Set(focus);
    for (const community of [
      ...communities.filter((c) => focused.has(c.id)),
      ...communities.filter((c) => !focused.has(c.id)),
    ]) {
      if (ids.size >= limit) {
        break;
      }
      for (const id of this.memberIds(community.id)) {
        ids.add(id);
      }
    }
    return Array.from(ids).slice(0, limit);
  }

  /**
   * Calls `listener` with the topics each change touched, after their own listeners; returns
   * what stops it. For work that follows many topics at once, such as which users to watch.
   */
  onChange(listener: (topics: readonly Topic[]) => void): () => void {
    this.#changeListeners.add(listener);
    return () => {
      this.#changeListeners.delete(listener);
    };
  }

  /**
   * How many entries the store holds, across every collection and those nested in them: what
   * the bounds on a long session (`USERS_KEPT_MAX`, `LOOSE_MESSAGES_MAX`, ...) keep from growing
   * with how long it runs, for tests and diagnostics. A collection added to the store is counted
   * here.
   */
  heldSize(): number {
    const nested = (outer: ReadonlyMap<string, { readonly size: number }>): number => {
      let size = outer.size;
      for (const inner of outer.values()) {
        size += inner.size;
      }
      return size;
    };
    const flat: readonly { readonly size: number }[] = [
      this.#users,
      this.#missing,
      this.#communities,
      this.#channels,
      this.#categories,
      this.#messages,
      this.#links,
      this.#warned,
      this.#attachments,
      this.#letGo,
      this.#heldMessages,
      this.#settledHeld,
      this.#scheduledMessages,
      this.#bulkBans,
      this.#icons,
      this.#voiceSessions,
      this.#customEmoji,
      this.#listCursor,
      this.#voiceMuteOf,
      this.#banOf,
      this.#polls,
      this.#myVotes,
      this.#myWriteIns,
      this.#readStates,
      this.#unreadHolds,
      this.#mutes,
      this.#categoryMutes,
      this.#channelLevels,
      this.#communityLevels,
      this.#categoryLevels,
      this.#collapsed,
      this.#blocked,
      this.#roles,
      this.#channelOverrides,
      this.#categoryOverrides,
      this.#saved,
      this.#follows,
      this.#threadReads,
      this.#channelOnline,
      this.#channelOnlineToldAt,
      this.#mana,
      this.#arrivals,
      this.#departures,
      this.#commands,
      this.#frequentEmoji,
      this.#annotated,
      this.#memberRoles,
      this.#nicknames,
      this.#windows,
      this.#loose,
      this.#unreadTags,
      this.#threads,
      this.#invites,
      this.#myCommunities,
      this.#myOrder,
      this.#dmListed,
      this.#dmActivity,
      this.#removedChannels,
      this.#touchedAt,
      this.#tombstones,
      this.#memo,
      this.#dirty,
    ];
    let size = 0;
    for (const collection of flat) {
      size += collection.size;
    }
    for (const outer of [
      this.#voiceParticipants,
      this.#voiceRings,
      this.#members,
      this.#memberOf,
      this.#reactions,
      this.#bans,
      this.#voiceMutes,
      this.#pins,
      this.#typing,
      this.#annotations,
      this.#userAnnotations,
      this.#communityPlugins,
    ]) {
      size += nested(outer);
    }
    for (const window of this.#windows.values()) {
      size += window.ids.length;
    }
    return size;
  }

  /**
   * The users whose presence is worth asking for: the caller, whose own is shown in the user
   * bar, the members shown for every community the user is in, and everyone in a call.
   */
  presenceCandidates(): string[] {
    const ids = new Set<string>();
    if (this.#myUserId !== null) {
      ids.add(this.#myUserId);
    }
    for (const community of this.communities()) {
      for (const id of this.memberIds(community.id)) {
        ids.add(id);
      }
      for (const channel of this.channels(community.id)) {
        for (const participant of this.channelVoice(channel.id).participants) {
          ids.add(participant.user);
        }
      }
    }
    return Array.from(ids);
  }

  #putUser(user: User): void {
    const previous = this.#users.get(user.id);
    // Put again, the newest of those `#trimPeople` lets go last.
    this.#users.delete(user.id);
    this.#users.set(user.id, user);
    this.#peopleOver ||= this.#users.size > USERS_KEPT_MAX;
    this.#missing.delete(`user:${user.id}`);
    this.#touch(`user:${user.id}`);
    // A record can say who someone is elsewhere, which may be someone blocked there.
    if (this.#blockedElsewhere(user.id)) {
      this.#touch("silenced");
    }
    if (user.bot || previous?.bot === true) {
      this.#touch("bots");
    }
    // What the caller may do in a DM follows whether its other person is the system account.
    if (user.system && previous?.system !== true) {
      for (const channel of this.#channels.values()) {
        if (channel.ty === "dm" && channel.recipients.includes(user.id)) {
          this.#touch(`channelAccess:${channel.id}`);
        }
      }
    }
    if (user.id === this.#myUserId) {
      this.#touch("me");
    }
    for (const communityId of this.#memberOf.get(user.id) ?? []) {
      this.#touchMembers(communityId);
    }
  }

  /** Both member views share one topic; the record view has its own memo entry. */
  #touchMembers(communityId: string): void {
    this.#memo.delete(`members-records:${communityId}`);
    this.#touch(`members:${communityId}`);
    this.#touch("people");
  }

  #removeUser(id: string): void {
    const user = this.#users.get(id);
    if (!this.#users.delete(id)) {
      return;
    }
    this.#touch(`user:${id}`);
    if (user?.bot === true) {
      this.#touch("bots");
    }
    for (const communityId of Array.from(this.#memberOf.get(id) ?? [])) {
      this.#removeMember(communityId, id);
    }
  }

  #putCommunity(community: Community): void {
    const previous = this.#communities.get(community.id);
    this.#communities.set(community.id, community);
    this.#touch(`community:${community.id}`);
    if (this.#myCommunities.has(community.id)) {
      this.#touch("communities");
    }
    if ((previous?.owner ?? null) !== (community.owner ?? null)) {
      this.#accessChanged(community.id);
    }
    // Whether it is small decides the level its channels take without a setting.
    if (previous?.small !== community.small) {
      this.#touch("notifications");
    }
  }

  #removeCommunity(id: string): void {
    this.#touchRecord(`community:${id}`);
    for (const channel of Array.from(this.#channels.values())) {
      if (channel.community === id) {
        this.#removeChannel(channel.id);
      }
    }
    for (const category of Array.from(this.#categories.values())) {
      if (category.community === id) {
        this.#removeCategory(category.id);
      }
    }
    this.#replaceMembers(id, []);
    this.#members.delete(id);
    for (const role of Array.from(this.#roles.values())) {
      if (role.community === id) {
        this.#roles.delete(role.id);
      }
    }
    for (const key of Array.from(this.#memberRoles.keys())) {
      if (key.startsWith(`${id}/`)) {
        this.#memberRoles.delete(key);
      }
    }
    for (const key of Array.from(this.#nicknames.keys())) {
      if (key.startsWith(`${id}/`)) {
        this.#nicknames.delete(key);
      }
    }
    this.#touch(`roles:${id}`);
    this.#touch(`nicknames:${id}`);
    this.#touch(`access:${id}`);
    for (const emoji of Array.from(this.#customEmoji.values())) {
      if (emoji.community === id) {
        this.#customEmoji.delete(emoji.id);
      }
    }
    this.#touch(`emoji:${id}`);
    for (const invite of Array.from(this.#invites.values())) {
      if (invite.community === id) {
        this.#removeInvite(invite.code);
      }
    }
    if (this.#myCommunities.delete(id)) {
      this.#touch("communities");
    }
    if (this.#communities.delete(id)) {
      this.#touch(`community:${id}`);
    }
  }

  #putCustomEmoji(emoji: CustomEmoji): void {
    this.#customEmoji.set(emoji.id, emoji);
    this.#touch(`emoji:${emoji.community}`);
  }

  /**
   * Removes an emoji, and the reactions made with it, which the server's cascade took and
   * announced no further; a message's text still naming it renders as unknown.
   */
  #removeCustomEmoji(id: string): void {
    const emoji = this.#customEmoji.get(id);
    if (emoji === undefined) {
      return;
    }
    this.#customEmoji.delete(id);
    this.#touch(`emoji:${emoji.community}`);
    const key = `<:${id}>`;
    for (const [messageId, reactions] of Array.from(this.#reactions)) {
      if (reactions.has(key)) {
        const next = new Map(reactions);
        next.delete(key);
        this.#reactions.set(messageId, next);
        this.#touch(`reactions:${messageId}`);
      }
    }
  }

  /**
   * A read's whole list of its communities' emoji replaces what was held for them. `covered`
   * names the communities the read was of, which the emoji themselves cannot: one whose last
   * emoji was deleted has none in the list.
   */
  #replaceCustomEmoji(emoji: readonly CustomEmoji[], covered: Iterable<string>): void {
    const communities = new Set(covered);
    for (const e of emoji) {
      communities.add(e.community);
    }
    for (const held of Array.from(this.#customEmoji.values())) {
      if (communities.has(held.community)) {
        this.#customEmoji.delete(held.id);
      }
    }
    for (const e of emoji) {
      this.#customEmoji.set(e.id, e);
    }
    for (const community of communities) {
      this.#touch(`emoji:${community}`);
    }
  }

  #putRole(role: Role): void {
    this.#roles.set(role.id, role);
    this.#accessChanged(role.community);
  }

  #removeRole(id: string): void {
    const role = this.#roles.get(id);
    if (role === undefined) {
      return;
    }
    this.#roles.delete(id);
    for (const [key, o] of Array.from(this.#channelOverrides)) {
      if (o.role === id) {
        this.#channelOverrides.delete(key);
        this.#touch(`overrides:${o.channel}`);
      }
    }
    for (const [key, o] of Array.from(this.#categoryOverrides)) {
      if (o.role === id) {
        this.#categoryOverrides.delete(key);
        this.#touch(`overrides:${o.category}`);
      }
    }
    for (const [key, held] of Array.from(this.#memberRoles)) {
      if (held.includes(id)) {
        this.#memberRoles.set(
          key,
          held.filter((r) => r !== id),
        );
      }
    }
    this.#accessChanged(role.community);
  }

  #putChannelOverride(o: ChannelOverride): void {
    this.#channelOverrides.set(`${o.channel}/${o.role}`, o);
    this.#overrideChanged(o.channel, this.#channels.get(o.channel)?.community);
  }

  #removeChannelOverride(channel: string, role: string): void {
    if (this.#channelOverrides.delete(`${channel}/${role}`)) {
      this.#overrideChanged(channel, this.#channels.get(channel)?.community);
    }
  }

  #putCategoryOverride(o: CategoryOverride): void {
    this.#categoryOverrides.set(`${o.category}/${o.role}`, o);
    this.#overrideChanged(o.category, this.#categories.get(o.category)?.community);
  }

  #removeCategoryOverride(category: string, role: string): void {
    if (this.#categoryOverrides.delete(`${category}/${role}`)) {
      this.#overrideChanged(category, this.#categories.get(category)?.community);
    }
  }

  #overrideChanged(target: string, community: string | null | undefined): void {
    this.#touch(`overrides:${target}`);
    if (community != null) {
      this.#accessChanged(community);
    }
  }

  /**
   * Installs a complete listing of some communities' roles and overrides, dropping what those
   * communities held that the listing lacks.
   */
  #replaceRoles(
    roles: readonly Role[],
    channelOverrides: readonly ChannelOverride[],
    categoryOverrides: readonly CategoryOverride[],
  ): void {
    const communities = new Set(roles.map((r) => r.community));
    for (const role of Array.from(this.#roles.values())) {
      if (communities.has(role.community)) {
        this.#roles.delete(role.id);
      }
    }
    for (const [key, o] of Array.from(this.#channelOverrides)) {
      const community = this.#channels.get(o.channel)?.community;
      if (community != null && communities.has(community)) {
        this.#channelOverrides.delete(key);
        this.#touch(`overrides:${o.channel}`);
      }
    }
    for (const [key, o] of Array.from(this.#categoryOverrides)) {
      const community = this.#categories.get(o.category)?.community;
      if (community !== undefined && communities.has(community)) {
        this.#categoryOverrides.delete(key);
        this.#touch(`overrides:${o.category}`);
      }
    }
    for (const role of roles) {
      this.#roles.set(role.id, role);
    }
    for (const o of channelOverrides) {
      this.#channelOverrides.set(`${o.channel}/${o.role}`, o);
      this.#touch(`overrides:${o.channel}`);
    }
    for (const o of categoryOverrides) {
      this.#categoryOverrides.set(`${o.category}/${o.role}`, o);
      this.#touch(`overrides:${o.category}`);
    }
    for (const community of communities) {
      this.#accessChanged(community);
    }
  }

  #setNickname(communityId: string, userId: string, nickname: string | null | undefined): void {
    const key = `${communityId}/${userId}`;
    if ((nickname ?? undefined) === this.#nicknames.get(key)) {
      return;
    }
    if (nickname == null) {
      this.#nicknames.delete(key);
    } else {
      this.#nicknames.set(key, nickname);
      this.#notePeopleKept();
    }
    this.#touch(`nicknames:${communityId}`);
  }

  #setMemberRoles(communityId: string, userId: string, roles: readonly string[] | undefined): void {
    const key = `${communityId}/${userId}`;
    if (roles === undefined) {
      this.#memberRoles.delete(key);
    } else {
      this.#memberRoles.set(key, roles);
      this.#notePeopleKept();
    }
    this.#touch(`roles:${communityId}`);
    if (userId === this.#myUserId) {
      this.#accessChanged(communityId);
    }
  }

  /**
   * Something that decides what the caller may do in a community changed: every answer that
   * depends on it is recomputed, and the channels they may no longer view, and the invites of
   * others they may no longer manage, are let go of, as the server stops sending anything about
   * them; while a read is being installed, only once it all is (`#settlingAccess`).
   */
  #accessChanged(communityId: string): void {
    this.#touch(`roles:${communityId}`);
    this.#touch(`access:${communityId}`);
    const channels = Array.from(this.#channels.values()).filter((c) => c.community === communityId);
    for (const channel of channels) {
      this.#touch(`channelAccess:${channel.id}`);
    }
    if (this.#accessUnsettled !== null) {
      this.#accessUnsettled.add(communityId);
    } else {
      this.#letGoOfUnseen(communityId);
    }
  }

  /**
   * Runs `install`, a read being installed, letting go of nothing the caller may not see until
   * all of it is in. A read brings roles, overrides, and the caller's own roles one after
   * another, and what they may view judged by one read's roles and an earlier read's
   * memberships is neither's answer: a channel only a role given since may view would be
   * removed before the membership naming that role is installed.
   */
  #settlingAccess(install: () => void): void {
    if (this.#accessUnsettled !== null) {
      install();
      return;
    }
    const unsettled = new Set<string>();
    this.#accessUnsettled = unsettled;
    try {
      install();
    } finally {
      this.#accessUnsettled = null;
      for (const communityId of unsettled) {
        this.#letGoOfUnseen(communityId);
      }
    }
  }

  /** Lets go of what the caller may no longer see in a community, once that can be decided. */
  #letGoOfUnseen(communityId: string): void {
    if (this.#decided(communityId)) {
      const channels = Array.from(this.#channels.values()).filter(
        (c) => c.community === communityId,
      );
      for (const channel of channels) {
        if (!this.channelAccess(channel.id).has("viewChannel")) {
          this.#removeChannel(channel.id);
        }
      }
      // A category is the caller's to know while its own overrides leave them View channel
      // there; the server sends nothing more of one they lose, so it is let go here. Its
      // channels they may still view stay, under a category they do not know.
      const access = this.access(communityId);
      for (const category of Array.from(this.#categories.values())) {
        if (
          category.community === communityId &&
          access !== null &&
          !access.inChannel(this.categoryOverrides(category.id), EMPTY_OVERRIDES).has("viewChannel")
        ) {
          this.#forgetCategory(category.id);
        }
      }
      // Without Manage invites, only the caller's own invites are theirs to see.
      if (this.access(communityId)?.has("manageInvites") !== true) {
        for (const invite of Array.from(this.#invites.values())) {
          if (invite.community === communityId && invite.createdBy !== this.#myUserId) {
            this.#removeInvite(invite.code);
          }
        }
      }
      // Without Ban members no ban events arrive, so a list or a person's ban held now would go
      // stale; they are read afresh if the permission comes back.
      if (this.access(communityId)?.has("banMembers") !== true) {
        if (this.#bans.delete(communityId)) {
          this.#touch(`bans:${communityId}`);
        }
        this.#forgetPerPerson(this.#banOf, communityId, "ban");
      }
      // Likewise server mutes without Manage calls.
      if (this.access(communityId)?.has("manageCalls") !== true) {
        if (this.#voiceMutes.delete(communityId)) {
          this.#touch(`voiceMutes:${communityId}`);
        }
        this.#forgetPerPerson(this.#voiceMuteOf, communityId, "voiceMute");
      }
    }
  }

  /**
   * Forgets what `held` keeps of one community's people, keyed `<communityId>:<userId>`, touching
   * each `<topic>:<key>`.
   */
  #forgetPerPerson(held: Map<string, unknown>, communityId: string, topic: string): void {
    for (const key of Array.from(held.keys())) {
      if (key.startsWith(`${communityId}:`)) {
        held.delete(key);
        this.#touch(`${topic}:${key}`);
      }
    }
  }

  /**
   * Whether what the caller may do in a community can be decided: both its roles and the
   * caller's own are known (or the caller moderates the deployment).
   */
  #decided(communityId: string): boolean {
    return (
      (this.moderator || this.#memberRoles.has(`${communityId}/${this.#myUserId ?? ""}`)) &&
      this.roles(communityId).some((r) => r.everyone)
    );
  }

  #putChannel(channel: Channel): void {
    const previous = this.#channels.get(channel.id);
    this.#channels.set(channel.id, channel);
    if (channel.ty === "thread") {
      this.#threads.delete(channel.id);
      this.#threads.add(channel.id);
      this.#threadsOver ||= this.#threads.size > THREADS_KEPT_MAX;
    }
    this.#removedChannels.delete(channel.id);
    this.#missing.delete(`channel:${channel.id}`);
    this.#touch(`channel:${channel.id}`);
    this.#touch(`channelAccess:${channel.id}`);
    // A channel arriving in a category, or moved to another, takes that category's mute and
    // level.
    if (previous?.parentCategory !== channel.parentCategory) {
      this.#touch(`mute:${channel.id}`);
      this.#touch("notifications");
      this.#touch("unread");
    }
    // Where an unread channel counts depends on the channel, which may arrive after its state.
    if (this.#readStates.has(channel.id)) {
      this.#touch("unread");
    }
    if (isDm(channel)) {
      // A DM the listing did not have is new, so newer than everything listed.
      if (!this.#dmListed.has(channel.id) && !this.#dmActivity.has(channel.id)) {
        this.#dmActivity.set(channel.id, channel.id);
      }
      this.#touch("dms");
    }
    if (previous?.community != null) {
      this.#touch(`channels:${previous.community}`);
    }
    if (channel.community != null) {
      this.#touch(`channels:${channel.community}`);
    }
  }

  #setCollapsed(categoryId: string, collapsed: boolean): void {
    if (this.#collapsed.has(categoryId) === collapsed) {
      return;
    }
    if (collapsed) {
      this.#collapsed.add(categoryId);
    } else {
      this.#collapsed.delete(categoryId);
    }
    this.#touch(`collapse:${categoryId}`);
  }

  /** Holds the caller's `level` (`null` for none) for what `target` names, one of the three. */
  #putNotificationSetting(
    target: {
      readonly community?: string | null;
      readonly category?: string | null;
      readonly channel?: string | null;
    },
    level: NotificationLevel | null,
  ): void {
    const [levels, id] =
      target.channel != null
        ? [this.#channelLevels, target.channel]
        : target.category != null
          ? [this.#categoryLevels, target.category]
          : [this.#communityLevels, target.community ?? null];
    if (id === null) {
      return;
    }
    if (level === null) {
      levels.delete(id);
    } else {
      levels.set(id, level);
    }
    this.#touch("notifications");
  }

  #putMute(mute: ChannelMute): void {
    this.#mutes.set(mute.channel, mute);
    this.#touch(`mute:${mute.channel}`);
    this.#touch("unread");
  }

  #removeMute(channelId: string): void {
    if (this.#mutes.delete(channelId)) {
      this.#touch(`mute:${channelId}`);
      this.#touch("unread");
    }
  }

  #putCategoryMute(mute: CategoryMute): void {
    this.#categoryMutes.set(mute.category, mute);
    this.#touchCategoryMute(mute.category);
  }

  #removeCategoryMute(categoryId: string): void {
    if (this.#categoryMutes.delete(categoryId)) {
      this.#touchCategoryMute(categoryId);
    }
  }

  /** Tells whatever shows a category's mute, or the mute of a channel in it, that it changed. */
  #touchCategoryMute(categoryId: string): void {
    this.#touch(`categoryMute:${categoryId}`);
    for (const channel of this.#channels.values()) {
      if (channel.parentCategory === categoryId) {
        this.#touch(`mute:${channel.id}`);
      }
    }
    this.#touch("unread");
  }

  #setBlocked(userId: string, blocked: boolean): boolean {
    if (this.#blocked.has(userId) === blocked) {
      return false;
    }
    if (blocked) {
      this.#blocked.add(userId);
    } else {
      this.#blocked.delete(userId);
    }
    this.#touch(`block:${userId}`);
    this.#touch("blocks");
    this.#touch("silenced");
    // What the caller may do in a one-to-one DM with them, and in its threads, changes too.
    for (const channel of this.#channels.values()) {
      const dm =
        channel.parentChannel != null ? this.#channels.get(channel.parentChannel) : channel;
      if (dm?.ty === "dm" && dm.recipients.includes(userId)) {
        this.#touch(`channelAccess:${channel.id}`);
      }
    }
    return true;
  }

  #setSaved(message: string, id: string | null): void {
    if (id === null ? !this.#saved.delete(message) : this.#saved.get(message) === id) {
      return;
    }
    if (id !== null) {
      this.#saved.set(message, id);
    }
    this.#touch("saved");
    this.#touch(`saved:${message}`);
  }

  #setFollowing(thread: string, following: boolean): void {
    if (following === this.#follows.has(thread)) {
      return;
    }
    if (following) {
      this.#follows.add(thread);
    } else {
      this.#follows.delete(thread);
    }
    this.#touch(`follow:${thread}`);
  }

  #moveThreadRead(thread: string, position: string): void {
    const held = this.#threadReads.get(thread);
    if (held === undefined || position > held) {
      this.#threadReads.set(thread, position);
      this.#touch(`read:${thread}`);
    }
  }

  #markUnread(state: ReadState): void {
    this.#unreadHolds.add(state.channel);
    if (
      this.#threadReads.has(state.channel) ||
      this.#channels.get(state.channel)?.ty === "thread"
    ) {
      this.#threadReads.set(state.channel, state.lastRead);
      this.#touch(`read:${state.channel}`);
    } else {
      this.#putReadState(state);
    }
  }

  #releaseUnreadHold(channelId: string): void {
    if (this.#unreadHolds.delete(channelId)) {
      this.#touch(`read:${channelId}`);
    }
  }

  #putReadState(given: ReadState): void {
    // Tags are among the unread, so a channel read to its newest message holds none.
    const read = given.lastMessage == null || given.lastMessage <= given.lastRead;
    const state = given.mentions > 0 && read ? { ...given, mentions: 0 } : given;
    this.#readStates.set(state.channel, state);
    this.#touch(`read:${state.channel}`);
    this.#touch("unread");
  }

  /** Notes that a message arrived now, forgetting the oldest past `MAX_ARRIVALS`. */
  #noteArrival(id: string): void {
    this.#arrivals.set(id, this.#now());
    this.#trimArrivals(this.#arrivals);
  }

  /** Forgets the oldest of `times` past `MAX_ARRIVALS`. */
  #trimArrivals(times: Map<string, number>): void {
    if (times.size > MAX_ARRIVALS) {
      const oldest = times.keys().next().value;
      if (oldest !== undefined) {
        times.delete(oldest);
      }
    }
  }

  /**
   * Keeps read states current as messages arrive: someone else's message is the channel's
   * newest, unless the caller blocked them, and the caller's own is read, as the server
   * records it. A channel with no read state yet, one made since the caller's channels were
   * last read, is unread from its start. A thread's position moves with the caller's own
   * replies, as the server records it.
   */
  #noteNewMessage(message: Message): void {
    const channel = this.#channels.get(message.channelId);
    if (message.author === this.#myUserId) {
      this.#releaseUnreadHold(message.channelId);
    }
    if (channel?.ty === "thread" && message.author === this.#myUserId) {
      this.#moveThreadRead(channel.id, message.id);
    }
    if (channel === undefined || channel.ty === "thread") {
      return;
    }
    const state = this.#readStates.get(message.channelId) ?? {
      channel: message.channelId,
      lastRead: "",
      lastMessage: null,
      mentions: 0,
    };
    if (message.author === this.#myUserId) {
      if (message.id > state.lastRead) {
        this.#touchRecord(`read:${message.channelId}`);
        this.#putReadState({ ...state, lastRead: message.id });
      }
    } else if (this.#blocked.has(message.author)) {
      // Someone the caller blocked never makes a channel unread for them.
    } else {
      // A tag counts once: a message the state already reckons with, as the stream's replay
      // of the last minute brings over a bootstrap that counted it, is not a new tag.
      const newer = message.id > (state.lastMessage ?? "");
      const tagged = newer && message.id > state.lastRead && this.mentionsMe(message);
      if (newer) {
        this.#touchRecord(`read:${message.channelId}`);
        this.#putReadState({
          ...state,
          lastMessage: message.id,
          mentions: state.mentions + (tagged ? 1 : 0),
        });
      }
    }
  }

  /**
   * Puts a channel's read state right after `message`, past its position, was deleted or had
   * its tags changed, from the window: `lastMessage` becomes the newest held message by someone
   * else when the deleted one was it, and the tags are counted again from what is held past the
   * position. Only when the window is at the latest and reaches the position, so that it holds
   * every message that could count; otherwise the server's count stands, and `AspenSync` reads
   * it again. A thread has no read state here.
   */
  #recountUnread(message: Message, deleted: boolean): void {
    const state = this.#readStates.get(message.channelId);
    if (state === undefined || message.id <= state.lastRead) {
      return;
    }
    const window = this.#windows.get(message.channelId);
    const oldest = window?.ids[0];
    if (
      window === undefined ||
      !window.atLatest ||
      (window.hasOlder && (oldest === undefined || oldest > state.lastRead))
    ) {
      return;
    }
    const counts = (held: Message | undefined): held is Message =>
      held !== undefined && held.author !== this.#myUserId && !this.#blocked.has(held.author);
    let lastMessage: string | null = state.lastMessage ?? null;
    if (deleted && lastMessage === message.id) {
      lastMessage = null;
      for (let i = window.ids.length - 1; i >= 0; i -= 1) {
        const held = this.#messages.get(window.ids[i] ?? "");
        if (counts(held)) {
          lastMessage = held.id;
          break;
        }
      }
    }
    let mentions = 0;
    for (const id of window.ids) {
      const held = this.#messages.get(id);
      if (id > state.lastRead && counts(held) && this.mentionsMe(held)) {
        mentions += 1;
      }
    }
    if (lastMessage !== state.lastMessage || mentions !== state.mentions) {
      this.#touchRecord(`read:${message.channelId}`);
      this.#putReadState({ ...state, lastMessage, mentions });
    }
  }

  /**
   * The channel of a message seen that tags the caller and is still unread, whether or not the
   * message is held; `undefined` for any other.
   */
  unreadTagIn(messageId: string): string | undefined {
    const channel = this.#unreadTags.get(messageId);
    return channel !== undefined && messageId > (this.#readStates.get(channel)?.lastRead ?? "")
      ? channel
      : undefined;
  }

  /**
   * Whether a message tags the caller, as the server decided its tags: by name, through a
   * role they hold in its community, or as everyone.
   */
  mentionsMe(message: Message): boolean {
    const me = this.#myUserId;
    if (me === null) {
      return false;
    }
    const community = this.#channels.get(message.channelId)?.community;
    const held = community == null ? undefined : this.#memberRoles.get(`${community}/${me}`);
    return tagsMe(message.mentions, me, held);
  }

  /**
   * Lets go of a channel and everything held of it: its read state, mute, call, pins, messages,
   * and, for a channel, its threads, which the server hides with it and tells nothing more of.
   */
  #removeChannel(id: string): void {
    const channel = this.#channels.get(id);
    if (channel === undefined) {
      return;
    }
    this.#touchRecord(`channel:${id}`);
    for (const thread of Array.from(this.#channels.values())) {
      if (thread.parentChannel === id) {
        this.#removeChannel(thread.id);
      }
    }
    if (this.#readStates.delete(id)) {
      this.#touch(`read:${id}`);
      this.#touch("unread");
    }
    if (this.#threadReads.delete(id)) {
      this.#touch(`read:${id}`);
    }
    this.#setFollowing(id, false);
    this.#removeMute(id);
    // A thread removed with the dropped first reply that made it leaves that reply waiting on the
    // message it started from, to be sent again as a reply that makes the thread anew.
    if (channel.ty === "thread" && channel.starterMessage != null) {
      for (const [heldId, entry] of this.#heldMessages) {
        if (entry.message.channelId === id && entry.startsThreadOf === null) {
          this.#heldMessages.set(heldId, { ...entry, startsThreadOf: channel.starterMessage });
          this.#touch(`held:${id}`);
          this.#touch(`held:thread-of:${channel.starterMessage}`);
        }
      }
    }
    this.#channels.delete(id);
    this.#threads.delete(id);
    this.#removedChannels.add(id);
    this.#trimOldest(this.#removedChannels, ONE_AT_A_TIME_KEPT_MAX, (key) => `channel:${key}`);
    this.#touch(`channel:${id}`);
    this.#touch(`channelAccess:${id}`);
    if (isDm(channel)) {
      if (this.#dmListed.delete(id)) {
        this.#dmOrder = this.#dmOrder.filter((other) => other !== id);
      }
      this.#dmActivity.delete(id);
      this.#touch("dms");
    }
    for (const session of Array.from(this.#voiceSessions.values())) {
      if (session.channel === id) {
        this.#removeVoiceSession(session.id);
      }
    }
    if (channel.community != null) {
      this.#touch(`channels:${channel.community}`);
    }
    // No pin events reach a channel the caller no longer has, so its pins are read afresh if it
    // comes back.
    if (this.#pins.delete(id)) {
      this.#touch(`pins:${id}`);
    }
    // Nor are its messages that no window holds, which the window's going below does not reach.
    for (const messageId of Array.from(this.#loose)) {
      if (this.#messages.get(messageId)?.channelId === id) {
        this.#removeMessage(messageId);
      }
    }
    // What links into it showed is no longer the caller's to see.
    for (const link of Array.from(this.#links.values())) {
      if (link.state === "available" && this.#messages.get(link.id)?.channelId === id) {
        this.#links.set(link.id, { ...link, state: "unavailable" });
        this.#touch(`link:${link.id}`);
        this.#removeMessage(link.id);
      }
    }
    const window = this.#windows.get(id);
    if (window !== undefined) {
      for (const messageId of window.ids) {
        this.#removeMessage(messageId);
      }
      this.#windows.delete(id);
      this.#touch(`messages:${id}`);
    }
  }

  #putCategory(category: Category): void {
    const previous = this.#categories.get(category.id);
    this.#categories.set(category.id, category);
    this.#touch(`category:${category.id}`);
    if (previous !== undefined && previous.community !== category.community) {
      this.#touch(`categories:${previous.community}`);
    }
    this.#touch(`categories:${category.community}`);
  }

  /** Removes a deleted category, whose overrides went with it. */
  #removeCategory(id: string): void {
    if (!this.#forgetCategory(id)) {
      return;
    }
    // Channels filed under the category become top-level rather than disappearing.
    for (const channel of this.#channels.values()) {
      if (channel.parentCategory === id) {
        this.#putChannel({ ...channel, parentCategory: null });
      }
    }
  }

  /**
   * Lets go of a category and its overrides, leaving the channels filed under it as they are.
   * Returns whether it was held.
   */
  #forgetCategory(id: string): boolean {
    const category = this.#categories.get(id);
    if (category === undefined) {
      return false;
    }
    this.#categories.delete(id);
    for (const [key, o] of Array.from(this.#categoryOverrides)) {
      if (o.category === id) {
        this.#categoryOverrides.delete(key);
      }
    }
    // The caller's settings on it go with it: nothing of the category is told of again.
    this.#removeCategoryMute(id);
    this.#setCollapsed(id, false);
    this.#putNotificationSetting({ category: id }, null);
    this.#touch(`overrides:${id}`);
    this.#touch(`category:${id}`);
    this.#touch(`categories:${category.community}`);
    for (const channel of this.#channels.values()) {
      if (channel.parentCategory === id) {
        this.#touch(`channelAccess:${channel.id}`);
      }
    }
    return true;
  }

  #setMyOrder(communityId: string, sortIndex: number): void {
    if (this.#myOrder.get(communityId) !== sortIndex) {
      this.#myOrder.set(communityId, sortIndex);
      this.#touch("communities");
    }
  }

  /** Moves a DM up the list when a message arrives in it. */
  #noteDmActivity(channelId: string, messageId: string): void {
    const channel = this.#channels.get(channelId);
    if (channel === undefined || !isDm(channel)) {
      return;
    }
    const seen = this.#dmActivity.get(channelId);
    if (seen === undefined || messageId > seen) {
      this.#dmActivity.set(channelId, messageId);
      this.#touch("dms");
    }
  }

  #putMessage(message: Message): void {
    this.#messages.set(message.id, message);
    this.#missing.delete(`message:${message.id}`);
    if (
      message.author !== this.#myUserId &&
      message.id > (this.#readStates.get(message.channelId)?.lastRead ?? "") &&
      this.mentionsMe(message)
    ) {
      this.#unreadTags.set(message.id, message.channelId);
      this.#trimUnreadTags();
    } else {
      this.#unreadTags.delete(message.id);
    }
    this.#touch(`message:${message.id}`);
    // A link that found it unavailable is read again, to say what the caller finds there now.
    if (this.#links.get(message.id)?.state === "unavailable") {
      this.#links.delete(message.id);
      this.#touch(`link:${message.id}`);
    }
  }

  /**
   * Stores a read's messages, each but one the stream changed since the read began, whose
   * record the stream's stays (unless it was let go of meanwhile, when the read's is as new),
   * and leaving out each the stream deleted since. Answers the ids of those held, in the
   * read's order; none is loose any longer.
   */
  #installRead(messages: readonly Message[], options: ReadOptions): string[] {
    const ids: string[] = [];
    for (const message of messages) {
      if (this.#removedSince(message.id, options.since)) {
        continue;
      }
      if (this.#fresh(`message:${message.id}`, options.since) || !this.#messages.has(message.id)) {
        this.#putMessage(message);
      }
      this.#loose.delete(message.id);
      ids.push(message.id);
    }
    return ids;
  }

  /**
   * The held messages of `channelId` with ids after `newest`, ascending: after a read that
   * showed nothing newer than `newest`, those that came since its snapshot, by event or as the
   * caller's own send, which the window at the latest keeps.
   */
  #heldAfter(channelId: string, newest: string): string[] {
    const ids: string[] = [];
    for (const message of this.#messages.values()) {
      if (message.channelId === channelId && message.id > newest) {
        this.#loose.delete(message.id);
        ids.push(message.id);
      }
    }
    return ids.sort();
  }

  /** Notes that an event changed the record `key` names now, for `#fresh`. */
  #touchRecord(key: string): void {
    this.#remember(this.#touchedAt, key);
  }

  /**
   * Whether a read sent at `since` may install the record `key` names: when no event changed it
   * at or after `since`. A read with no `since` may install anything.
   */
  #fresh(key: string, since: number | undefined): boolean {
    if (since === undefined) {
      return true;
    }
    const touched = this.#touchedAt.get(key);
    return touched === undefined || touched < since;
  }

  /**
   * Whether an event deleted message `id` at or after `since`, so that a read sent then may not
   * bring it back.
   */
  #removedSince(id: string, since: number | undefined): boolean {
    if (since === undefined) {
      return false;
    }
    const removed = this.#tombstones.get(id);
    return removed !== undefined && removed >= since;
  }

  /**
   * Records `key` in `times` as of now, newest last, forgetting what is older than
   * `TOUCH_MEMORY_MS` and the oldest past `TOUCHES_MAX`.
   */
  #remember(times: Map<string, number>, key: string): void {
    const now = this.#now();
    times.delete(key);
    times.set(key, now);
    for (const [oldest, at] of times) {
      if (at >= now - TOUCH_MEMORY_MS && times.size <= TOUCHES_MAX) {
        break;
      }
      times.delete(oldest);
    }
  }

  #putVoiceSession(session: VoiceSession): void {
    this.#voiceSessions.set(session.id, session);
    if (!this.#voiceParticipants.has(session.id)) {
      this.#voiceParticipants.set(session.id, new Map());
    }
    this.#touch(`voice:${session.channel}`);
  }

  #removeVoiceSession(id: string): void {
    const session = this.#voiceSessions.get(id);
    if (session === undefined) {
      return;
    }
    this.#voiceSessions.delete(id);
    this.#voiceParticipants.delete(id);
    if (this.#voiceRings.delete(id)) {
      this.#touch("rings");
    }
    this.#touch(`voice:${session.channel}`);
  }

  #putVoiceRing(ring: VoiceRing): void {
    let rings = this.#voiceRings.get(ring.session);
    if (rings === undefined) {
      rings = new Map();
      this.#voiceRings.set(ring.session, rings);
    }
    rings.set(ring.user, ring);
    this.#touch(`voice:${ring.channel}`);
    this.#touch("rings");
  }

  #removeVoiceRing(session: string, user: string): void {
    const ring = this.#voiceRings.get(session)?.get(user);
    if (ring === undefined) {
      return;
    }
    this.#voiceRings.get(session)?.delete(user);
    this.#touch(`voice:${ring.channel}`);
    this.#touch("rings");
  }

  #putVoiceParticipant(participant: VoiceParticipant): void {
    const current = this.#voiceParticipants.get(participant.session)?.get(participant.user);
    this.#setVoiceParticipant({
      user: participant.user,
      session: participant.session,
      channel: participant.channel,
      joinedAt: participant.joinedAt,
      muted: participant.muted,
      sharingScreen: participant.sharingScreen,
      deafened: participant.deafened,
      // Absent from a deployment that predates holds.
      held: participant.held ?? false,
      speaking: current?.speaking ?? false,
      lastSpokeAt: current?.lastSpokeAt ?? null,
    });
  }

  #setVoiceParticipant(participant: VoiceParticipantState): void {
    let bySession = this.#voiceParticipants.get(participant.session);
    if (bySession === undefined) {
      bySession = new Map();
      this.#voiceParticipants.set(participant.session, bySession);
    }
    bySession.set(participant.user, participant);
    this.#touch(`voice:${participant.channel}`);
  }

  #removeVoiceParticipant(session: string, user: string): void {
    const bySession = this.#voiceParticipants.get(session);
    const participant = bySession?.get(user);
    if (bySession === undefined || participant === undefined) {
      return;
    }
    bySession.delete(user);
    this.#touch(`voice:${participant.channel}`);
  }

  #putPoll(poll: Poll): void {
    this.#polls.set(poll.id, poll);
    this.#missing.delete(`poll:${poll.id}`);
    this.#touch(`poll:${poll.id}`);
  }

  #setMyVotes(pollId: string, options: ReadonlySet<number>): void {
    this.#myVotes.set(pollId, options);
    this.#touch(`poll:${pollId}`);
  }

  #removePoll(id: string): void {
    this.#touchRecord(`poll:${id}`);
    this.#forgetPoll(id);
  }

  /** Forgets a poll with the caller's votes and write-ins in it, saying nothing of the server. */
  #forgetPoll(id: string): void {
    const held = [this.#polls.delete(id), this.#myVotes.delete(id), this.#myWriteIns.delete(id)];
    if (held.some(Boolean)) {
      this.#touch(`poll:${id}`);
    }
  }

  /**
   * Installs what plugins say about `messageIds`, as a read that asked for annotations
   * returned them: every message it read has exactly the annotations listed for it.
   */
  setAnnotations(messageIds: readonly string[], annotations: readonly MessageAnnotation[]): void {
    this.#batch(() => {
      for (const id of messageIds) {
        this.#clearAnnotations(id);
      }
      for (const annotation of annotations) {
        this.#putAnnotation(annotation);
      }
    });
  }

  /** Installs what plugins say about a person, as `GET /users/{user}/annotations` answered. */
  setUserAnnotations(userId: string, annotations: readonly UserAnnotation[]): void {
    this.#batch(() => {
      this.#userAnnotations.set(userId, new Map(annotations.map((a) => [a.id, a])));
      this.#touch(`userAnnotations:${userId}`);
    });
  }

  /**
   * Installs the plugins the deployment runs, as `GET /plugins` answered. What was held of a
   * plugin the catalogue no longer lists goes with it: its annotations of messages and people,
   * and each community's use of it. Nothing says when a plugin is removed but the catalogue.
   */
  setPlugins(plugins: readonly PluginInfo[]): void {
    this.#batch(() => {
      this.#plugins = plugins;
      this.#touch("plugins");
      const gone = (pluginId: string) => this.plugin(pluginId) === undefined;
      for (const [messageId, held] of this.#annotations) {
        for (const [id, annotation] of Array.from(held)) {
          if (gone(annotation.plugin)) {
            held.delete(id);
            this.#annotated.delete(id);
          }
        }
        // Shown only for plugins the deployment runs, so a new catalogue changes what is shown.
        this.#touch(`annotations:${messageId}`);
      }
      for (const [userId, held] of this.#userAnnotations) {
        for (const [id, annotation] of Array.from(held)) {
          if (gone(annotation.plugin)) {
            held.delete(id);
          }
        }
        this.#touch(`userAnnotations:${userId}`);
      }
      for (const [communityId, held] of this.#communityPlugins) {
        let changed = false;
        for (const pluginId of Array.from(held.keys())) {
          if (gone(pluginId)) {
            held.delete(pluginId);
            changed = true;
          }
        }
        if (changed) {
          this.#touch(`communityPlugins:${communityId}`);
        }
      }
    });
  }

  /** Installs a community's use of each plugin, as its plugins' managers read it. */
  setCommunityPlugins(communityId: string, plugins: readonly CommunityPlugin[]): void {
    this.#batch(() => {
      this.#communityPlugins.set(communityId, new Map(plugins.map((p) => [p.plugin, p])));
      this.#touch(`communityPlugins:${communityId}`);
    });
  }

  /** Stores one community's use of one plugin, as a write answered it. */
  putCommunityPlugin(record: CommunityPlugin): void {
    this.#batch(() => {
      let held = this.#communityPlugins.get(record.community);
      if (held === undefined) {
        held = new Map();
        this.#communityPlugins.set(record.community, held);
      }
      held.set(record.plugin, record);
      this.#touch(`communityPlugins:${record.community}`);
    });
  }

  #putAnnotation(annotation: MessageAnnotation): void {
    let held = this.#annotations.get(annotation.message);
    if (held === undefined) {
      held = new Map();
      this.#annotations.set(annotation.message, held);
    }
    held.set(annotation.id, annotation);
    this.#annotated.set(annotation.id, annotation.message);
    this.#touch(`annotations:${annotation.message}`);
  }

  #clearAnnotations(messageId: string): void {
    const held = this.#annotations.get(messageId);
    if (held === undefined) {
      return;
    }
    for (const id of held.keys()) {
      this.#annotated.delete(id);
    }
    this.#annotations.delete(messageId);
    this.#touch(`annotations:${messageId}`);
  }

  /**
   * Installs the reactions a message read brought for `messageIds`, replacing what was held for
   * each; a message the read brought no summary for has none.
   */
  setReactions(
    messageIds: readonly string[],
    summaries: readonly ReactionSummary[],
    options: ReadOptions = {},
  ): void {
    this.#batch(() => {
      const byMessage = new Map<string, Map<string, EmojiReactions>>();
      for (const summary of summaries) {
        let byEmoji = byMessage.get(summary.messageId);
        if (byEmoji === undefined) {
          byEmoji = new Map();
          byMessage.set(summary.messageId, byEmoji);
        }
        byEmoji.set(summary.emoji, {
          count: summary.count,
          me: summary.me,
          users: summary.users,
        });
      }
      for (const id of messageIds) {
        if (!this.#fresh(`reactions:${id}`, options.since)) {
          continue;
        }
        const byEmoji = byMessage.get(id);
        if (byEmoji === undefined) {
          if (!this.#reactions.delete(id)) {
            continue;
          }
        } else {
          this.#reactions.set(id, byEmoji);
        }
        this.#touch(`reactions:${id}`);
      }
    });
  }

  /**
   * Counts one person's reaction in or out. The caller's own reaction is applied from the
   * request's answer and again from its event, so a second telling of it changes nothing;
   * anyone else's arrives once, as an event.
   */
  #applyReaction(messageId: string, emoji: string, userId: string, added: boolean): void {
    // The server leaves out the reactions of those the caller blocked, and so does the stream.
    if (this.#blocked.has(userId)) {
      return;
    }
    // A message not held has no summary to count in or out of: the read that brings the
    // message brings its reactions whole (`setReactions`), and nothing drops a summary kept
    // for a message that never comes.
    if (!this.#messages.has(messageId)) {
      return;
    }
    const current = this.#reactions.get(messageId) ?? EMPTY_REACTIONS;
    const summary = current.get(emoji);
    const mine = userId === this.#myUserId;
    const counted = summary !== undefined && (mine ? summary.me : summary.users.includes(userId));
    // Told twice. Whether someone else beyond the named few already reacted cannot be told,
    // but their events arrive once.
    if (added && counted) {
      return;
    }
    // The caller's own reaction, already gone.
    if (!added && mine && !counted) {
      return;
    }
    // A fresh map, so subscribers see a new reference, in the same emoji order.
    const next = new Map(current);
    if (added) {
      const base = summary ?? { count: 0, me: false, users: [] };
      next.set(emoji, {
        count: base.count + 1,
        me: base.me || mine,
        users: base.users.length < REACTION_SUMMARY_USERS ? [...base.users, userId] : base.users,
      });
    } else if (summary !== undefined) {
      if (summary.count <= 1) {
        next.delete(emoji);
      } else {
        next.set(emoji, {
          count: summary.count - 1,
          me: summary.me && !mine,
          users: summary.users.filter((id) => id !== userId),
        });
      }
    } else {
      return;
    }
    if (next.size === 0) {
      this.#reactions.delete(messageId);
    } else {
      this.#reactions.set(messageId, next);
    }
    this.#touchRecord(`reactions:${messageId}`);
    this.#touch(`reactions:${messageId}`);
  }

  #removeMessage(id: string): void {
    this.#unreadTags.delete(id);
    // An edit of it, or an echo of it, waiting for its channel's mana went with it.
    for (const [heldId, entry] of this.#heldMessages) {
      if (entry.message.target === id) {
        this.#settleHeld(heldId);
        this.forgetHeldMessage(heldId);
      }
    }
    // A link to it now finds it deleted.
    const link = this.#links.get(id);
    if (link?.state === "available") {
      this.#links.set(id, { ...link, state: "deleted" });
      this.#touch(`link:${id}`);
    }
    this.#remember(this.#tombstones, id);
    const message = this.#messages.get(id);
    if (message === undefined) {
      return;
    }
    this.#messages.delete(id);
    this.#loose.delete(id);
    this.#touch(`message:${id}`);
    this.#letGoOfAttachments(message.attachments);
    if (this.#reactions.delete(id)) {
      this.#touch(`reactions:${id}`);
    }
    this.#clearAnnotations(id);
    // Deleting the message a poll is shown in ends the poll on the server too.
    if (message.kind === "poll" && message.poll != null) {
      this.#removePoll(message.poll);
    }
    const window = this.#windows.get(message.channelId);
    if (window?.ids.includes(id)) {
      this.#windows.set(message.channelId, {
        ...window,
        ids: window.ids.filter((other) => other !== id),
      });
      this.#touch(`messages:${message.channelId}`);
    }
  }

  /**
   * Adds a message that just came to its channel's window, when that window is at the latest,
   * and answers whether the window holds it.
   */
  #appendToWindow(message: Message): boolean {
    const window = this.#windows.get(message.channelId);
    if (window === undefined) {
      return false;
    }
    const at = lowerBound(window.ids, message.id);
    if (window.ids[at] === message.id) {
      return true;
    }
    if (!window.atLatest) {
      return false;
    }
    let ids = window.ids.slice();
    ids.splice(at, 0, message.id);
    let hasOlder = window.hasOlder;
    // A window followed live for long enough would otherwise grow without bound; the oldest go
    // only once it is well past the cap (`LIVE_WINDOW_MAX_MESSAGES`), never from under a reader.
    if (ids.length > LIVE_WINDOW_MAX_MESSAGES) {
      for (const id of ids.slice(0, ids.length - WINDOW_MAX_MESSAGES)) {
        this.#evictMessage(id);
      }
      ids = ids.slice(ids.length - WINDOW_MAX_MESSAGES);
      hasOlder = true;
    }
    this.#windows.set(message.channelId, { ...window, ids, hasOlder });
    this.#touch(`messages:${message.channelId}`);
    return true;
  }

  /**
   * Forgets a message that fell out of its window, or that no window held, with its reactions
   * and attachments (`#forgetUnnamedAttachments`).
   * Unlike a delete this says nothing about the server; the message is read again when the
   * window returns to it, or by whoever shows it next. A link that found it readable is
   * forgotten with it, to be read again too, since without the message it would read as one
   * to a message deleted.
   */
  #evictMessage(id: string): void {
    this.#loose.delete(id);
    const message = this.#messages.get(id);
    if (message !== undefined) {
      this.#messages.delete(id);
      this.#touch(`message:${id}`);
      this.#letGoOfAttachments(message.attachments);
    }
    if (this.#reactions.delete(id)) {
      this.#touch(`reactions:${id}`);
    }
    this.#clearAnnotations(id);
    // What was worked out for it, though there was nothing to say.
    this.#touch(`annotations:${id}`);
    this.#touch(`held:thread-of:${id}`);
    if (this.#links.get(id)?.state === "available") {
      this.#links.delete(id);
      this.#touch(`link:${id}`);
    }
    // Its poll, unless shown apart from it, which reads it again with the caller's votes.
    const poll = message?.poll;
    if (poll != null && !this.#listeners.has(`poll:${poll}`)) {
      this.#forgetPoll(poll);
    }
  }

  /** A window's subscriber came: the channel is shown, most recently of all. */
  #noteWindowShown(channelId: string): void {
    const window = this.#windows.get(channelId);
    if (window !== undefined) {
      this.#windows.delete(channelId);
      this.#windows.set(channelId, window);
    }
  }

  /**
   * Drops the windows shown longest ago past `KEPT_WINDOWS_MAX`, leaving any that something
   * shows (a subscriber to its topic). Their messages are loose from then on.
   */
  #trimWindows(): void {
    let over = this.#windows.size - KEPT_WINDOWS_MAX;
    for (const [channelId, window] of this.#windows) {
      if (over <= 0) {
        break;
      }
      if (this.#listeners.has(`${WINDOW_TOPIC}${channelId}`)) {
        continue;
      }
      over -= 1;
      this.#windows.delete(channelId);
      this.#touch(`${WINDOW_TOPIC}${channelId}`);
      for (const id of window.ids) {
        this.#noteLoose(id);
      }
    }
  }

  /** Notes that a held message may be in no window, as the newest such. */
  #noteLoose(id: string): void {
    this.#loose.delete(id);
    this.#loose.add(id);
    this.#trimLoose();
  }

  /**
   * Whether a message no window holds is still needed: something shows it (a subscriber to its
   * topic). An unread one that tags the caller is remembered apart (`#unreadTags`).
   */
  #needed(message: Message): boolean {
    return this.#listeners.has(`message:${message.id}`);
  }

  /**
   * Lets unread tags go past `UNREAD_TAGS_MAX`, down to `UNREAD_TAGS_AFTER_TRIM`: those read
   * since, or in a channel no longer held, first, then the oldest.
   */
  #trimUnreadTags(): void {
    if (this.#unreadTags.size <= UNREAD_TAGS_MAX) {
      return;
    }
    for (const [id, channel] of this.#unreadTags) {
      if (!this.#channels.has(channel) || this.unreadTagIn(id) === undefined) {
        this.#unreadTags.delete(id);
      }
    }
    for (const id of this.#unreadTags.keys()) {
      if (this.#unreadTags.size <= UNREAD_TAGS_AFTER_TRIM) {
        break;
      }
      this.#unreadTags.delete(id);
    }
  }

  /**
   * Notes that a held message was posted or dropped, which a read answering after must not
   * bring back; read answers within `TOUCH_MEMORY_MS`, long before a thousand more settle.
   */
  #settleHeld(id: string): void {
    this.#settledHeld.add(id);
    this.#trimOldest(this.#settledHeld, ONE_AT_A_TIME_KEPT_MAX, () => null);
  }

  /**
   * Lets the oldest of `held` go while it holds more than `max`, but none whose topic
   * (`topic`) something subscribes to or that `keep` keeps, touching each topic let go; what
   * has no topic (`null`) is shown by nothing and goes in turn.
   */
  #trimOldest<K extends string>(
    held: Map<K, unknown> | Set<K>,
    max: number,
    topic: (key: K) => Topic | null,
    keep: (key: K) => boolean = () => false,
  ): void {
    if (held.size <= max) {
      return;
    }
    for (const key of held.keys()) {
      if (held.size <= max) {
        break;
      }
      const shown = topic(key);
      if (shown === null) {
        held.delete(key);
      } else if (!this.#listeners.has(shown) && !keep(key)) {
        held.delete(key);
        this.#touch(shown);
      }
    }
  }

  /** Notes that what is kept of people per community grew, past which some of it goes. */
  #notePeopleKept(): void {
    this.#peopleOver ||= this.#memberRoles.size + this.#nicknames.size > this.#membershipsTrimAt;
  }

  /**
   * Lets the people put longest ago go past `USERS_KEPT_MAX`, down to `USERS_KEPT_AFTER_TRIM`,
   * but none shown or named (`#namedUsers`), and with them what is kept of them per community
   * and what plugins say of them; what is kept per community of anyone else not held goes too.
   */
  #trimPeople(): void {
    this.#peopleOver = false;
    const named = this.#namedUsers();
    const kept = (id: string): boolean => named.has(id) || this.#listeners.has(`user:${id}`);
    if (this.#users.size > USERS_KEPT_MAX) {
      for (const [id, user] of this.#users) {
        if (this.#users.size <= USERS_KEPT_AFTER_TRIM) {
          break;
        }
        if (kept(id)) {
          continue;
        }
        this.#users.delete(id);
        this.#touch(`user:${id}`);
        if (user.bot) {
          this.#touch("bots");
        }
      }
    }
    const held = (id: string): boolean => this.#users.has(id) || kept(id);
    for (const [map, topic] of [
      [this.#memberRoles, "roles"],
      [this.#nicknames, "nicknames"],
    ] as const) {
      for (const key of map.keys()) {
        const at = key.indexOf("/");
        if (!held(key.slice(at + 1))) {
          map.delete(key);
          this.#touch(`${topic}:${key.slice(0, at)}`);
        }
      }
    }
    for (const id of this.#userAnnotations.keys()) {
      if (!held(id)) {
        this.#userAnnotations.delete(id);
        this.#touch(`userAnnotations:${id}`);
      }
    }
    // What is kept per community now names only people held, whom the cap bounds; the next
    // pass for it comes once it has grown by a tenth.
    this.#membershipsTrimAt = Math.max(
      MEMBERSHIPS_KEPT_MAX,
      Math.ceil((this.#memberRoles.size + this.#nicknames.size) * 1.1),
    );
  }

  /**
   * Everyone a record the store holds names, whom what shows that record reads: the caller,
   * the members sampled, the authors of messages and whoever they tag or name, those reacting,
   * in calls, ringing or rung, typing, banned or muted, owning a community, inviting, in a DM,
   * blocked, the caller's bots, and those who made polls.
   */
  #namedUsers(): Set<string> {
    const named = new Set<string>(this.#blocked);
    const add = (id: string | null | undefined): void => {
      if (id != null) {
        named.add(id);
      }
    };
    const addAll = (ids: Iterable<string>): void => {
      for (const id of ids) {
        named.add(id);
      }
    };
    const fromMessage = (message: Message): void => {
      add(message.author);
      add(message.commandBot);
      addAll(message.alteredBy);
      addAll(message.mentions.users);
    };
    add(this.#myUserId);
    for (const members of this.#members.values()) {
      addAll(members);
    }
    for (const message of this.#messages.values()) {
      fromMessage(message);
    }
    for (const kept of this.#warned.values()) {
      fromMessage(kept.message);
    }
    for (const reactions of this.#reactions.values()) {
      for (const summary of reactions.values()) {
        addAll(summary.users);
      }
    }
    for (const participants of this.#voiceParticipants.values()) {
      addAll(participants.keys());
    }
    for (const rings of this.#voiceRings.values()) {
      for (const ring of rings.values()) {
        add(ring.caller);
        add(ring.user);
      }
    }
    for (const typing of this.#typing.values()) {
      addAll(typing.keys());
    }
    for (const lists of [this.#bans, this.#voiceMutes]) {
      for (const list of lists.values()) {
        addAll(list.keys());
      }
    }
    for (const key of [...this.#banOf.keys(), ...this.#voiceMuteOf.keys()]) {
      named.add(key.slice(key.indexOf(":") + 1));
    }
    for (const community of this.#communities.values()) {
      add(community.owner);
    }
    for (const invite of this.#invites.values()) {
      add(invite.createdBy);
    }
    for (const channel of this.#channels.values()) {
      addAll(channel.recipients);
    }
    for (const poll of this.#polls.values()) {
      add(poll.createdBy);
    }
    for (const user of this.#users.values()) {
      if (user.bot && user.botOwner != null && user.botOwner === this.#myUserId) {
        named.add(user.id);
      }
    }
    return named;
  }

  /**
   * Lets the threads put longest ago go past `THREADS_KEPT_MAX`, down to
   * `THREADS_KEPT_AFTER_TRIM`, but none shown or holding anything of the caller's: followed,
   * muted, read, its messages or pins read, a message of theirs held in it, or started from a
   * message held, whose summary shows it. Unlike a removal this says nothing about the server:
   * one shown again is read again.
   */
  #trimThreads(): void {
    this.#threadsOver = false;
    const named = new Set<string>();
    for (const message of this.#messages.values()) {
      if (message.thread != null) {
        named.add(message.thread);
      }
    }
    for (const entry of this.#heldMessages.values()) {
      named.add(entry.message.channelId);
    }
    for (const id of this.#threads) {
      if (this.#threads.size <= THREADS_KEPT_AFTER_TRIM) {
        break;
      }
      if (
        named.has(id) ||
        this.#listeners.has(`channel:${id}`) ||
        this.#listeners.has(`${WINDOW_TOPIC}${id}`) ||
        this.#windows.has(id) ||
        this.#follows.has(id) ||
        this.#mutes.has(id) ||
        this.#readStates.has(id) ||
        this.#threadReads.has(id) ||
        this.#pins.has(id)
      ) {
        continue;
      }
      const thread = this.#channels.get(id);
      this.#threads.delete(id);
      this.#channels.delete(id);
      this.#channelOnline.delete(id);
      this.#channelOnlineToldAt.delete(id);
      this.#touch(`channel:${id}`);
      this.#touch(`channelAccess:${id}`);
      if (thread?.community != null) {
        this.#touch(`channels:${thread.community}`);
      }
    }
  }

  /**
   * Forgets the loose messages longest so past `LOOSE_MESSAGES_MAX`. One a window holds after
   * all is loose no longer; one still needed takes its turn again as the newest.
   */
  #trimLoose(): void {
    let over = this.#loose.size - LOOSE_MESSAGES_MAX;
    for (const id of this.#loose) {
      if (over <= 0) {
        break;
      }
      over -= 1;
      this.#loose.delete(id);
      const message = this.#messages.get(id);
      if (message === undefined) {
        continue;
      }
      const window = this.#windows.get(message.channelId);
      if (window?.ids[lowerBound(window.ids, id)] === id) {
        continue;
      }
      if (this.#needed(message)) {
        this.#loose.add(id);
      } else {
        this.#evictMessage(id);
      }
    }
  }

  #putInvite(invite: Invite): void {
    this.#invites.set(invite.code, invite);
    this.#touch(`invite:${invite.code}`);
    this.#touch(`invites:${invite.community}`);
  }

  #removeInvite(code: string): void {
    const invite = this.#invites.get(code);
    if (invite === undefined) {
      return;
    }
    this.#invites.delete(code);
    this.#touch(`invite:${code}`);
    this.#touch(`invites:${invite.community}`);
  }

  #addMember(communityId: string, userId: string): void {
    let members = this.#members.get(communityId);
    if (members === undefined) {
      members = new Set();
      this.#members.set(communityId, members);
    }
    if (members.has(userId) || (members.size >= MEMBERS_SAMPLED_MAX && userId !== this.#myUserId)) {
      return;
    }
    members.add(userId);
    let memberOf = this.#memberOf.get(userId);
    if (memberOf === undefined) {
      memberOf = new Set();
      this.#memberOf.set(userId, memberOf);
    }
    memberOf.add(communityId);
    this.#touchMembers(communityId);
  }

  #removeMember(communityId: string, userId: string): void {
    const members = this.#members.get(communityId);
    if (!members?.delete(userId)) {
      return;
    }
    const memberOf = this.#memberOf.get(userId);
    memberOf?.delete(communityId);
    if (memberOf?.size === 0) {
      this.#memberOf.delete(userId);
    }
    this.#touchMembers(communityId);
  }

  #replaceMembers(communityId: string, userIds: readonly string[]): void {
    for (const userId of Array.from(this.#members.get(communityId) ?? [])) {
      this.#removeMember(communityId, userId);
    }
    for (const userId of userIds) {
      this.#addMember(communityId, userId);
    }
  }
}

export type { UserCommunity };
