// The shared vectors in `spec/store/`, which the GPUI client's record store runs too
// (`client/gpui/core/tests/store_vectors.rs`), so the two stores answer alike. Each case is a
// fresh store, writes made to it, and what its reads answer after each. A step or a read this
// runner does not know fails its case rather than passing over it.

import { readFileSync, readdirSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { type CommunityPermissions, RecordStore, type ReadOptions, type Topic } from "../src";

type Json = null | boolean | number | string | Json[] | JsonObject;
// An interface, since a type alias of `Record<string, Json>` would refer to itself.
interface JsonObject {
  [key: string]: Json;
}

interface Case {
  name: string;
  steps: Json[];
}

const SPEC = new URL("../../../../spec/", import.meta.url);
const templates = JSON.parse(
  readFileSync(new URL("store_templates.json", SPEC), "utf8"),
) as JsonObject;
const files = readdirSync(new URL("store/", SPEC))
  .filter((name) => name.endsWith(".json"))
  .sort();

/** Writes out each `{"$name": {...}}` in `value` as the template `name` with the fields given. */
function expand(value: Json): Json {
  if (Array.isArray(value)) {
    return value.map(expand);
  }
  if (value !== null && typeof value === "object") {
    const keys = Object.keys(value);
    const only = keys[0];
    if (keys.length === 1 && only?.startsWith("$") === true) {
      const template = templates[only.slice(1)];
      if (template === undefined) {
        throw new Error(`no template ${only.slice(1)}`);
      }
      return { ...(template as JsonObject), ...(expand(value[only] ?? null) as JsonObject) };
    }
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, expand(item)]));
  }
  return value;
}

/** Topics whose JSON names one record or list by id and whose string is `<name>:<id>`. */
const BY_ID = new Set([
  "community",
  "channel",
  "category",
  "user",
  "message",
  "attachment",
  "channels",
  "categories",
  "members",
  "messages",
  "reactions",
  "poll",
  "icon",
  "voice",
  "invites",
  "invite",
  "roles",
  "nicknames",
  "access",
  "channelAccess",
  "pins",
  "held",
  "scheduled",
  "bulkBan",
  "commands",
  "annotations",
  "userAnnotations",
  "communityPlugins",
  "emoji",
  "bans",
  "voiceMutes",
  "link",
  "warned",
  "read",
  "mute",
  "categoryMute",
  "collapse",
  "block",
  "follow",
  "typing",
  "mana",
]);
/** Topics of the store as a whole, named alike in both. */
const WHOLE = new Set([
  "me",
  "communities",
  "dms",
  "people",
  "unread",
  "notifications",
  "silenced",
  "blocks",
  "admin",
  "reports",
  "email",
  "security",
  "bots",
  "presence",
  "rings",
  "saved",
  "plugins",
]);

/** The store's topic for a topic as the vectors write it. */
function topic(value: Json): Topic {
  if (typeof value === "string") {
    if (!WHOLE.has(value)) {
      throw new Error(`no topic ${value}`);
    }
    return value;
  }
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(`no topic ${JSON.stringify(value)}`);
  }
  const entries = Object.entries(value);
  const [entry] = entries;
  if (entries.length !== 1 || entry === undefined) {
    throw new Error(`no topic ${JSON.stringify(value)}`);
  }
  const [name, id] = entry;
  if (name === "ban" || name === "voiceMute") {
    const [community, user] = id as [string, string];
    return `${name}:${community}:${user}`;
  }
  if (name === "frequentEmoji" && id === null) {
    return "frequentEmoji:";
  }
  if (typeof id !== "string") {
    throw new Error(`no topic ${JSON.stringify(value)}`);
  }
  switch (name) {
    case "channelOverrides":
    case "categoryOverrides":
      return `overrides:${id}`;
    case "heldThreadOf":
      return `held:thread-of:${id}`;
    case "savedMessage":
      return `saved:${id}`;
    case "channelOnline":
      return `channel-online:${id}`;
    case "frequentEmoji":
      return `frequentEmoji:${id}`;
  }
  if (!BY_ID.has(name)) {
    throw new Error(`no topic ${name}`);
  }
  return `${name}:${id}`;
}

/** Whether `answer` has what `wanted` gives: of an object only the keys given, at every depth. */
function holds(answer: unknown, wanted: Json, path: string): string | null {
  if (Array.isArray(wanted)) {
    if (!Array.isArray(answer) || answer.length !== wanted.length) {
      return `${path} (length)`;
    }
    for (const [index, item] of wanted.entries()) {
      const differs = holds(answer[index], item, `${path}[${String(index)}]`);
      if (differs !== null) {
        return differs;
      }
    }
    return null;
  }
  if (wanted !== null && typeof wanted === "object") {
    if (answer === null || typeof answer !== "object") {
      return path || "the top";
    }
    for (const [key, item] of Object.entries(wanted)) {
      const differs = holds(
        (answer as Record<string, unknown>)[key] ?? null,
        item,
        `${path}.${key}`,
      );
      if (differs !== null) {
        return differs;
      }
    }
    return null;
  }
  return answer === wanted ? null : path || "the top";
}

const sorted = (values: Iterable<string>): string[] => Array.from(values).sort();

/** What the store answers for `query`, as both runners write it. */
function answer(store: RecordStore, query: string, args: Json[]): unknown {
  // Each argument is read as whatever the store's method takes; a case that gives the wrong one
  // fails on the store's answer.
  const a = args as unknown as [never, never];
  switch (query) {
    case "myUserId":
      return store.myUserId;
    case "moderator":
      return store.moderator;
    case "openReports":
      return store.openReports;
    case "reportsChanges":
      return store.reportsChanges;
    case "emailChanges":
      return store.emailChanges;
    case "securityChanges":
      return store.securityChanges;
    case "access": {
      const [community, user] = a as string[];
      const access = store.access(community ?? "", user);
      return access === null ? null : accessOf(access);
    }
    case "channelAccess":
      return sorted(store.channelAccess(a[0]));
    case "deploymentPermissions":
      return Array.from(store.deploymentPermissions());
    case "nicknames":
      return Object.fromEntries(store.nicknames(a[0]));
    case "reactions":
      return Array.from(store.reactions(a[0]), ([emoji, summary]) => ({
        emoji,
        count: summary.count,
        me: summary.me,
        users: summary.users,
      }));
    case "unreadPlaces":
      return sorted(store.unreadPlaces());
    case "reactionChanges":
      return store.reactionChanges;
    case "myVotes":
    case "myWriteIns":
      return Array.from(store[query](a[0])).sort((x, y) => x - y);
    case "heldMessages":
      return store.heldMessages(heldPlace(a[0]));
    case "listComplete":
    case "listCursor":
      return store[query](topic(a[0]));
    case "standingBan": {
      // `null` is the answer that no ban stands; `undefined`, that it is not known.
      const ban = store.standingBan(a[0], a[1]);
      return ban === undefined ? "unknown" : ban;
    }
    case "plugins":
      return store.plugins();
    case "pluginKind": {
      const found = store.pluginKind(a[0]);
      return found === undefined ? null : { plugin: found.plugin.id, kind: found.kind };
    }
    case "me":
    case "user":
    case "userNamed":
    case "ownedBots":
    case "missing":
    case "community":
    case "isMember":
    case "communities":
    case "communityOrder":
    case "channel":
    case "channelRemoved":
    case "channels":
    case "category":
    case "categories":
    case "dms":
    case "dmActivity":
    case "dmsComplete":
    case "dmsCursor":
    case "people":
    case "memberIds":
    case "members":
    case "memberRoles":
    case "nickname":
    case "roles":
    case "customEmoji":
    case "customEmojiById":
    case "channelOverrides":
    case "categoryOverrides":
    case "message":
    case "messages":
    case "heldWindows":
    case "attachment":
    case "arrivedAt":
    case "departedAt":
    case "readState":
    case "unread":
    case "mentions":
    case "placeMentions":
    case "unreadChannels":
    case "channelsLastMessaged":
    case "unreadTagIn":
    case "mentionsMe":
    case "threadRead":
    case "unreadHeld":
    case "follows":
    case "notificationLevel":
    case "communityDefaultNotificationLevel":
    case "communityNotificationLevel":
    case "categoryNotificationLevel":
    case "notifies":
    case "inActivity":
    case "mute":
    case "ownMute":
    case "categoryMute":
    case "nextMuteEnd":
    case "collapsed":
    case "blocked":
    case "blockedUsers":
    case "blockedDmPeer":
    case "systemDmPeer":
    case "silenced":
    case "chosenPresence":
    case "doNotDisturb":
    case "chosenPresenceEnd":
    case "typers":
    case "mana":
    case "channelOnline":
    case "linkedMessage":
    case "warnedMessage":
    case "icon":
    case "saves":
    case "isSaved":
    case "pins":
    case "frequentEmoji":
    case "poll":
    case "heldMessage":
    case "scheduledMessages":
    case "scheduledMessage":
    case "invites":
    case "invite":
    case "bans":
    case "voiceMutes":
    case "voiceMuted":
    case "bulkBan":
    case "annotations":
    case "userAnnotations":
    case "plugin":
    case "communityPlugins":
    case "commands":
    case "channelVoice":
    case "myRings":
    case "shownWhenCollapsed":
    case "presenceWatchList":
    case "presenceCandidates":
      return (store[query] as (...args: never[]) => unknown)(...a);
    default:
      throw new Error(`no query ${query}`);
  }
}

/** A held message's place as the vectors write it, `{"channel": id}` or `{"threadOf": id}`. */
function heldPlace(place: Json): string {
  if (place !== null && typeof place === "object" && !Array.isArray(place)) {
    if (typeof place.channel === "string") {
      return place.channel;
    }
    if (typeof place.threadOf === "string") {
      return `thread-of:${place.threadOf}`;
    }
  }
  throw new Error(`no held place ${JSON.stringify(place)}`);
}

function accessOf(access: CommunityPermissions): unknown {
  return {
    owner: access.owner,
    moderator: access.moderator,
    held: sorted(access.held),
    roles: access.roles.map((role) => role.id),
  };
}

/** The value as JSON would carry it: `undefined` as `null`, and nothing but plain data. */
function plain(value: unknown): unknown {
  return value === undefined ? null : (JSON.parse(JSON.stringify(value)) as unknown);
}

/** The arguments the writes take, each read as whatever the store's method takes. */
type WriteArgument =
  | "annotations"
  | "asOf"
  | "at"
  | "atLatest"
  | "ban"
  | "bans"
  | "blocked"
  | "bulkBan"
  | "categories"
  | "categoryMutes"
  | "channel"
  | "chosen"
  | "code"
  | "commands"
  | "communities"
  | "community"
  | "deployment"
  | "dms"
  | "domain"
  | "emoji"
  | "hasOlder"
  | "home"
  | "icon"
  | "id"
  | "identities"
  | "included"
  | "invite"
  | "invites"
  | "kind"
  | "mana"
  | "me"
  | "memberships"
  | "message"
  | "messages"
  | "mine"
  | "muted"
  | "mutes"
  | "nextCursor"
  | "now"
  | "online"
  | "open"
  | "option"
  | "permissions"
  | "pins"
  | "plugins"
  | "poll"
  | "record"
  | "saves"
  | "scheduled"
  | "settings"
  | "sortIndex"
  | "state"
  | "statuses"
  | "summaries"
  | "thread"
  | "threads"
  | "until"
  | "user"
  | "users"
  | "voted";

function write(store: RecordStore, name: string, args: JsonObject): void {
  const since: ReadOptions = args.since === undefined ? {} : { since: args.since as number };
  const a = args as Record<WriteArgument, never>;
  switch (name) {
    case "bootstrap":
      store.setBootstrap(
        a.me,
        a.communities,
        (args.included ?? {}) as never,
        (args.deployment ?? undefined) as never,
      );
      return;
    case "event":
      store.applyEvent(args as never);
      return;
    case "ingest":
      store.ingest(a.included, since);
      return;
    case "replaceWindow":
      store.replaceWindow(
        a.channel,
        a.messages,
        { hasOlder: a.hasOlder, atLatest: a.atLatest },
        since,
      );
      return;
    case "prependWindow":
      store.prependWindow(a.channel, a.messages, a.hasOlder, since);
      return;
    case "appendWindow":
      store.appendWindow(a.channel, a.messages, a.atLatest, since);
      return;
    case "addMessage":
      store.addMessage(a.message);
      return;
    case "setReactions":
      store.setReactions(a.messages, a.summaries, since);
      return;
    case "markMissing":
      store.markMissing(a.kind, a.id);
      return;
    case "forgetRefusals":
      store.forgetRefusals();
      return;
    case "putReadState":
      store.putReadState(a.state);
      return;
    case "setLastRead":
      store.setLastRead(a.channel, a.message);
      return;
    case "markUnread":
      store.markUnread(a.state);
      return;
    case "releaseUnreadHold":
      store.releaseUnreadHold(a.channel);
      return;
    case "setThreadRead":
      store.setThreadRead(a.thread, a.message);
      return;
    case "replaceMutes":
      store.replaceMutes(a.mutes, a.categoryMutes);
      return;
    case "expireMutes":
      store.expireMutes(a.now);
      return;
    case "replaceCollapsed":
      store.replaceCollapsed(a.categories);
      return;
    case "replaceBlocks":
      store.replaceBlocks(a.users);
      return;
    case "setBlocked":
      store.setBlocked(a.user, a.blocked);
      return;
    case "setBlockedIdentities":
      store.setBlockedIdentities(a.domain, a.home, new Set(a.identities as string[]));
      return;
    case "replaceNotificationSettings":
      store.replaceNotificationSettings(a.settings);
      return;
    case "replaceFollows":
      store.replaceFollows(a.threads);
      return;
    case "setDms":
      store.setDms(a.dms, a.nextCursor);
      return;
    case "appendDms":
      store.appendDms(a.dms, a.nextCursor);
      return;
    case "setDeploymentPermissions":
      store.setDeploymentPermissions(a.permissions);
      return;
    case "setOpenReports":
      store.setOpenReports(a.open);
      return;
    case "setCommunityOrder":
      store.setCommunityOrder(a.community, a.sortIndex);
      return;
    case "noteMemberships":
      store.noteMemberships(a.memberships, since);
      return;
    case "forgetUser":
      store.forgetUser(a.user);
      return;
    case "applyStatuses":
      store.applyStatuses(a.statuses, since);
      return;
    case "noteStatuses":
      store.noteStatuses(a.statuses);
      return;
    case "setChosenPresence":
      store.setChosenPresence(a.chosen);
      return;
    case "expireChosenPresence":
      store.expireChosenPresence(a.now);
      return;
    case "noteTyping":
      store.noteTyping(a.channel, a.user, a.until);
      return;
    case "expireTyping":
      store.expireTyping(a.now);
      return;
    case "forgetTyping":
      store.forgetTyping();
      return;
    case "noteMana":
      store.noteMana(a.channel, a.mana);
      return;
    case "forgetMana":
      store.forgetMana();
      return;
    case "setChannelOnline":
      store.setChannelOnline(a.channel, a.online, args.since as number);
      return;
    case "noteChannelOnline":
      store.noteChannelOnline(a.channel, a.online, a.at);
      return;
    case "putIcon":
      store.putIcon(a.icon);
      return;
    case "replaceSaves":
      store.replaceSaves(a.saves);
      return;
    case "setPins":
      store.setPins(a.channel, a.pins);
      return;
    case "setFrequentEmoji":
      store.setFrequentEmoji(a.community, a.emoji, a.asOf);
      return;
    case "addPoll":
      store.addPoll(a.poll);
      return;
    case "setMyVote":
      store.setMyVote(a.poll, a.option, a.voted);
      return;
    case "setMyWriteIn":
      store.setMyWriteIn(a.poll, a.option, a.mine);
      return;
    case "putHeldMessage":
      store.putHeldMessage(a.message);
      return;
    case "replaceHeldMessages":
      store.replaceHeldMessages(a.messages);
      return;
    case "forgetHeldMessage":
      store.forgetHeldMessage(a.id);
      return;
    case "fillScheduledMessage":
      store.fillScheduledMessage(a.scheduled);
      return;
    case "replaceScheduledMessages":
      store.replaceScheduledMessages(a.scheduled);
      return;
    case "forgetScheduledMessage":
      store.forgetScheduledMessage(a.id);
      return;
    case "replaceInvites":
      store.replaceInvites(a.community, a.invites, a.nextCursor);
      return;
    case "appendInvites":
      store.appendInvites(a.community, a.invites, a.nextCursor);
      return;
    case "upsertInvite":
      store.upsertInvite(a.invite);
      return;
    case "removeInvite":
      store.removeInvite(a.code);
      return;
    case "replaceBans":
      store.replaceBans(a.community, a.bans, a.nextCursor);
      return;
    case "appendBans":
      store.appendBans(a.community, a.bans, a.nextCursor);
      return;
    case "replaceVoiceMutes":
      store.replaceVoiceMutes(a.community, a.mutes, a.nextCursor);
      return;
    case "appendVoiceMutes":
      store.appendVoiceMutes(a.community, a.mutes, a.nextCursor);
      return;
    case "setStandingBan":
      store.setStandingBan(a.community, a.user, a.ban);
      return;
    case "setVoiceMuted":
      store.setVoiceMuted(a.community, a.user, a.muted);
      return;
    case "putBulkBan":
      store.putBulkBan(a.bulkBan);
      return;
    case "setAnnotations":
      store.setAnnotations(a.messages, a.annotations);
      return;
    case "setUserAnnotations":
      store.setUserAnnotations(a.user, a.annotations);
      return;
    case "setPlugins":
      store.setPlugins(a.plugins);
      return;
    case "setCommunityPlugins":
      store.setCommunityPlugins(a.community, a.plugins);
      return;
    case "putCommunityPlugin":
      store.putCommunityPlugin(a.record);
      return;
    case "setCommands":
      store.setCommands(a.channel, a.commands);
      return;
    case "clear":
      store.clear();
      return;
    default:
      throw new Error(`no step ${name}`);
  }
}

function run(steps: Json[]): void {
  let now = 0;
  const store = new RecordStore({ now: () => now });
  let touched: Set<Topic> | null = null;
  let changes: Topic[] = [];
  store.onChange((topics) => {
    changes.push(...topics);
  });
  const subscriptions = new Map<Topic, (() => void)[]>();
  for (const [index, step] of steps.entries()) {
    const entries = Object.entries(step as JsonObject);
    const [entry] = entries;
    if (entries.length !== 1 || entry === undefined) {
      throw new Error(`step ${String(index)}: a step has one key`);
    }
    const [kind, args] = entry;
    const at = `step ${String(index)} (${kind})`;
    switch (kind) {
      case "now":
        now = args as number;
        break;
      case "subscribe": {
        const key = topic(args);
        const ends = subscriptions.get(key) ?? [];
        ends.push(store.subscribe(key, () => undefined));
        subscriptions.set(key, ends);
        break;
      }
      case "unsubscribe": {
        const end = subscriptions.get(topic(args))?.pop();
        if (end === undefined) {
          throw new Error(`${at}: nothing subscribed to unsubscribe`);
        }
        end();
        break;
      }
      case "expect": {
        const e = args as JsonObject;
        const query = e.query as string;
        const given = (e.args ?? []) as Json[];
        const got = plain(answer(store, query, given));
        if ("is" in e) {
          expect(got, `${at}: ${query}${JSON.stringify(given)}`).toEqual(e.is);
        } else if ("has" in e) {
          const differs = holds(got, e.has ?? null, "");
          expect(differs, `${at}: ${query}${JSON.stringify(given)} is ${JSON.stringify(got)}`).toBe(
            null,
          );
        } else {
          throw new Error(`${at}: an expectation says one of is and has`);
        }
        break;
      }
      case "expectTouched": {
        if (touched === null) {
          throw new Error(`${at}: no write before it`);
        }
        const expected = new Set((args as Json[]).map(topic));
        expect(sorted(touched), at).toEqual(sorted(expected));
        break;
      }
      default:
        changes = [];
        write(store, kind, args as JsonObject);
        touched = new Set(changes);
    }
  }
}

describe("the shared record store vectors", () => {
  it("has vector files", () => {
    expect(files.length).toBeGreaterThan(0);
  });
  for (const file of files) {
    const { cases } = JSON.parse(readFileSync(new URL(`store/${file}`, SPEC), "utf8")) as {
      cases: Case[];
    };
    describe(file, () => {
      it("has cases", () => {
        expect(cases.length).toBeGreaterThan(0);
      });
      for (const c of cases) {
        it(c.name, () => {
          run(expand(c.steps) as Json[]);
        });
      }
    });
  }
});
