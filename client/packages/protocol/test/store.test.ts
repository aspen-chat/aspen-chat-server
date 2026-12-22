import { describe, expect, it, vi } from "vitest";
import {
  KEPT_WINDOWS_MAX,
  LOOSE_MESSAGES_MAX,
  MEMBERS_SAMPLED_MAX,
  THREADS_KEPT_MAX,
  UNREAD_TAGS_MAX,
  USERS_KEPT_MAX,
  RecordStore,
  TEMPLATES,
  TOUCH_MEMORY_MS,
  TOUCHES_MAX,
  WINDOW_MAX_MESSAGES,
  groupChannels,
  type Category,
  type Channel,
  type Community,
  type Invite,
  type LinkPreview,
  type Message,
  type Poll,
  type User,
} from "../src";
import { kindNotifies } from "../src/notifyRules";

/** UUIDv7-shaped ids whose lexical order is their numeric order. */
function id(n: number): string {
  return `0190f0a0-0000-7000-8000-${n.toString(16).padStart(12, "0")}`;
}

const me: User = {
  id: id(1),
  name: "kate",
  icon: null,
  onlineStatus: "online",
  bot: false,
  system: false,
  botPublic: false,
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
};
const bob: User = {
  id: id(2),
  name: "bob",
  icon: null,
  onlineStatus: "offline",
  bot: false,
  system: false,
  botPublic: false,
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
};
const aspen: Community = { id: id(10), name: "Aspen", icon: null, owner: null };
const birch: Community = { id: id(11), name: "Birch", icon: null, owner: null };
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
const dev: Channel = {
  id: id(21),
  community: aspen.id,
  parentCategory: id(30),
  name: "dev",
  sortIndex: 1,
  ty: "text",
  replyCount: 0,
  recipients: [],
  lastReplyAt: null,
  parentChannel: null,
  pluginType: null,
  starterMessage: null,
};
const examplePreview: LinkPreview = {
  url: "https://example.org",
  title: "Example",
  description: null,
  siteName: null,
  imageUrl: null,
  imageWidth: null,
  imageHeight: null,
  themeColor: null,
  video: null,
};
const work: Category = { id: id(30), community: aspen.id, name: "Work", sortIndex: 0 };

function message(n: number, channelId = general.id, author = me.id): Message {
  return {
    id: id(1000 + n),
    channelId,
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

function bootstrapped(): RecordStore {
  const store = new RecordStore();
  store.setBootstrap(me, [aspen, birch], {
    channels: [general, dev],
    categories: [work],
    users: [me, bob],
    userCommunities: [
      { community: aspen.id, user: me.id, sortIndex: 0, roles: [], nickname: null },
      { community: aspen.id, user: bob.id, sortIndex: 0, roles: [], nickname: null },
      { community: birch.id, user: me.id, sortIndex: 0, roles: [], nickname: null },
    ],
  });
  return store;
}

describe("RecordStore bootstrap", () => {
  it("indexes communities, channels, categories, and members", () => {
    const store = bootstrapped();
    expect(store.me()).toEqual(me);
    expect(store.communities().map((c) => c.name)).toEqual(["Aspen", "Birch"]);
    expect(store.channels(aspen.id).map((c) => c.name)).toEqual(["general", "dev"]);
    expect(store.categories(aspen.id)).toEqual([work]);
    expect(store.memberIds(aspen.id)).toEqual([me.id, bob.id]);
    expect(store.memberIds(birch.id)).toEqual([me.id]);
  });

  it("returns the same reference until something relevant changes", () => {
    const store = bootstrapped();
    const channels = store.channels(aspen.id);
    expect(store.channels(aspen.id)).toBe(channels);
    store.applyEvent({ serverEvent: "user", type: "update", id: bob.id, name: "robert" });
    expect(store.channels(aspen.id)).toBe(channels);
    store.applyEvent({ serverEvent: "channel", type: "update", id: dev.id, name: "development" });
    expect(store.channels(aspen.id)).not.toBe(channels);
    expect(store.channel(dev.id)?.name).toBe("development");
  });

  it("reconciles a second bootstrap, dropping what the server no longer lists", () => {
    const store = bootstrapped();
    store.replaceWindow(general.id, [message(1)], { hasOlder: false, atLatest: true });
    store.setBootstrap(me, [aspen], {
      channels: [general],
      categories: [],
      users: [me],
      userCommunities: [
        { community: aspen.id, user: me.id, sortIndex: 0, roles: [], nickname: null },
      ],
    });
    expect(store.communities()).toEqual([aspen]);
    expect(store.community(birch.id)).toBeUndefined();
    expect(store.channels(aspen.id)).toEqual([general]);
    expect(store.categories(aspen.id)).toEqual([]);
    expect(store.memberIds(aspen.id)).toEqual([me.id]);
    // History may have gaps after a resync, so windows are dropped and reloaded on demand.
    expect(store.messages(general.id)).toBeUndefined();
    expect(store.message(message(1).id)).toBeUndefined();
    // Users are kept: a stale record is harmless and cheaper than refetching every author.
    expect(store.user(bob.id)).toEqual(bob);
  });
});

describe("RecordStore telling its listeners", () => {
  it("tells of a record marked missing, a channel's mana, and the open reports as each is written", () => {
    const store = bootstrapped();
    const missing = vi.fn();
    const mana = vi.fn();
    const reports = vi.fn();
    store.subscribe(`icon:${id(900)}`, missing);
    store.subscribe(`mana:${general.id}`, mana);
    store.subscribe("reports", reports);
    store.markMissing("icon", id(900));
    expect(missing).toHaveBeenCalledTimes(1);
    store.noteMana(general.id, {
      level: 0,
      max: 100,
      recharge: 10,
      at: 0,
      serverAt: 0,
      queued: false,
    });
    expect(mana).toHaveBeenCalledTimes(1);
    store.setOpenReports(3);
    expect(reports).toHaveBeenCalledTimes(1);
  });

  it("forgets refusals when told access grew, and a record installed forgets its own", () => {
    const store = bootstrapped();
    const refused = message(700, dev.id, bob.id);
    const deleted = message(701, dev.id, bob.id);
    store.markMissing("user", id(4242));
    store.markMissing("message", refused.id);
    store.markMissing("channel", id(26));
    store.ingest({
      linkedMessages: [
        { id: refused.id, state: "unavailable", community: null },
        { id: deleted.id, state: "deleted", community: null },
      ],
    });
    const user = vi.fn();
    const link = vi.fn();
    store.subscribe(`user:${id(4242)}`, user);
    store.subscribe(`link:${refused.id}`, link);
    // The message read after all is no longer missing, nor its link unavailable.
    store.ingest({ messages: [{ ...refused, card: null }] });
    expect(store.missing("message", refused.id)).toBe(false);
    expect(store.linkedMessage(refused.id)).toBeUndefined();
    expect(link).toHaveBeenCalledTimes(1);
    store.forgetRefusals();
    expect(store.missing("user", id(4242))).toBe(false);
    expect(store.missing("channel", id(26))).toBe(false);
    expect(user).toHaveBeenCalledTimes(1);
    // A deletion stays what it is.
    expect(store.linkedMessage(deleted.id)?.state).toBe("deleted");
  });
});

describe("RecordStore events", () => {
  it("applies updates as merge patches and notifies exactly the touched topics", () => {
    const store = bootstrapped();
    const onAspen = vi.fn();
    const onList = vi.fn();
    const onBirch = vi.fn();
    store.subscribe(`community:${aspen.id}`, onAspen);
    store.subscribe("communities", onList);
    store.subscribe(`community:${birch.id}`, onBirch);
    store.applyEvent({ serverEvent: "community", type: "update", id: aspen.id, icon: id(99) });
    expect(store.community(aspen.id)).toEqual({ ...aspen, icon: id(99) });
    store.applyEvent({ serverEvent: "community", type: "update", id: aspen.id, icon: null });
    expect(store.community(aspen.id)?.icon).toBeNull();
    expect(onAspen).toHaveBeenCalledTimes(2);
    expect(onList).toHaveBeenCalledTimes(2);
    expect(onBirch).not.toHaveBeenCalled();
  });

  it("ignores updates for records it does not hold", () => {
    const store = bootstrapped();
    store.applyEvent({ serverEvent: "channel", type: "update", id: id(77), name: "ghost" });
    expect(store.channel(id(77))).toBeUndefined();
  });

  it("cascades a community delete to its channels, categories, members, and messages", () => {
    const store = bootstrapped();
    store.replaceWindow(general.id, [message(1)], { hasOlder: false, atLatest: true });
    const onMessages = vi.fn();
    store.subscribe(`messages:${general.id}`, onMessages);
    store.applyEvent({ serverEvent: "community", type: "delete", id: aspen.id });
    expect(store.communities()).toEqual([birch]);
    expect(store.channel(general.id)).toBeUndefined();
    expect(store.category(work.id)).toBeUndefined();
    expect(store.memberIds(aspen.id)).toEqual([]);
    expect(store.messages(general.id)).toBeUndefined();
    expect(store.message(message(1).id)).toBeUndefined();
    expect(onMessages).toHaveBeenCalledTimes(1);
  });

  it("moves a deleted category's channels to the top level", () => {
    const store = bootstrapped();
    store.applyEvent({ serverEvent: "category", type: "delete", id: work.id });
    expect(store.channel(dev.id)?.parentCategory).toBeNull();
  });

  it("tracks the caller's own memberships separately from the member sample", () => {
    const store = bootstrapped();
    const cedar: Community = { id: id(12), name: "Cedar", icon: null, owner: null };
    store.applyEvent({ serverEvent: "community", type: "create", ...cedar });
    expect(store.communities()).toEqual([aspen, birch]);
    store.applyEvent({
      serverEvent: "userCommunity",
      type: "create",
      community: cedar.id,
      user: me.id,
      sortIndex: 5,
      roles: [],
      nickname: null,
    });
    expect(store.communities()).toEqual([aspen, birch, cedar]);
    store.applyEvent({
      serverEvent: "userCommunity",
      type: "delete",
      community: aspen.id,
      user: me.id,
    });
    // Leaving takes the whole community away, its channels and member sample with it.
    expect(store.communities()).toEqual([birch, cedar]);
    expect(store.community(aspen.id)).toBeUndefined();
    expect(store.memberIds(aspen.id)).toEqual([]);
    expect(store.channels(aspen.id)).toEqual([]);
  });

  it("regroups member records when a member's status changes", () => {
    const store = bootstrapped();
    const onMembers = vi.fn();
    store.subscribe(`members:${aspen.id}`, onMembers);
    const before = store.members(aspen.id);
    expect(before.map((u) => u.name)).toEqual(["kate", "bob"]);
    store.applyStatuses([{ id: bob.id, onlineStatus: "online" }]);
    expect(onMembers).toHaveBeenCalledTimes(1);
    const after = store.members(aspen.id);
    expect(after).not.toBe(before);
    expect(after[1]?.onlineStatus).toBe("online");
    // A user who is not a member of Aspen does not touch its list.
    store.applyEvent({
      serverEvent: "user",
      type: "create",
      id: id(5),
      name: "eve",
      icon: null,
      onlineStatus: "online",
      bot: false,
      system: false,
      botPublic: false,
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
    });
    expect(onMembers).toHaveBeenCalledTimes(1);
  });

  it("carries the edited-at stamp of an update event", () => {
    const store = bootstrapped();
    store.replaceWindow(general.id, [message(1)], { hasOlder: false, atLatest: true });
    store.applyEvent({
      serverEvent: "message",
      type: "update",
      id: message(1).id,
      content: "changed",
      editedAt: "2026-09-25T12:30:00Z",
    });
    expect(store.message(message(1).id)).toMatchObject({
      content: "changed",
      editedAt: "2026-09-25T12:30:00Z",
    });
  });

  it("patches online status and link previews", () => {
    const store = bootstrapped();
    store.replaceWindow(general.id, [message(1)], { hasOlder: false, atLatest: true });
    store.applyStatuses([{ id: bob.id, onlineStatus: "online" }]);
    expect(store.user(bob.id)?.onlineStatus).toBe("online");
    expect(store.presenceCandidates()).toEqual(expect.arrayContaining([me.id, bob.id]));
    // Link previews arrive as an ordinary update once the server has fetched them.
    store.applyEvent({
      serverEvent: "message",
      type: "update",
      id: message(1).id,
      linkPreviews: [examplePreview],
    });
    expect(store.message(message(1).id)).toMatchObject({
      content: "message 1",
      linkPreviews: [examplePreview],
    });
  });

  it("collects reactions per message and emoji", () => {
    const store = bootstrapped();
    const target = message(1).id;
    store.replaceWindow(general.id, [message(1)], { hasOlder: false, atLatest: true });
    store.applyEvent({
      serverEvent: "react",
      type: "create",
      messageId: target,
      emoji: "😁",
      userId: me.id,
    });
    store.applyEvent({
      serverEvent: "react",
      type: "create",
      messageId: target,
      emoji: "😁",
      userId: bob.id,
    });
    const first = store.reactions(target);
    expect(first.get("😁")).toEqual({ count: 2, me: true, users: [me.id, bob.id] });
    store.applyEvent({
      serverEvent: "react",
      type: "delete",
      messageId: target,
      emoji: "😁",
      userId: me.id,
    });
    expect(store.reactions(target)).not.toBe(first);
    expect(store.reactions(target).get("😁")).toEqual({ count: 1, me: false, users: [bob.id] });
    store.applyEvent({
      serverEvent: "react",
      type: "delete",
      messageId: target,
      emoji: "😁",
      userId: bob.id,
    });
    expect(store.reactions(target).size).toBe(0);
  });
});

describe("RecordStore reaction summaries", () => {
  it("installs a read's summaries, clearing messages it brought none for", () => {
    const store = bootstrapped();
    const [a, b] = [id(1501), id(1502)];
    store.setReactions([a], [{ messageId: a, emoji: "🎉", count: 1, me: false, users: [bob.id] }]);
    store.setReactions(
      [a, b],
      [
        { messageId: b, emoji: "👍", count: 9, me: true, users: [bob.id, me.id] },
        { messageId: b, emoji: "🎉", count: 2, me: false, users: [bob.id] },
      ],
    );
    expect(store.reactions(a).size).toBe(0);
    expect(Array.from(store.reactions(b).keys())).toEqual(["👍", "🎉"]);
  });

  it("counts someone beyond the named few, and the caller's own reaction once", () => {
    const store = bootstrapped();
    const target = message(503).id;
    const others = [id(91), id(92), id(93), id(94)];
    store.replaceWindow(general.id, [message(503)], { hasOlder: false, atLatest: true });
    store.setReactions(
      [target],
      [{ messageId: target, emoji: "👍", count: 4, me: false, users: others }],
    );
    const react = (userId: string, type: "create" | "delete") => {
      store.applyEvent({ serverEvent: "react", type, messageId: target, emoji: "👍", userId });
    };
    react(bob.id, "create");
    expect(store.reactions(target).get("👍")).toEqual({ count: 5, me: false, users: others });
    react(me.id, "create");
    react(me.id, "create");
    expect(store.reactions(target).get("👍")?.count).toBe(6);
    expect(store.reactions(target).get("👍")?.me).toBe(true);
    react(bob.id, "delete");
    react(me.id, "delete");
    react(me.id, "delete");
    expect(store.reactions(target).get("👍")).toEqual({ count: 4, me: false, users: others });
  });
});

describe("RecordStore message windows", () => {
  it("keeps ids sorted and appends new messages only to a window at the latest", () => {
    const store = bootstrapped();
    store.replaceWindow(general.id, [message(3), message(1), message(2)], {
      hasOlder: true,
      atLatest: true,
    });
    expect(store.messages(general.id)?.ids).toEqual([message(1).id, message(2).id, message(3).id]);
    store.applyEvent({ serverEvent: "message", type: "create", ...message(5) });
    store.applyEvent({ serverEvent: "message", type: "create", ...message(4) });
    expect(store.messages(general.id)?.ids).toEqual([1, 2, 3, 4, 5].map((n) => message(n).id));

    store.replaceWindow(general.id, [message(1), message(2)], { hasOlder: false, atLatest: false });
    store.applyEvent({ serverEvent: "message", type: "create", ...message(6) });
    expect(store.messages(general.id)?.ids).toEqual([message(1).id, message(2).id]);
    expect(store.message(message(6).id)).toBeDefined();
  });

  it("does not duplicate a message that was cached before its create event arrived", () => {
    const store = bootstrapped();
    store.replaceWindow(general.id, [], { hasOlder: false, atLatest: true });
    store.addMessage(message(1));
    store.applyEvent({ serverEvent: "message", type: "create", ...message(1) });
    expect(store.messages(general.id)?.ids).toEqual([message(1).id]);
  });

  it("keeps the streamed copy when a create response arrives after its events", () => {
    const store = bootstrapped();
    store.replaceWindow(general.id, [], { hasOlder: false, atLatest: true });
    store.applyEvent({ serverEvent: "message", type: "create", ...message(1) });
    store.applyEvent({
      serverEvent: "message",
      type: "update",
      id: message(1).id,
      linkPreviews: [examplePreview],
    });
    store.addMessage(message(1));
    expect(store.message(message(1).id)?.linkPreviews).toEqual([examplePreview]);
    expect(store.messages(general.id)?.ids).toEqual([message(1).id]);
  });

  it("prepends older pages and removes deleted messages", () => {
    const store = bootstrapped();
    store.replaceWindow(general.id, [message(5), message(6)], { hasOlder: true, atLatest: true });
    store.prependWindow(general.id, [message(4), message(3)], false);
    expect(store.messages(general.id)).toEqual({
      ids: [3, 4, 5, 6].map((n) => message(n).id),
      hasOlder: false,
      atLatest: true,
    });
    store.applyEvent({ serverEvent: "message", type: "delete", id: message(4).id });
    expect(store.messages(general.id)?.ids).toEqual([3, 5, 6].map((n) => message(n).id));
    expect(store.message(message(4).id)).toBeUndefined();
  });

  it("ignores messages for channels without a loaded window", () => {
    const store = bootstrapped();
    store.applyEvent({ serverEvent: "message", type: "create", ...message(1, dev.id) });
    expect(store.messages(dev.id)).toBeUndefined();
    expect(store.message(message(1, dev.id).id)).toBeDefined();
  });
});

describe("RecordStore pins", () => {
  const pin = (messageId: string, sortIndex = 0) => ({
    messageId,
    sortIndex,
    timestamp: "2026-09-25T12:00:00Z",
  });

  it("places a pin of a held message, and reads every list again for one it does not hold", () => {
    const store = bootstrapped();
    store.replaceWindow(general.id, [message(1)], { hasOlder: true, atLatest: true });
    store.setPins(general.id, []);
    store.setPins(dev.id, []);
    const told = vi.fn();
    store.subscribe(`pins:${dev.id}`, told);
    store.applyEvent({ serverEvent: "pin", type: "create", ...pin(message(1).id) });
    expect(store.pins(general.id)).toEqual([pin(message(1).id)]);
    expect(told).not.toHaveBeenCalled();
    // An old message outside every window: it may be in either channel.
    store.applyEvent({ serverEvent: "pin", type: "create", ...pin(id(500), 1) });
    expect(store.pins(general.id)).toBeUndefined();
    expect(store.pins(dev.id)).toBeUndefined();
    expect(told).toHaveBeenCalledTimes(1);
  });
});

describe("RecordStore invites", () => {
  const invite = (
    code: string,
    community = aspen.id,
    createdAt = "2026-09-25T12:00:00Z",
  ): Invite => ({
    code,
    community,
    createdBy: me.id,
    createdAt,
    expiresAt: null,
  });

  it("lists a community's invites newest first and replaces them on reload", () => {
    const store = bootstrapped();
    store.replaceInvites(
      aspen.id,
      [invite("old", aspen.id, "2026-09-24T12:00:00Z"), invite("new")],
      null,
    );
    expect(store.invites(aspen.id).map((i) => i.code)).toEqual(["new", "old"]);
    store.replaceInvites(aspen.id, [invite("only")], null);
    expect(store.invites(aspen.id).map((i) => i.code)).toEqual(["only"]);
    expect(store.invite("old")).toBeUndefined();
  });

  it("orders by the instants named, however many fraction digits each is written with", () => {
    const store = bootstrapped();
    store.replaceInvites(
      aspen.id,
      [
        invite("whole", aspen.id, "2026-09-25T12:00:00Z"),
        invite("half", aspen.id, "2026-09-25T12:00:00.5Z"),
        invite("micro", aspen.id, "2026-09-25T12:00:00.250001Z"),
      ],
      null,
    );
    expect(store.invites(aspen.id).map((i) => i.code)).toEqual(["half", "micro", "whole"]);
  });

  it("adds later pages of a paged list and says when it is whole", () => {
    const store = bootstrapped();
    store.replaceInvites(aspen.id, [invite("new")], "after-new");
    expect(store.listComplete(`invites:${aspen.id}`)).toBe(false);
    store.appendInvites(aspen.id, [invite("old", aspen.id, "2026-09-24T12:00:00Z")], null);
    expect(store.invites(aspen.id).map((i) => i.code)).toEqual(["new", "old"]);
    expect(store.listComplete(`invites:${aspen.id}`)).toBe(true);
  });

  it("answers whether one person is server-muted from a read of them or a whole list", () => {
    const store = bootstrapped();
    expect(store.voiceMuted(aspen.id, "u1")).toBeUndefined();
    store.setVoiceMuted(aspen.id, "u1", false);
    expect(store.voiceMuted(aspen.id, "u1")).toBe(false);
    store.applyEvent({
      serverEvent: "voiceMute",
      type: "create",
      community: aspen.id,
      user: "u1",
      mutedBy: null,
      mutedAt: "2026-10-09T00:00:00Z",
    });
    expect(store.voiceMuted(aspen.id, "u1")).toBe(true);
    store.replaceVoiceMutes(aspen.id, [], "more");
    expect(store.voiceMuted(aspen.id, "u2")).toBeUndefined();
    store.replaceVoiceMutes(aspen.id, [], null);
    expect(store.voiceMuted(aspen.id, "u2")).toBe(false);
  });

  it("applies invite events for whatever community they name, since the server routes them", () => {
    const store = bootstrapped();
    store.applyEvent({ serverEvent: "invite", type: "create", ...invite("mine") });
    store.applyEvent({ serverEvent: "invite", type: "create", ...invite("theirs", id(99)) });
    expect(store.invite("mine")).toBeDefined();
    expect(store.invite("theirs")).toBeDefined();
    store.applyEvent({
      serverEvent: "invite",
      type: "update",
      code: "mine",
      expiresAt: "2027-01-01T00:00:00Z",
    });
    expect(store.invite("mine")?.expiresAt).toBe("2027-01-01T00:00:00Z");
    store.applyEvent({ serverEvent: "invite", type: "delete", code: "mine" });
    expect(store.invites(aspen.id)).toEqual([]);
  });

  it("drops a community's invites when the community is deleted", () => {
    const store = bootstrapped();
    store.upsertInvite(invite("x"));
    store.applyEvent({ serverEvent: "community", type: "delete", id: aspen.id });
    expect(store.invite("x")).toBeUndefined();
  });
});

describe("groupChannels", () => {
  it("files channels under their categories and the rest at the top level", () => {
    const orphan: Channel = { ...dev, id: id(22), parentCategory: id(31), name: "orphan" };
    const grouped = groupChannels([general, dev, orphan], [work]);
    expect(grouped.topLevel.map((c) => c.name)).toEqual(["general", "orphan"]);
    expect(grouped.byCategory.get(work.id)?.map((c) => c.name)).toEqual(["dev"]);
  });
});

function poll(n: number, anonymous = false): Poll {
  return {
    id: id(3000 + n),
    channelId: general.id,
    messageId: id(1000 + n),
    createdBy: me.id,
    createdAt: "2026-09-25T12:00:00Z",
    closesAt: "2026-09-25T13:00:00Z",
    closedAt: null,
    question: "Lunch?",
    options: [{ label: "Pizza", emoji: "🍕" }, { label: "Sushi" }],
    multipleChoice: false,
    allowWriteIns: true,
    writeIns: [],
    anonymous,
    results: anonymous
      ? [
          { count: 0, voters: null },
          { count: 0, voters: null },
        ]
      : [
          { count: 0, voters: [] },
          { count: 0, voters: [] },
        ],
  };
}

describe("RecordStore community order", () => {
  it("orders communities by the caller's membership index, then name", () => {
    const store = bootstrapped();
    expect(store.communities()).toEqual([aspen, birch]);
    store.applyEvent({
      serverEvent: "userCommunity",
      type: "update",
      community: aspen.id,
      user: me.id,
      sortIndex: 3,
    });
    expect(store.communities()).toEqual([birch, aspen]);
    // Another member's arrangement is theirs alone.
    store.applyEvent({
      serverEvent: "userCommunity",
      type: "update",
      community: birch.id,
      user: bob.id,
      sortIndex: 9,
    });
    expect(store.communities()).toEqual([birch, aspen]);
    const listener = vi.fn();
    store.subscribe("communities", listener);
    store.setCommunityOrder(birch.id, 4);
    expect(store.communities()).toEqual([aspen, birch]);
    expect(listener).toHaveBeenCalledTimes(1);
  });
});

describe("RecordStore window bounds", () => {
  const page = (from: number, count: number) =>
    Array.from({ length: count }, (_, i) => message(from + i));

  it("drops the newest messages when older ones push the window past its cap", () => {
    const store = bootstrapped();
    // Two halves of the window and a page more, which it cannot all hold.
    const half = WINDOW_MAX_MESSAGES / 2 + 10;
    store.replaceWindow(general.id, page(100 + half, half), { hasOlder: true, atLatest: true });
    store.prependWindow(general.id, page(100, half), true);
    const window = store.messages(general.id);
    const kept = 100 + WINDOW_MAX_MESSAGES - 1;
    expect(window?.ids).toHaveLength(WINDOW_MAX_MESSAGES);
    expect(window?.ids[0]).toBe(message(100).id);
    expect(window?.ids.at(-1)).toBe(message(kept).id);
    expect(window?.atLatest).toBe(false);
    expect(store.message(message(kept + 1).id)).toBeUndefined();
    expect(store.message(message(kept).id)).toBeDefined();
  });

  it("drops the oldest messages when newer ones push the window past its cap", () => {
    const store = bootstrapped();
    const half = WINDOW_MAX_MESSAGES / 2 + 10;
    store.replaceWindow(general.id, page(100, half), { hasOlder: false, atLatest: false });
    store.appendWindow(general.id, page(100 + half, half), true);
    const window = store.messages(general.id);
    const newest = 100 + 2 * half - 1;
    expect(window?.ids).toHaveLength(WINDOW_MAX_MESSAGES);
    expect(window?.ids[0]).toBe(message(newest - WINDOW_MAX_MESSAGES + 1).id);
    expect(window?.ids.at(-1)).toBe(message(newest).id);
    expect(window).toMatchObject({ hasOlder: true, atLatest: true });
    expect(store.message(message(100).id)).toBeUndefined();
  });

  it("lets a live window grow past the cap, dropping the oldest only once it is twice the cap", () => {
    const store = bootstrapped();
    store.replaceWindow(general.id, page(100, WINDOW_MAX_MESSAGES), {
      hasOlder: false,
      atLatest: true,
    });
    // A reader may be on the oldest of a full window: one arrival drops nothing.
    store.applyEvent({ serverEvent: "message", type: "create", ...message(900) });
    let window = store.messages(general.id);
    expect(window?.ids).toHaveLength(WINDOW_MAX_MESSAGES + 1);
    expect(window?.ids[0]).toBe(message(100).id);
    expect(window?.hasOlder).toBe(false);
    // Twice the cap, and the window is back to the cap, its oldest gone.
    for (let n = 901; n <= 900 + WINDOW_MAX_MESSAGES; n++) {
      store.applyEvent({ serverEvent: "message", type: "create", ...message(n) });
    }
    // Three hundred and one arrived; the newest three hundred stay.
    window = store.messages(general.id);
    expect(window?.ids).toHaveLength(WINDOW_MAX_MESSAGES);
    expect(window?.ids[0]).toBe(message(901).id);
    expect(window?.hasOlder).toBe(true);
    expect(store.message(message(100).id)).toBeUndefined();
  });
});

describe("RecordStore bounds on what nothing shows", () => {
  const arrive = (store: RecordStore, arrived: Message) => {
    store.applyEvent({ serverEvent: "message", type: "create", ...arrived });
  };
  /** Messages `from` up to `to` arriving in a channel that has no window. */
  const arriveInDev = (store: RecordStore, from: number, to: number) => {
    for (let n = from; n < to; n++) {
      arrive(store, message(n, dev.id, bob.id));
    }
  };
  const held = (store: RecordStore, n: number) => store.message(message(n).id) !== undefined;
  const react = (store: RecordStore, messageId: string) => {
    store.applyEvent({
      serverEvent: "react",
      type: "create",
      messageId,
      emoji: "👍",
      userId: bob.id,
    });
  };

  it("keeps the newest messages of channels with no window, and forgets the rest with their reactions", () => {
    const store = bootstrapped();
    arriveInDev(store, 0, 1);
    react(store, message(0).id);
    expect(store.reactions(message(0).id).size).toBe(1);
    arriveInDev(store, 1, LOOSE_MESSAGES_MAX + 10);
    expect(held(store, 9)).toBe(false);
    expect(held(store, 10)).toBe(true);
    expect(held(store, LOOSE_MESSAGES_MAX + 9)).toBe(true);
    expect(store.reactions(message(0).id).size).toBe(0);
    // A reaction to a message not held is counted nowhere.
    react(store, message(0).id);
    expect(store.reactions(message(0).id).size).toBe(0);
  });

  it("keeps a message something shows, and remembers one unread that tags the caller", () => {
    const store = bootstrapped();
    arrive(store, message(0, dev.id, bob.id));
    arrive(store, {
      ...message(1, dev.id, bob.id),
      mentions: { users: [me.id], roles: [], everyone: false },
    });
    const unsubscribe = store.subscribe(`message:${message(0).id}`, () => undefined);
    arriveInDev(store, 2, LOOSE_MESSAGES_MAX + 10);
    expect(held(store, 0)).toBe(true);
    expect(held(store, 2)).toBe(false);
    // The tag goes with the message but is remembered by id, for an edit or deletion of it.
    expect(held(store, 1)).toBe(false);
    expect(store.unreadTagIn(message(1).id)).toBe(dev.id);
    expect(store.unreadTagIn(message(2).id)).toBeUndefined();
    // Shown no longer, and read: the message goes when its turn comes again, the tag at once.
    unsubscribe();
    store.setLastRead(dev.id, message(LOOSE_MESSAGES_MAX + 9).id);
    expect(store.unreadTagIn(message(1).id)).toBeUndefined();
    arriveInDev(store, LOOSE_MESSAGES_MAX + 10, 2 * LOOSE_MESSAGES_MAX + 20);
    expect(held(store, 0)).toBe(false);
  });

  it("never forgets a message a window holds", () => {
    const store = bootstrapped();
    store.replaceWindow(general.id, [message(5000)], { hasOlder: false, atLatest: true });
    // It arrives again as a sideloaded record, as a link to it would bring it.
    store.ingest({ messages: [{ ...message(5000), card: null }] });
    arriveInDev(store, 0, LOOSE_MESSAGES_MAX + 10);
    expect(held(store, 5000)).toBe(true);
  });

  it("leaves a replaced window's messages to the same bound", () => {
    const store = bootstrapped();
    store.replaceWindow(general.id, [message(5000), message(5001)], {
      hasOlder: true,
      atLatest: false,
    });
    store.replaceWindow(general.id, [message(5001), message(6000)], {
      hasOlder: true,
      atLatest: true,
    });
    expect(held(store, 5000)).toBe(true);
    arriveInDev(store, 0, LOOSE_MESSAGES_MAX);
    expect(held(store, 5000)).toBe(false);
    expect(held(store, 5001)).toBe(true);
  });

  it("forgets a link with the message it found, so it is read again", () => {
    const store = bootstrapped();
    const linked = { ...message(0, dev.id, bob.id), card: null };
    store.ingest({
      messages: [linked],
      linkedMessages: [{ id: linked.id, state: "available", community: aspen.id }],
    });
    expect(store.linkedMessage(linked.id)?.state).toBe("available");
    arriveInDev(store, 1, LOOSE_MESSAGES_MAX + 1);
    expect(held(store, 0)).toBe(false);
    expect(store.linkedMessage(linked.id)).toBeUndefined();
  });

  describe("attachments", () => {
    const file = (n: number) => ({
      id: id(9000 + n),
      fileName: `file${String(n)}.txt`,
      mimeType: "text/plain",
      downloadUrl: `https://media.example/attachments/${String(n)}`,
      width: null,
      height: null,
      preview: null,
      description: null,
    });
    /** A message in a channel with no window naming `files`, with their records. */
    const arriveWith = (store: RecordStore, n: number, files: readonly number[]) => {
      store.ingest({ attachments: files.map(file) });
      arrive(store, { ...message(n, dev.id, bob.id), attachments: files.map((f) => file(f).id) });
    };
    const kept = (store: RecordStore, n: number) => store.attachment(file(n).id) !== undefined;

    it("forgets a message's attachments with it once it falls out of the store", () => {
      const store = bootstrapped();
      arriveWith(store, 0, [0, 1]);
      arriveWith(store, 1, [2]);
      let told = 0;
      store.onChange((topics) => {
        if (topics.includes(`attachment:${file(0).id}`)) {
          told += 1;
        }
      });
      arriveInDev(store, 2, LOOSE_MESSAGES_MAX + 1);
      expect(held(store, 0)).toBe(false);
      expect(held(store, 1)).toBe(true);
      expect(kept(store, 0)).toBe(false);
      expect(kept(store, 1)).toBe(false);
      expect(kept(store, 2)).toBe(true);
      expect(told).toBe(1);
    });

    it("keeps an attachment another held record names, or something shows", () => {
      const store = bootstrapped();
      // The uploader posted one file twice; the second message stays.
      arriveWith(store, 0, [0, 1, 2]);
      arriveInDev(store, 1, 10);
      arriveWith(store, 10, [0]);
      store.putHeldMessage({
        id: id(9500),
        channelId: dev.id,
        content: "again",
        attachments: [file(1).id],
        echoToParent: false,
        heldAt: "2026-10-05T12:00:00Z",
        waiting: "preview",
        kind: "message",
        replyTo: null,
        target: null,
      });
      const unsubscribe = store.subscribe(`attachment:${file(2).id}`, () => undefined);
      arriveInDev(store, 11, LOOSE_MESSAGES_MAX + 2);
      expect(held(store, 0)).toBe(false);
      expect(held(store, 10)).toBe(true);
      expect(kept(store, 0)).toBe(true);
      expect(kept(store, 1)).toBe(true);
      expect(kept(store, 2)).toBe(true);
      // Shown no longer: it goes with the next message let go of that names it.
      unsubscribe();
      store.applyEvent({ serverEvent: "message", type: "delete", id: message(10).id });
      expect(kept(store, 0)).toBe(false);
    });

    it("forgets a deleted message's attachments, and a bootstrap's dropped messages'", () => {
      const store = bootstrapped();
      arriveWith(store, 0, [0]);
      arriveWith(store, 1, [1]);
      store.applyEvent({ serverEvent: "message", type: "delete", id: message(0).id });
      expect(kept(store, 0)).toBe(false);
      expect(kept(store, 1)).toBe(true);
      store.setBootstrap(me, [aspen, birch], { channels: [general, dev], users: [me, bob] });
      expect(held(store, 1)).toBe(false);
      expect(kept(store, 1)).toBe(false);
    });
  });

  it("forgets on sign-out what the account was told", () => {
    const store = bootstrapped();
    store.markMissing("user", id(4242));
    store.ingest({
      linkedMessages: [{ id: message(0).id, state: "deleted", community: null }],
    });
    store.noteMana(dev.id, {
      level: 0,
      max: 100,
      recharge: 1,
      at: Date.now(),
      serverAt: 1,
      queued: false,
    });
    store.setOpenReports(3);
    arrive(store, message(0, dev.id, bob.id));
    store.noteTyping(dev.id, bob.id, Date.now() + 60_000);
    expect(store.missing("user", id(4242))).toBe(true);
    expect(store.linkedMessage(message(0).id)).toBeDefined();
    expect(store.typers(dev.id)).toEqual([bob.id]);
    expect(store.mana(dev.id)).toBeDefined();
    expect(store.openReports).toBe(3);
    expect(store.arrivedAt(message(0).id)).toBeDefined();
    store.clear();
    expect(store.missing("user", id(4242))).toBe(false);
    expect(store.linkedMessage(message(0).id)).toBeUndefined();
    expect(store.typers(dev.id)).toEqual([]);
    expect(store.mana(dev.id)).toBeUndefined();
    expect(store.openReports).toBeUndefined();
    expect(store.arrivedAt(message(0).id)).toBeUndefined();
  });

  it("removes a removed channel's messages that no window holds", () => {
    const store = bootstrapped();
    arriveInDev(store, 0, 3);
    store.applyEvent({ serverEvent: "channel", type: "delete", id: dev.id });
    expect(held(store, 0)).toBe(false);
    expect(held(store, 2)).toBe(false);
  });

  it("keeps the windows shown most recently, and any that is being shown", () => {
    const store = bootstrapped();
    const channel = (n: number) => id(7000 + n);
    const open = (n: number) => {
      store.replaceWindow(channel(n), [message(8000 + n, channel(n))], {
        hasOlder: false,
        atLatest: true,
      });
    };
    open(0);
    open(1);
    // The first is on screen throughout; the second is looked at again later.
    store.subscribe(`messages:${channel(0)}`, () => undefined);
    for (let n = 2; n < KEPT_WINDOWS_MAX; n++) {
      open(n);
    }
    store.subscribe(`messages:${channel(1)}`, () => undefined)();
    open(KEPT_WINDOWS_MAX);
    // One too many: the one shown longest ago goes, which is neither of those.
    expect(store.messages(channel(0))).toBeDefined();
    expect(store.messages(channel(1))).toBeDefined();
    expect(store.messages(channel(2))).toBeUndefined();
    expect(store.messages(channel(3))).toBeDefined();
    expect(store.heldWindows()).toHaveLength(KEPT_WINDOWS_MAX);
    // What it held is kept as any message outside a window is, and it no longer follows.
    expect(held(store, 8002)).toBe(true);
    arrive(store, message(9000, channel(2), bob.id));
    expect(store.messages(channel(2))).toBeUndefined();
  });
});

describe("RecordStore read states", () => {
  const at = (n: number) => id(1000 + n);
  const readOf = (store: RecordStore) => store.readState(general.id);

  it("says a channel is unread while someone else's message is after the position", () => {
    const store = bootstrapped();
    store.ingest({
      readStates: [
        { channel: general.id, lastRead: at(100), lastMessage: at(101), mentions: 0 },
        { channel: dev.id, lastRead: at(100), lastMessage: at(90), mentions: 0 },
      ],
    });
    expect(store.unread(general.id)).toBe(true);
    expect(store.unread(dev.id)).toBe(false);
    expect(Array.from(store.unreadPlaces())).toEqual([aspen.id]);
    store.setLastRead(general.id, at(101));
    expect(store.unread(general.id)).toBe(false);
    expect(store.unreadPlaces().size).toBe(0);
  });

  it("follows messages as they arrive: someone else's is new, the caller's own is read", () => {
    const store = bootstrapped();
    store.ingest({
      readStates: [{ channel: general.id, lastRead: at(100), lastMessage: null, mentions: 0 }],
    });
    store.applyEvent({
      serverEvent: "message",
      type: "create",
      ...message(110, general.id, bob.id),
    });
    expect(readOf(store)).toEqual({
      channel: general.id,
      lastRead: at(100),
      lastMessage: at(110),
      mentions: 0,
    });
    expect(store.unread(general.id)).toBe(true);
    store.applyEvent({
      serverEvent: "message",
      type: "create",
      ...message(111, general.id, me.id),
    });
    expect(readOf(store)?.lastRead).toBe(at(111));
    expect(store.unread(general.id)).toBe(false);
    // A channel with no read state yet is unread from its start.
    store.applyEvent({ serverEvent: "message", type: "create", ...message(112, dev.id, bob.id) });
    expect(store.readState(dev.id)).toEqual({
      channel: dev.id,
      lastRead: "",
      lastMessage: at(112),
      mentions: 0,
    });
    expect(store.unread(dev.id)).toBe(true);
  });

  it("moves forward when another device reads, never back", () => {
    const store = bootstrapped();
    store.ingest({
      readStates: [{ channel: general.id, lastRead: at(100), lastMessage: at(105), mentions: 0 }],
    });
    store.applyEvent({ serverEvent: "channelRead", channel: general.id, lastRead: at(99) });
    expect(readOf(store)?.lastRead).toBe(at(100));
    store.applyEvent({ serverEvent: "channelRead", channel: general.id, lastRead: at(105) });
    expect(readOf(store)?.lastRead).toBe(at(105));
    expect(store.channelsLastMessaged(at(105))).toEqual([general.id]);
  });

  it("moves back when marked unread, and holds the channel unread until posted in", () => {
    const store = bootstrapped();
    store.ingest({
      readStates: [{ channel: general.id, lastRead: at(105), lastMessage: null, mentions: 0 }],
    });
    expect(store.unreadHeld(general.id)).toBe(false);
    store.applyEvent({
      serverEvent: "channelMarkedUnread",
      channel: general.id,
      lastRead: at(101),
      lastMessage: at(104),
      mentions: 2,
    });
    expect(readOf(store)).toEqual({
      channel: general.id,
      lastRead: at(101),
      lastMessage: at(104),
      mentions: 2,
    });
    expect(store.unread(general.id)).toBe(true);
    expect(store.unreadHeld(general.id)).toBe(true);
    // Reading elsewhere still moves it on, and the hold stays until opened or posted in.
    store.applyEvent({ serverEvent: "channelRead", channel: general.id, lastRead: at(102) });
    expect(readOf(store)?.lastRead).toBe(at(102));
    expect(store.unreadHeld(general.id)).toBe(true);
    store.applyEvent({
      serverEvent: "message",
      type: "create",
      ...message(106, general.id, me.id),
    });
    expect(store.unreadHeld(general.id)).toBe(false);
    expect(store.unread(general.id)).toBe(false);
    store.markUnread({ channel: general.id, lastRead: at(103), lastMessage: at(106), mentions: 0 });
    expect(store.unreadHeld(general.id)).toBe(true);
    store.releaseUnreadHold(general.id);
    expect(store.unreadHeld(general.id)).toBe(false);
    expect(readOf(store)?.lastRead).toBe(at(103));
  });

  it("keeps no read state for threads, nor for a channel once it is gone", () => {
    const store = bootstrapped();
    const thread: Channel = {
      ...general,
      id: id(29),
      ty: "thread",
      parentChannel: general.id,
      starterMessage: at(100),
    };
    store.ingest({
      channels: [thread],
      readStates: [{ channel: general.id, lastRead: at(100), lastMessage: at(101), mentions: 0 }],
    });
    store.applyEvent({
      serverEvent: "message",
      type: "create",
      ...message(120, thread.id, bob.id),
    });
    expect(store.readState(thread.id)).toBeUndefined();
    store.applyEvent({ serverEvent: "channel", type: "delete", id: general.id });
    expect(store.readState(general.id)).toBeUndefined();
    expect(store.unreadPlaces().size).toBe(0);
  });
});

describe("RecordStore mutes", () => {
  const unreadGeneral = {
    channel: general.id,
    lastRead: id(1100),
    lastMessage: id(1101),
    mentions: 0,
  };

  it("keeps a muted channel's unread out of its community's mark", () => {
    const store = bootstrapped();
    store.ingest({ readStates: [unreadGeneral] });
    expect(Array.from(store.unreadPlaces())).toEqual([aspen.id]);
    store.applyEvent({
      serverEvent: "channelMuteChanged",
      channel: general.id,
      muted: true,
      until: null,
    });
    expect(store.mute(general.id)).toEqual({ until: null, category: null });
    expect(store.unreadPlaces().size).toBe(0);
    // Still unread underneath, for when the mute ends.
    expect(store.unread(general.id)).toBe(true);
    store.applyEvent({
      serverEvent: "channelMuteChanged",
      channel: general.id,
      muted: null,
      until: null,
    });
    expect(store.mute(general.id)).toBeUndefined();
    expect(Array.from(store.unreadPlaces())).toEqual([aspen.id]);
  });

  it("ends timed mutes when their time is up, and names the next to end", () => {
    const store = bootstrapped();
    store.ingest({
      channelMutes: [
        { channel: general.id, until: "2026-09-28T12:00:00Z", muted: true },
        { channel: dev.id, until: "2026-09-28T13:00:00Z", muted: true },
      ],
    });
    expect(store.nextMuteEnd()).toBe(Date.parse("2026-09-28T12:00:00Z"));
    store.expireMutes(Date.parse("2026-09-28T12:00:00Z"));
    expect(store.mute(general.id)).toBeUndefined();
    expect(store.mute(dev.id)).toBeDefined();
    expect(store.nextMuteEnd()).toBe(Date.parse("2026-09-28T13:00:00Z"));
  });

  it("mutes a category's channels, but not one kept unmuted or with its own mute", () => {
    const store = bootstrapped();
    store.ingest({ categoryMutes: [{ category: work.id, until: "2026-09-28T12:00:00Z" }] });
    expect(store.mute(dev.id)).toEqual({ until: "2026-09-28T12:00:00Z", category: work.id });
    expect(store.mute(general.id)).toBeUndefined();
    store.applyEvent({
      serverEvent: "channelMuteChanged",
      channel: dev.id,
      muted: false,
      until: null,
    });
    expect(store.mute(dev.id)).toBeUndefined();
    expect(store.ownMute(dev.id)?.muted).toBe(false);
    store.applyEvent({
      serverEvent: "channelMuteChanged",
      channel: dev.id,
      muted: true,
      until: "2026-09-28T13:00:00Z",
    });
    expect(store.mute(dev.id)).toEqual({ until: "2026-09-28T13:00:00Z", category: null });
    store.applyEvent({
      serverEvent: "channelMuteChanged",
      channel: dev.id,
      muted: null,
      until: null,
    });
    expect(store.mute(dev.id)?.category).toBe(work.id);
    store.expireMutes(Date.parse("2026-09-28T12:00:00Z"));
    expect(store.mute(dev.id)).toBeUndefined();
  });

  it("gives a channel moved into a muted category that category's mute", () => {
    const store = bootstrapped();
    store.applyEvent({
      serverEvent: "categoryMuteChanged",
      category: work.id,
      muted: true,
      until: null,
    });
    expect(store.mute(general.id)).toBeUndefined();
    store.applyEvent({
      serverEvent: "channel",
      type: "update",
      id: general.id,
      parentCategory: work.id,
    });
    expect(store.mute(general.id)).toEqual({ until: null, category: work.id });
  });

  it("replaces every mute with what a bootstrap read", () => {
    const store = bootstrapped();
    store.ingest({ channelMutes: [{ channel: general.id, until: null, muted: true }] });
    store.replaceMutes([{ channel: dev.id, until: null, muted: true }], []);
    expect(store.mute(general.id)).toBeUndefined();
    expect(store.mute(dev.id)).toEqual({ until: null, category: null });
  });
});

describe("RecordStore chosen presence", () => {
  it("follows the caller's devices and shows their own status by it at once", () => {
    const store = bootstrapped();
    expect(store.chosenPresence()).toBeNull();
    expect(store.doNotDisturb()).toBe(false);
    store.applyEvent({
      serverEvent: "presenceOverrideChanged",
      presenceOverride: "doNotDisturb",
      until: "2026-10-09T12:00:00Z",
    });
    expect(store.chosenPresence()).toEqual({
      presenceOverride: "doNotDisturb",
      until: "2026-10-09T12:00:00Z",
    });
    expect(store.doNotDisturb()).toBe(true);
    expect(store.me()?.onlineStatus).toBe("doNotDisturb");
    store.applyEvent({
      serverEvent: "presenceOverrideChanged",
      presenceOverride: "invisible",
      until: null,
    });
    expect(store.chosenPresence()).toEqual({ presenceOverride: "invisible", until: null });
    expect(store.doNotDisturb()).toBe(false);
    expect(store.me()?.onlineStatus).toBe("invisible");
    store.applyEvent({
      serverEvent: "presenceOverrideChanged",
      presenceOverride: null,
      until: null,
    });
    expect(store.chosenPresence()).toBeNull();
    expect(store.me()?.onlineStatus).toBe("online");
  });

  it("ends a timed override when its time is up, and only then", () => {
    const store = bootstrapped();
    store.setChosenPresence({ presenceOverride: "away", until: "2026-10-09T12:00:00Z" });
    expect(store.chosenPresenceEnd()).toBe(Date.parse("2026-10-09T12:00:00Z"));
    store.expireChosenPresence(Date.parse("2026-10-09T11:59:59Z"));
    expect(store.chosenPresence()?.presenceOverride).toBe("away");
    store.expireChosenPresence(Date.parse("2026-10-09T12:00:00Z"));
    expect(store.chosenPresence()).toBeNull();
    expect(store.chosenPresenceEnd()).toBeNull();
  });

  it("watches the caller, those in calls, and the communities on screen first, up to a limit", () => {
    const store = bootstrapped();
    expect(store.presenceWatchList([], 10)).toEqual([me.id, bob.id]);
    expect(store.presenceWatchList([birch.id], 10)[0]).toBe(me.id);
    expect(store.presenceWatchList([], 1)).toEqual([me.id]);
  });

  it("tells whoever follows every change of the topics it touched", () => {
    const store = bootstrapped();
    const seen: (readonly string[])[] = [];
    const stop = store.onChange((topics) => seen.push(topics));
    store.applyStatuses([{ id: bob.id, onlineStatus: "away" }]);
    expect(seen.at(-1)).toContain(`user:${bob.id}`);
    stop();
    store.applyStatuses([{ id: bob.id, onlineStatus: "online" }]);
    expect(seen).toHaveLength(1);
  });

  it("asks for the caller's own presence with everyone else's", () => {
    const store = new RecordStore();
    store.setBootstrap(me, [], {});
    expect(store.presenceCandidates()).toEqual([me.id]);
  });
});

describe("RecordStore collapsed categories", () => {
  it("follows the caller's devices and replaces what a bootstrap read", () => {
    const store = bootstrapped();
    store.ingest({ categoryCollapses: [{ category: work.id }] });
    expect(store.collapsed(work.id)).toBe(true);
    store.applyEvent({
      serverEvent: "categoryCollapseChanged",
      categories: [work.id],
      collapsed: false,
    });
    expect(store.collapsed(work.id)).toBe(false);
    store.applyEvent({
      serverEvent: "categoryCollapseChanged",
      categories: [work.id],
      collapsed: true,
    });
    store.replaceCollapsed([]);
    expect(store.collapsed(work.id)).toBe(false);
  });

  it("keeps an unread channel in view under a collapsed category, unless it is muted", () => {
    const store = bootstrapped();
    store.ingest({
      readStates: [{ channel: dev.id, lastRead: id(1100), lastMessage: id(1101), mentions: 0 }],
    });
    expect(store.shownWhenCollapsed(dev.id)).toBe(true);
    expect(store.shownWhenCollapsed(general.id)).toBe(false);
    store.applyEvent({
      serverEvent: "channelMuteChanged",
      channel: dev.id,
      muted: true,
      until: null,
    });
    expect(store.shownWhenCollapsed(dev.id)).toBe(false);
  });
});

describe("RecordStore poll write-ins", () => {
  it("holds the caller's own write-ins and follows the answers others add and remove", () => {
    const store = bootstrapped();
    const lunch = poll(1, true);
    store.ingest({
      polls: [lunch],
      pollVotes: [{ poll: lunch.id, option: 2 }],
      ownWriteIns: [{ poll: lunch.id, option: 2 }],
    });
    expect(Array.from(store.myWriteIns(lunch.id))).toEqual([2]);
    store.applyEvent({
      serverEvent: "poll",
      type: "update",
      id: lunch.id,
      writeIns: [{ label: "Tacos", writtenBy: null }, null, { label: "Curry", writtenBy: null }],
      results: [
        { count: 0, voters: null },
        { count: 0, voters: null },
        { count: 1, voters: null },
        { count: 0, voters: null },
        { count: 1, voters: null },
      ],
    });
    expect(store.poll(lunch.id)?.writeIns).toEqual([
      { label: "Tacos", writtenBy: null },
      null,
      { label: "Curry", writtenBy: null },
    ]);
    // Someone else removed the caller's answer: it, and their vote for it, are gone.
    store.applyEvent({
      serverEvent: "poll",
      type: "update",
      id: lunch.id,
      writeIns: [null, null, { label: "Curry", writtenBy: null }],
      results: [
        { count: 0, voters: null },
        { count: 0, voters: null },
        { count: 0, voters: null },
        { count: 0, voters: null },
        { count: 1, voters: null },
      ],
    });
    expect(Array.from(store.myWriteIns(lunch.id))).toEqual([]);
    expect(Array.from(store.myVotes(lunch.id))).toEqual([]);
    // A later read says the caller has none on the poll.
    store.setMyWriteIn(lunch.id, 4, true);
    store.ingest({ polls: [lunch], pollVotes: [], ownWriteIns: [] });
    expect(Array.from(store.myWriteIns(lunch.id))).toEqual([]);
  });
});

describe("RecordStore polls", () => {
  it("ingests polls with the caller's votes and follows tally events", () => {
    const store = bootstrapped();
    const lunch = poll(1, true);
    store.ingest({ polls: [lunch], pollVotes: [{ poll: lunch.id, option: 1 }] });
    expect(store.poll(lunch.id)).toEqual(lunch);
    expect(Array.from(store.myVotes(lunch.id))).toEqual([1]);

    const listener = vi.fn();
    store.subscribe(`poll:${lunch.id}`, listener);
    store.applyEvent({
      serverEvent: "poll",
      type: "update",
      id: lunch.id,
      results: [
        { count: 0, voters: null },
        { count: 1, voters: null },
      ],
    });
    expect(store.poll(lunch.id)?.results[1]?.count).toBe(1);
    expect(store.poll(lunch.id)?.closedAt).toBeNull();
    expect(listener).toHaveBeenCalledTimes(1);

    store.applyEvent({
      serverEvent: "poll",
      type: "update",
      id: lunch.id,
      closedAt: "2026-09-25T13:00:00Z",
    });
    expect(store.poll(lunch.id)?.closedAt).toBe("2026-09-25T13:00:00Z");
  });

  it("tracks the caller's own votes, one at a time on a single-choice poll", () => {
    const store = bootstrapped();
    const lunch = poll(2);
    store.addPoll(lunch);
    expect(store.myVotes(lunch.id).size).toBe(0);
    store.setMyVote(lunch.id, 0, true);
    store.setMyVote(lunch.id, 1, true);
    expect(Array.from(store.myVotes(lunch.id))).toEqual([1]);
    store.setMyVote(lunch.id, 1, false);
    expect(store.myVotes(lunch.id).size).toBe(0);

    const many = { ...poll(3), multipleChoice: true };
    store.addPoll(many);
    store.setMyVote(many.id, 0, true);
    store.setMyVote(many.id, 1, true);
    expect(Array.from(store.myVotes(many.id))).toEqual([0, 1]);
  });

  it("follows the caller's votes and write-ins from their other devices", () => {
    const store = bootstrapped();
    const lunch = poll(5, true);
    store.addPoll(lunch);
    const listener = vi.fn();
    store.subscribe(`poll:${lunch.id}`, listener);
    // Another device voted for Sushi.
    store.applyEvent({
      serverEvent: "pollVotesChanged",
      poll: lunch.id,
      options: [1],
      writeIns: [],
    });
    expect(Array.from(store.myVotes(lunch.id))).toEqual([1]);
    expect(listener).toHaveBeenCalledTimes(1);
    // Then moved the vote on this single-choice poll to a write-in of its own.
    store.applyEvent({
      serverEvent: "pollVotesChanged",
      poll: lunch.id,
      options: [2],
      writeIns: [2],
    });
    expect(Array.from(store.myVotes(lunch.id))).toEqual([2]);
    expect(Array.from(store.myWriteIns(lunch.id))).toEqual([2]);
    // The device that voted recorded its own write first and applies the event over it.
    const many = { ...poll(6), multipleChoice: true };
    store.addPoll(many);
    store.setMyVote(many.id, 1, true);
    store.setMyVote(many.id, 0, true);
    store.applyEvent({
      serverEvent: "pollVotesChanged",
      poll: many.id,
      options: [1, 0],
      writeIns: [],
    });
    expect(Array.from(store.myVotes(many.id))).toEqual([0, 1]);
  });

  it("keeps a streamed poll over the create response, and drops it with its message", () => {
    const store = bootstrapped();
    const lunch = poll(4);
    const voted = {
      ...lunch,
      results: [
        { count: 1, voters: [bob.id] },
        { count: 0, voters: [] },
      ],
    };
    store.applyEvent({ serverEvent: "poll", type: "create", ...voted });
    store.addPoll(lunch);
    expect(store.poll(lunch.id)).toEqual(voted);

    store.replaceWindow(general.id, [{ ...message(4), kind: "poll", poll: lunch.id }], {
      hasOlder: false,
      atLatest: true,
    });
    store.applyEvent({ serverEvent: "message", type: "delete", id: id(1004) });
    expect(store.poll(lunch.id)).toBeUndefined();
  });
});

describe("RecordStore voice", () => {
  const session = {
    id: id(9000),
    channel: general.id,
    voiceServer: id(9500),
    createdAt: "2026-09-26T00:00:00Z",
  };
  const participant = (user: string, joinedAt: string) => ({
    session: session.id,
    user,
    channel: general.id,
    joinedAt,
    muted: false,
    deafened: false,
    sharingScreen: false,
  });

  it("follows a call from sideload through join, speaking, mute, leave, and end", () => {
    let now = 1_000;
    const store = new RecordStore({ now: () => now });
    store.setBootstrap(me, [aspen], {
      channels: [general],
      categories: [],
      users: [me],
      userCommunities: [
        { community: aspen.id, user: me.id, sortIndex: 0, roles: [], nickname: null },
      ],
      voiceSessions: [session],
      voiceParticipants: [participant(me.id, "2026-09-26T00:00:01Z")],
    });
    expect(store.channelVoice(general.id).session).toEqual(session);
    expect(store.channelVoice(general.id).participants.map((p) => p.user)).toEqual([me.id]);
    const listener = vi.fn();
    store.subscribe(`voice:${general.id}`, listener);
    store.applyEvent({
      serverEvent: "voiceParticipant",
      type: "create",
      ...participant(bob.id, "2026-09-26T00:00:02Z"),
    });
    expect(store.channelVoice(general.id).participants.map((p) => p.user)).toEqual([me.id, bob.id]);
    now = 5_000;
    store.applyEvent({
      serverEvent: "voiceSpeaking",
      channel: general.id,
      user: bob.id,
      speaking: true,
    });
    const speaking = store.channelVoice(general.id).participants.find((p) => p.user === bob.id);
    expect(speaking).toMatchObject({ speaking: true, lastSpokeAt: 5_000 });
    store.applyEvent({
      serverEvent: "voiceSpeaking",
      channel: general.id,
      user: bob.id,
      speaking: false,
    });
    expect(
      store.channelVoice(general.id).participants.find((p) => p.user === bob.id),
    ).toMatchObject({ speaking: false, lastSpokeAt: 5_000 });
    store.applyEvent({
      serverEvent: "voiceParticipant",
      type: "update",
      session: session.id,
      user: me.id,
      muted: true,
    });
    expect(store.channelVoice(general.id).participants[0]).toMatchObject({
      muted: true,
      sharingScreen: false,
    });
    store.applyEvent({
      serverEvent: "voiceParticipant",
      type: "update",
      session: session.id,
      user: me.id,
      sharingScreen: true,
    });
    expect(store.channelVoice(general.id).participants[0]).toMatchObject({
      muted: true,
      sharingScreen: true,
    });
    // A record without `held`, from a deployment that predates holds, is not held; a hold
    // comes and goes leaving the rest as it was.
    expect(store.channelVoice(general.id).participants[0]?.held).toBe(false);
    for (const held of [true, false]) {
      store.applyEvent({
        serverEvent: "voiceParticipant",
        type: "update",
        session: session.id,
        user: me.id,
        held,
      });
      expect(store.channelVoice(general.id).participants[0]).toMatchObject({
        muted: true,
        sharingScreen: true,
        held,
      });
    }
    store.applyEvent({
      serverEvent: "voiceParticipant",
      type: "delete",
      session: session.id,
      user: bob.id,
    });
    expect(store.channelVoice(general.id).participants).toHaveLength(1);
    store.applyEvent({
      serverEvent: "voiceSessionEnded",
      id: session.id,
      channel: general.id,
      reason: "empty",
    });
    store.applyEvent({ serverEvent: "voiceSession", type: "delete", id: session.id });
    expect(store.channelVoice(general.id)).toEqual({ session: null, participants: [], rings: [] });
    expect(listener).toHaveBeenCalled();
  });

  it("keeps who a call rings until they join or decline, or the call ends", () => {
    const store = new RecordStore();
    store.setBootstrap(me, [aspen], {
      channels: [general],
      categories: [],
      users: [me],
      userCommunities: [
        { community: aspen.id, user: me.id, sortIndex: 0, roles: [], nickname: null },
      ],
      voiceSessions: [session],
      voiceParticipants: [],
    });
    const other = id(42);
    const ring = (user: string) => ({
      session: session.id,
      user,
      channel: general.id,
      caller: other,
      until: "2026-09-26T00:00:15Z",
    });
    const rings = vi.fn();
    store.subscribe("rings", rings);
    store.applyEvent({ serverEvent: "voiceRing", type: "create", ...ring(me.id) });
    store.applyEvent({ serverEvent: "voiceRing", type: "create", ...ring(id(43)) });
    expect(store.myRings()).toEqual([ring(me.id)]);
    expect(store.channelVoice(general.id).rings).toHaveLength(2);
    expect(rings).toHaveBeenCalled();
    store.applyEvent({
      serverEvent: "voiceRing",
      type: "delete",
      session: session.id,
      user: me.id,
    });
    expect(store.myRings()).toEqual([]);
    expect(store.channelVoice(general.id).rings).toEqual([ring(id(43))]);
    // The call's end ends every ring of it.
    store.applyEvent({ serverEvent: "voiceSession", type: "delete", id: session.id });
    expect(store.channelVoice(general.id).rings).toEqual([]);
  });

  it("drops a call with its channel", () => {
    const store = bootstrapped();
    store.applyEvent({ serverEvent: "voiceSession", type: "create", ...session });
    store.applyEvent({ serverEvent: "channel", type: "delete", id: general.id });
    expect(store.channelVoice(general.id).session).toBeNull();
  });
});

describe("RecordStore threads and DMs", () => {
  const thread: Channel = {
    id: id(40),
    community: aspen.id,
    parentCategory: null,
    name: "",
    sortIndex: 0,
    ty: "thread",
    parentChannel: general.id,
    starterMessage: id(1001),
    replyCount: 1,
    lastReplyAt: "2026-09-25T12:00:00Z",
    recipients: [],
    pluginType: null,
  };
  const dm = (n: number, recipients: string[], ty: "dm" | "groupDm" = "dm"): Channel => ({
    id: id(n),
    community: null,
    parentCategory: null,
    name: "",
    sortIndex: 0,
    ty,
    replyCount: 0,
    recipients,
    lastReplyAt: null,
    parentChannel: null,
    pluginType: null,
    starterMessage: null,
  });

  it("leaves only reading in a one-to-one DM with someone the caller blocked", () => {
    const store = bootstrapped();
    const withBob = dm(700, [me.id, bob.id]);
    const group = dm(701, [me.id, bob.id, id(3)], "groupDm");
    store.ingest({ channels: [withBob, group] });
    expect(store.channelAccess(withBob.id).has("sendMessages")).toBe(true);
    store.setBlocked(bob.id, true);
    expect(store.blockedDmPeer(withBob.id)).toBe(bob.id);
    expect(Array.from(store.channelAccess(withBob.id))).toEqual(["viewChannel"]);
    // A group stays open to both.
    expect(store.blockedDmPeer(group.id)).toBeNull();
    expect(store.channelAccess(group.id).has("sendMessages")).toBe(true);
    store.setBlocked(bob.id, false);
    expect(store.channelAccess(withBob.id).has("sendMessages")).toBe(true);
  });

  it("leaves only reading in the system account's DM, once its record says what it is", () => {
    const store = bootstrapped();
    const system: User = { ...bob, id: id(9), name: "system", system: true };
    const notices = dm(702, [me.id, system.id]);
    store.ingest({ channels: [notices] });
    // Until the record arrives it is a DM like any other.
    expect(store.channelAccess(notices.id).has("sendMessages")).toBe(true);
    store.ingest({ users: [system] });
    expect(store.systemDmPeer(notices.id)).toBe(system.id);
    expect(Array.from(store.channelAccess(notices.id))).toEqual(["viewChannel"]);
  });

  it("keeps threads out of their community's channel list while holding them as channels", () => {
    const store = bootstrapped();
    store.ingest({ channels: [thread] });
    expect(store.channels(aspen.id).map((c) => c.id)).toEqual([general.id, dev.id]);
    expect(store.channel(thread.id)?.replyCount).toBe(1);
    store.applyEvent({
      serverEvent: "channel",
      type: "update",
      id: thread.id,
      replyCount: 2,
      lastReplyAt: "2026-09-25T13:00:00Z",
    });
    expect(store.channel(thread.id)?.replyCount).toBe(2);
  });

  it("holds the replies echoes show, which no window of the channel includes", () => {
    const store = bootstrapped();
    // A read's record, whose card (none here) is typed by the OpenAPI document.
    const reply = { ...message(7, thread.id), content: "a reply", card: null };
    store.ingest({ messages: [reply] });
    expect(store.message(reply.id)?.content).toBe("a reply");
    expect(store.messages(general.id)).toBeUndefined();
  });

  it("dates a listed DM by its read state until messages arrive in it", () => {
    const store = bootstrapped();
    const talked = dm(61, [me.id, id(3)]);
    store.ingest({
      channels: [talked],
      readStates: [{ channel: talked.id, lastRead: id(900), lastMessage: id(800), mentions: 0 }],
    });
    // The caller's own post moved where they read to, past the newest message by anyone else.
    expect(store.dmActivity(talked.id)).toBe(id(900));
  });

  it("lists DMs in the server's order until activity moves one up", () => {
    const store = bootstrapped();
    const older = dm(50, [me.id, bob.id]);
    const newer = dm(51, [me.id, bob.id, id(3)], "groupDm");
    store.setDms([newer, older], null);
    expect(store.dms().map((c) => c.id)).toEqual([newer.id, older.id]);
    expect(store.channels(aspen.id).some((c) => c.id === older.id)).toBe(false);
    store.applyEvent({ serverEvent: "message", type: "create", ...message(9, older.id, bob.id) });
    expect(store.dms().map((c) => c.id)).toEqual([older.id, newer.id]);
    // A DM made after the listing is newer than anything in it.
    const fresh = dm(2000, [me.id, id(3)]);
    store.applyEvent({ serverEvent: "channel", type: "create", ...fresh });
    expect(store.dms()[0]?.id).toBe(fresh.id);
  });

  it("orders DMs by activity the same on a device whose language sorts ids' letters apart", () => {
    // Danish sorts `aa` as one letter after `z`, and ids spell it.
    const danish = new Intl.Collator("da");
    expect(danish.compare(id(0xaa), id(0xab))).toBeGreaterThan(0);
    const collate = vi.spyOn(String.prototype, "localeCompare").mockImplementation(function (
      this: string,
      other: string,
    ) {
      return danish.compare(this, other);
    });
    try {
      const store = bootstrapped();
      const first = dm(50, [me.id, bob.id]);
      const second = dm(51, [me.id, id(3)]);
      store.setDms([first, second], null);
      store.applyEvent({
        serverEvent: "message",
        type: "create",
        ...message(1, first.id, bob.id),
        id: id(0xaa),
      });
      store.applyEvent({
        serverEvent: "message",
        type: "create",
        ...message(2, second.id, bob.id),
        id: id(0xab),
      });
      expect(store.dms().map((c) => c.id)).toEqual([second.id, first.id]);
    } finally {
      collate.mockRestore();
    }
  });

  it("drops a DM the caller left, with its history", () => {
    const store = bootstrapped();
    const group = dm(52, [me.id, bob.id, id(3)], "groupDm");
    store.setDms([group], null);
    store.replaceWindow(group.id, [message(3, group.id)], { hasOlder: false, atLatest: true });
    store.applyEvent({
      serverEvent: "channel",
      type: "update",
      id: group.id,
      recipients: [me.id, bob.id],
    });
    expect(store.channel(group.id)?.recipients).toEqual([me.id, bob.id]);
    store.applyEvent({
      serverEvent: "channel",
      type: "update",
      id: group.id,
      recipients: [bob.id],
    });
    expect(store.channel(group.id)).toBeUndefined();
    expect(store.channelRemoved(group.id)).toBe(true);
    expect(store.dms()).toEqual([]);
    expect(store.messages(group.id)).toBeUndefined();
    // Added back, it is held again.
    store.applyEvent({ serverEvent: "channel", type: "create", ...group });
    expect(store.channelRemoved(group.id)).toBe(false);
  });

  it("forgets DMs a new listing no longer has", () => {
    const store = bootstrapped();
    const kept = dm(53, [me.id, bob.id]);
    const gone = dm(54, [me.id, id(3)]);
    store.setDms([kept, gone], null);
    store.setDms([kept], null);
    expect(store.dms().map((c) => c.id)).toEqual([kept.id]);
    expect(store.channel(gone.id)).toBeUndefined();
  });

  it("adds later pages of DMs after those listed, in the server's order", () => {
    const store = bootstrapped();
    const newest = dm(55, [me.id, bob.id]);
    const older = dm(56, [me.id, id(3)]);
    const oldest = dm(57, [me.id, id(4)]);
    store.setDms([newest], "after-newest");
    expect(store.dmsComplete()).toBe(false);
    expect(store.dmsCursor()).toBe("after-newest");
    store.appendDms([older, newest, oldest], null);
    expect(store.dms().map((c) => c.id)).toEqual([newest.id, older.id, oldest.id]);
    expect(store.dmsComplete()).toBe(true);
    expect(store.dmsCursor()).toBeNull();
  });
});

describe("RecordStore roles and access", () => {
  const everyone = {
    id: id(40),
    community: aspen.id,
    name: "everyone",
    position: 0,
    permissions: [...TEMPLATES.member],
    everyone: true,
    bot: null,
    hue: null,
  };
  const moderator = {
    id: id(41),
    community: aspen.id,
    name: "Moderator",
    position: 1,
    permissions: ["manageMessages" as const],
    everyone: false,
    bot: null,
    hue: null,
  };

  function withRoles(): RecordStore {
    const store = bootstrapped();
    store.ingest({ roles: [everyone, moderator], channelOverrides: [], categoryOverrides: [] });
    return store;
  }

  it("resolves the caller's permissions from the roles they hold", () => {
    const store = withRoles();
    expect(store.access(aspen.id)?.has("sendMessages")).toBe(true);
    expect(store.access(aspen.id)?.has("manageMessages")).toBe(false);
    store.applyEvent({
      serverEvent: "userCommunity",
      type: "update",
      community: aspen.id,
      user: me.id,
      roles: [moderator.id],
    });
    expect(store.access(aspen.id)?.has("manageMessages")).toBe(true);
    expect(store.memberRoles(aspen.id, me.id)).toEqual([moderator.id]);
    // Someone else's roles are resolved on request, not for the caller.
    expect(store.access(aspen.id, bob.id)?.has("manageMessages")).toBe(false);
  });

  it("keeps each member's nickname per community, as reads and events give it", () => {
    const store = new RecordStore();
    store.setBootstrap(me, [aspen, birch], {
      users: [me, bob],
      userCommunities: [
        { community: aspen.id, user: bob.id, sortIndex: 0, roles: [], nickname: "Bobbin" },
        { community: birch.id, user: bob.id, sortIndex: 0, roles: [], nickname: null },
      ],
    });
    expect(store.nickname(aspen.id, bob.id)).toBe("Bobbin");
    expect(store.nickname(birch.id, bob.id)).toBeUndefined();
    expect(store.nicknames(aspen.id).get(bob.id)).toBe("Bobbin");
    const listener = vi.fn();
    store.subscribe(`nicknames:${aspen.id}`, listener);
    // An update without the field leaves the nickname alone.
    store.applyEvent({
      serverEvent: "userCommunity",
      type: "update",
      community: aspen.id,
      user: bob.id,
      roles: [],
    });
    expect(store.nickname(aspen.id, bob.id)).toBe("Bobbin");
    expect(listener).not.toHaveBeenCalled();
    store.applyEvent({
      serverEvent: "userCommunity",
      type: "update",
      community: aspen.id,
      user: bob.id,
      nickname: "Robert",
    });
    expect(store.nickname(aspen.id, bob.id)).toBe("Robert");
    expect(listener).toHaveBeenCalledTimes(1);
    // `null` clears it.
    store.applyEvent({
      serverEvent: "userCommunity",
      type: "update",
      community: aspen.id,
      user: bob.id,
      nickname: null,
    });
    expect(store.nickname(aspen.id, bob.id)).toBeUndefined();
    expect(store.nicknames(aspen.id).size).toBe(0);
    store.noteMemberships([
      { community: aspen.id, user: bob.id, sortIndex: null, roles: [], nickname: "Bob B." },
    ]);
    expect(store.nickname(aspen.id, bob.id)).toBe("Bob B.");
    // Leaving takes it with the membership.
    store.applyEvent({
      serverEvent: "userCommunity",
      type: "delete",
      community: aspen.id,
      user: bob.id,
    });
    expect(store.nickname(aspen.id, bob.id)).toBeUndefined();
  });

  it("lets go of a channel the caller may no longer view, and keeps it for its role", () => {
    const store = withRoles();
    const listener = vi.fn();
    store.subscribe(`channelAccess:${dev.id}`, listener);
    store.applyEvent({
      serverEvent: "categoryOverride",
      type: "create",
      category: work.id,
      role: everyone.id,
      allow: [],
      deny: ["sendMessages"],
    });
    expect(listener).toHaveBeenCalled();
    expect(store.channelAccess(dev.id).has("sendMessages")).toBe(false);
    expect(store.channelAccess(general.id).has("sendMessages")).toBe(true);
    store.applyEvent({
      serverEvent: "channelOverride",
      type: "create",
      channel: general.id,
      role: everyone.id,
      allow: [],
      deny: ["viewChannel"],
    });
    expect(store.channel(general.id)).toBeUndefined();
    expect(store.channelRemoved(general.id)).toBe(true);
    expect(store.channel(dev.id)).toBeDefined();
  });

  it("lets go of a channel moved where the caller may not view it, and of its pins", () => {
    const store = withRoles();
    store.setPins(dev.id, []);
    store.applyEvent({
      serverEvent: "categoryOverride",
      type: "create",
      category: work.id,
      role: everyone.id,
      allow: [],
      deny: ["viewChannel"],
    });
    expect(store.channel(dev.id)).toBeUndefined();
    expect(store.pins(dev.id)).toBeUndefined();
    // Moving general into the hidden category is the last the caller hears of it.
    store.applyEvent({
      serverEvent: "channel",
      type: "update",
      id: general.id,
      parentCategory: work.id,
    });
    expect(store.channel(general.id)).toBeUndefined();
  });

  it("lets go of a category the caller may no longer view, keeping its channels they may", () => {
    const store = withRoles();
    store.applyEvent({
      serverEvent: "channelOverride",
      type: "create",
      channel: dev.id,
      role: everyone.id,
      allow: ["viewChannel"],
      deny: [],
    });
    store.applyEvent({
      serverEvent: "categoryOverride",
      type: "create",
      category: work.id,
      role: everyone.id,
      allow: [],
      deny: ["viewChannel"],
    });
    expect(store.category(work.id)).toBeUndefined();
    expect(store.categoryOverrides(work.id)).toEqual([]);
    // Its own override lets the caller view dev, still filed under the category.
    expect(store.channel(dev.id)?.parentCategory).toBe(work.id);
    expect(store.channelAccess(dev.id).has("viewChannel")).toBe(true);
    // A channel moved into the category they no longer hold is hidden with it.
    store.applyEvent({
      serverEvent: "channel",
      type: "update",
      id: general.id,
      parentCategory: work.id,
    });
    expect(store.channel(general.id)).toBeUndefined();
  });

  it("drops a deleted category's overrides with it", () => {
    const store = withRoles();
    store.applyEvent({
      serverEvent: "categoryOverride",
      type: "create",
      category: work.id,
      role: moderator.id,
      allow: ["viewChannel"],
      deny: [],
    });
    store.applyEvent({ serverEvent: "category", type: "delete", id: work.id });
    expect(store.categoryOverrides(work.id)).toEqual([]);
    expect(store.channel(dev.id)?.parentCategory).toBeNull();
  });

  it("forgets the bans it held once the caller may not ban", () => {
    const store = withRoles();
    store.applyEvent({
      serverEvent: "userCommunity",
      type: "update",
      community: aspen.id,
      user: me.id,
      roles: [moderator.id],
    });
    store.applyEvent({
      serverEvent: "role",
      type: "update",
      id: moderator.id,
      permissions: ["banMembers"],
    });
    store.replaceBans(aspen.id, [], null);
    expect(store.bans(aspen.id)).toEqual([]);
    store.applyEvent({
      serverEvent: "role",
      type: "update",
      id: moderator.id,
      permissions: [],
    });
    expect(store.bans(aspen.id)).toBeUndefined();
  });

  it("keeps one person's standing ban by events, from the list when it holds them", () => {
    const store = withRoles();
    store.applyEvent({
      serverEvent: "userCommunity",
      type: "update",
      community: aspen.id,
      user: me.id,
      roles: [moderator.id],
    });
    store.applyEvent({
      serverEvent: "role",
      type: "update",
      id: moderator.id,
      permissions: ["banMembers"],
    });
    const target = "0190a000-0000-7000-8000-00000000b001";
    expect(store.standingBan(aspen.id, target)).toBeUndefined();
    store.setStandingBan(aspen.id, target, null);
    expect(store.standingBan(aspen.id, target)).toBeNull();
    const ban = {
      community: aspen.id,
      user: target,
      bannedBy: me.id,
      reason: "spam",
      bannedAt: "2026-12-06T10:00:00Z",
      until: null,
    };
    store.applyEvent({ serverEvent: "communityBan", type: "create", ...ban });
    expect(store.standingBan(aspen.id, target)).toEqual(ban);
    store.applyEvent({
      serverEvent: "communityBan",
      type: "delete",
      community: aspen.id,
      user: target,
    });
    expect(store.standingBan(aspen.id, target)).toBeNull();
    // A whole list read answers for anyone it lacks.
    const other = "0190a000-0000-7000-8000-00000000b002";
    store.replaceBans(aspen.id, [], null);
    expect(store.standingBan(aspen.id, other)).toBeNull();
    store.setStandingBan(aspen.id, target, { ...ban, reason: "again" });
    store.applyEvent({
      serverEvent: "role",
      type: "update",
      id: moderator.id,
      permissions: [],
    });
    expect(store.standingBan(aspen.id, target)).toBeUndefined();
  });

  it("gives the owner everything and forgets a deleted role's overrides", () => {
    const store = withRoles();
    store.applyEvent({
      serverEvent: "channelOverride",
      type: "create",
      channel: dev.id,
      role: moderator.id,
      allow: ["viewChannel"],
      deny: [],
    });
    expect(store.channelOverrides(dev.id)).toHaveLength(1);
    store.applyEvent({ serverEvent: "role", type: "delete", id: moderator.id });
    expect(store.channelOverrides(dev.id)).toHaveLength(0);
    expect(store.roles(aspen.id).map((r) => r.id)).toEqual([everyone.id]);
    store.applyEvent({ serverEvent: "community", type: "update", id: aspen.id, owner: me.id });
    expect(store.access(aspen.id)?.owner).toBe(true);
    expect(store.access(aspen.id)?.has("manageRoles")).toBe(true);
  });
});

describe("RecordStore access across a second bootstrap", () => {
  const everyone = {
    id: id(40),
    community: aspen.id,
    name: "everyone",
    position: 0,
    permissions: [...TEMPLATES.member],
    everyone: true,
    bot: null,
    hue: null,
  };
  const insider = { ...everyone, id: id(42), name: "Insider", position: 1, everyone: false };
  /** A bootstrap in which only `insider` may view dev, and the caller holds `mine`. */
  const listing = (mine: string[]) => ({
    channels: [general, dev],
    categories: [work],
    users: [me],
    userCommunities: [
      { community: aspen.id, user: me.id, sortIndex: 0, roles: mine, nickname: null },
    ],
    roles: [everyone, insider],
    channelOverrides: [
      { channel: dev.id, role: everyone.id, allow: [], deny: ["viewChannel" as const] },
      { channel: dev.id, role: insider.id, allow: ["viewChannel" as const], deny: [] },
    ],
    categoryOverrides: [],
  });

  it("keeps a channel only a role given while away may view", () => {
    const store = new RecordStore();
    store.setBootstrap(me, [aspen], listing([]));
    expect(store.channel(dev.id)).toBeUndefined();
    // The caller was given the role while disconnected: the next bootstrap lists the channel.
    store.setBootstrap(me, [aspen], listing([insider.id]));
    expect(store.channel(dev.id)).toEqual(dev);
    expect(store.channelRemoved(dev.id)).toBe(false);
    // And lets it go again once a bootstrap says the role was taken.
    store.setBootstrap(me, [aspen], listing([]));
    expect(store.channel(dev.id)).toBeUndefined();
  });

  it("keeps a hidden channel for someone made a moderator of the deployment while away", () => {
    const store = new RecordStore();
    store.setBootstrap(me, [aspen], listing([]), []);
    expect(store.channel(dev.id)).toBeUndefined();
    store.setBootstrap(me, [aspen], listing([]), ["viewDashboard", "moderateCommunities"]);
    expect(store.channel(dev.id)).toEqual(dev);
  });

  it("judges a single community's read by its own roles and memberships together", () => {
    const store = new RecordStore();
    store.setBootstrap(me, [aspen], listing([]));
    store.ingest(listing([insider.id]));
    expect(store.channel(dev.id)).toEqual(dev);
  });
});

describe("RecordStore custom emoji a read no longer lists", () => {
  const wave = { id: id(60), community: aspen.id, name: "wave", icon: id(61), createdBy: null };
  const leaf = { id: id(62), community: birch.id, name: "leaf", icon: id(63), createdBy: null };
  const listing = (customEmoji: (typeof wave)[]) => ({
    channels: [general],
    users: [me],
    userCommunities: [
      { community: aspen.id, user: me.id, sortIndex: 0, roles: [], nickname: null },
      { community: birch.id, user: me.id, sortIndex: 1, roles: [], nickname: null },
    ],
    customEmoji,
  });

  it("drops a community's emoji when a bootstrap lists none for it", () => {
    const store = new RecordStore();
    store.setBootstrap(me, [aspen, birch], listing([wave, leaf]));
    const told = vi.fn();
    store.subscribe(`emoji:${aspen.id}`, told);
    // Aspen's last emoji was deleted while disconnected.
    store.setBootstrap(me, [aspen, birch], listing([leaf]));
    expect(store.customEmoji(aspen.id)).toEqual([]);
    expect(store.customEmojiById(wave.id)).toBeUndefined();
    expect(store.customEmoji(birch.id)).toEqual([leaf]);
    expect(told).toHaveBeenCalled();
  });

  it("drops them when one community's read lists none, and with a community that goes", () => {
    const store = new RecordStore();
    store.setBootstrap(me, [aspen, birch], listing([wave, leaf]));
    store.ingest({ communities: [aspen], customEmoji: [] });
    expect(store.customEmoji(aspen.id)).toEqual([]);
    expect(store.customEmoji(birch.id)).toEqual([leaf]);
    store.applyEvent({ serverEvent: "community", type: "delete", id: birch.id });
    expect(store.customEmojiById(leaf.id)).toBeUndefined();
  });
});

describe("RecordStore deployment moderation", () => {
  const everyone = {
    id: id(40),
    community: aspen.id,
    name: "everyone",
    position: 0,
    permissions: [...TEMPLATES.member],
    everyone: true,
    bot: null,
    hue: null,
  };

  it("lets a moderator see a hidden channel and take messages down, by their own event", () => {
    const store = bootstrapped();
    store.ingest({
      roles: [everyone],
      channelOverrides: [
        { channel: general.id, role: everyone.id, allow: [], deny: ["viewChannel"] },
      ],
      categoryOverrides: [],
    });
    expect(store.channel(general.id)).toBeUndefined();
    store.ingest({ channels: [general] });
    store.applyEvent({
      serverEvent: "deploymentAccessChanged",
      permissions: ["viewDashboard", "moderateCommunities"],
    });
    expect(store.moderator).toBe(true);
    expect(store.channelAccess(general.id).has("viewChannel")).toBe(true);
    expect(store.access(aspen.id)?.has("manageMessages")).toBe(true);
    expect(store.access(aspen.id)?.moderating("manageMessages")).toBe(true);
    expect(store.access(aspen.id)?.moderating("sendMessages")).toBe(false);
    // Losing it lets the hidden channel go again.
    store.applyEvent({ serverEvent: "deploymentAccessChanged", permissions: [] });
    expect(store.channel(general.id)).toBeUndefined();
  });
});

describe("RecordStore invites and Manage invites", () => {
  it("lets go of other people's invites once the caller may not manage them", () => {
    const store = bootstrapped();
    const everyone = {
      id: id(40),
      community: aspen.id,
      name: "everyone",
      position: 0,
      permissions: [...TEMPLATES.member, "manageInvites" as const],
      everyone: true,
      bot: null,
      hue: null,
    };
    store.ingest({ roles: [everyone], channelOverrides: [], categoryOverrides: [] });
    const invite = (code: string, createdBy: string) => ({
      code,
      community: aspen.id,
      createdBy,
      createdAt: "2026-09-28T00:00:00Z",
      expiresAt: null,
    });
    store.applyEvent({ serverEvent: "invite", type: "create", ...invite("MINE", me.id) });
    store.applyEvent({ serverEvent: "invite", type: "create", ...invite("BOBS", bob.id) });
    expect(store.invite("BOBS")).toBeDefined();
    store.applyEvent({
      serverEvent: "role",
      type: "update",
      id: everyone.id,
      permissions: [...TEMPLATES.member],
    });
    expect(store.invite("BOBS")).toBeUndefined();
    expect(store.invite("MINE")).toBeDefined();
  });
});

describe("RecordStore blocks", () => {
  it("follows blocks from events and from a bootstrap's list", () => {
    const store = bootstrapped();
    expect(store.blocked(bob.id)).toBe(false);
    store.applyEvent({ serverEvent: "userBlockChanged", user: bob.id, blocked: true });
    expect(store.blocked(bob.id)).toBe(true);
    expect(store.blockedUsers()).toEqual([bob.id]);
    expect(store.setBlocked(bob.id, true)).toBe(false);
    store.replaceBlocks([]);
    expect(store.blocked(bob.id)).toBe(false);
    expect(store.blockedUsers()).toEqual([]);
  });

  it("silences someone blocked on another deployment, once it knows who they are", () => {
    const store = bootstrapped();
    const heard = vi.fn();
    store.subscribe("silenced", heard);
    const blocked = new Set([`b.example/${bob.id}`, "a.example/h1"]);
    // This is the caller's home. Bob is native here; a guest from a.example is known only once
    // their record arrives.
    store.setBlockedIdentities("b.example", "b.example", blocked);
    expect(heard).toHaveBeenCalledTimes(1);
    expect(store.silenced(bob.id)).toBe(true);
    expect(store.blocked(bob.id)).toBe(false);
    const guest = { ...bob, id: id(3), name: "guest", homeDomain: "a.example", homeId: "h1" };
    expect(store.silenced(guest.id)).toBe(false);
    store.ingest({ users: [guest] });
    expect(heard).toHaveBeenCalledTimes(2);
    expect(store.silenced(guest.id)).toBe(true);
    store.setBlockedIdentities("b.example", "b.example", blocked);
    expect(heard).toHaveBeenCalledTimes(2);
    // Elsewhere, a record's word on where its user is from is not believed: any deployment
    // could name anyone.
    store.setBlockedIdentities("b.example", "c.example", blocked);
    expect(store.silenced(bob.id)).toBe(true);
    expect(store.silenced(guest.id)).toBe(false);
    store.setBlockedIdentities("b.example", "c.example", new Set());
    expect(store.silenced(bob.id)).toBe(false);
    store.setBlocked(bob.id, true);
    expect(store.silenced(bob.id)).toBe(true);
  });

  it("never lets a blocked user's message make a channel unread", () => {
    const store = bootstrapped();
    store.ingest({
      readStates: [{ channel: general.id, lastRead: id(1001), lastMessage: null, mentions: 0 }],
    });
    store.setBlocked(bob.id, true);
    store.applyEvent({ serverEvent: "message", type: "create", ...message(2, general.id, bob.id) });
    expect(store.unread(general.id)).toBe(false);
    store.setBlocked(bob.id, false);
    store.applyEvent({ serverEvent: "message", type: "create", ...message(3, general.id, bob.id) });
    expect(store.unread(general.id)).toBe(true);
  });

  it("leaves a blocked user's reactions out", () => {
    const store = bootstrapped();
    const target = message(1).id;
    store.setBlocked(bob.id, true);
    store.applyEvent({
      serverEvent: "react",
      type: "create",
      messageId: target,
      emoji: "😁",
      userId: bob.id,
    });
    expect(store.reactions(target).size).toBe(0);
  });

  it("keeps a read position further on than the one the server sent", () => {
    const store = bootstrapped();
    store.ingest({
      readStates: [{ channel: general.id, lastRead: id(1005), lastMessage: null, mentions: 0 }],
    });
    store.putReadState({
      channel: general.id,
      lastRead: id(1003),
      lastMessage: id(1006),
      mentions: 0,
    });
    expect(store.readState(general.id)).toEqual({
      channel: general.id,
      lastRead: id(1005),
      lastMessage: id(1006),
      mentions: 0,
    });
  });
});

describe("RecordStore unread tags", () => {
  const tagged = (n: number, mentions: Message["mentions"]): Message => ({
    ...message(n, general.id, bob.id),
    mentions,
  });
  const none = { users: [], roles: [], everyone: false };

  it("counts the unread messages that tag the caller, by name, role, or as everyone", () => {
    const store = bootstrapped();
    store.ingest({
      readStates: [{ channel: general.id, lastRead: id(1001), lastMessage: null, mentions: 0 }],
    });
    store.applyEvent({
      serverEvent: "userCommunity",
      type: "update",
      community: aspen.id,
      user: me.id,
      roles: [id(40)],
    });
    const post = (m: Message) => {
      store.applyEvent({ serverEvent: "message", type: "create", ...m });
    };
    post(tagged(2, { ...none, users: [me.id] }));
    post(tagged(3, { ...none, roles: [id(40)] }));
    post(tagged(4, { ...none, everyone: true }));
    post(tagged(5, { ...none, users: [bob.id] }));
    post(tagged(6, none));
    expect(store.mentions(general.id)).toBe(3);
    expect(store.placeMentions(aspen.id)).toBe(3);
    // Read to the newest, nothing tags them any more.
    store.setLastRead(general.id, id(1006));
    expect(store.mentions(general.id)).toBe(0);
  });

  it("clears the tags when the caller posts, and never counts someone blocked", () => {
    const store = bootstrapped();
    store.ingest({
      readStates: [{ channel: general.id, lastRead: id(1001), lastMessage: null, mentions: 0 }],
    });
    store.applyEvent({
      serverEvent: "message",
      type: "create",
      ...tagged(2, { ...none, users: [me.id] }),
    });
    expect(store.mentions(general.id)).toBe(1);
    store.applyEvent({ serverEvent: "message", type: "create", ...message(3) });
    expect(store.mentions(general.id)).toBe(0);
    store.setBlocked(bob.id, true);
    store.applyEvent({
      serverEvent: "message",
      type: "create",
      ...tagged(4, { ...none, everyone: true }),
    });
    expect(store.mentions(general.id)).toBe(0);
  });
});

describe("RecordStore notifications", () => {
  it("resolves a channel's level from its own setting, its community's, and the default", () => {
    const store = bootstrapped();
    expect(store.notificationLevel(general.id)).toEqual({
      level: "tags",
      own: null,
      inherited: "tags",
    });
    store.replaceNotificationSettings([
      { community: aspen.id, channel: null, level: "all", category: null },
    ]);
    expect(store.notificationLevel(general.id).level).toBe("all");
    store.applyEvent({
      serverEvent: "notificationSettingChanged",
      community: null,
      channel: general.id,
      level: "nothing",
      category: null,
    });
    expect(store.notificationLevel(general.id)).toEqual({
      level: "nothing",
      own: "nothing",
      inherited: "all",
    });
    expect(store.notificationLevel(dev.id).level).toBe("all");
    store.applyEvent({
      serverEvent: "notificationSettingChanged",
      community: null,
      channel: general.id,
      level: null,
      category: null,
    });
    expect(store.notificationLevel(general.id).level).toBe("all");
    expect(store.communityNotificationLevel(aspen.id)).toBe("all");
  });

  it("puts a category's level between its channels' own and its community's", () => {
    const store = bootstrapped();
    store.replaceNotificationSettings([
      { community: aspen.id, channel: null, level: "nothing", category: null },
      { community: null, category: work.id, channel: null, level: "all" },
    ]);
    expect(store.notificationLevel(dev.id)).toEqual({ level: "all", own: null, inherited: "all" });
    expect(store.notificationLevel(general.id).level).toBe("nothing");
    expect(store.categoryNotificationLevel(work.id, aspen.id)).toEqual({
      own: "all",
      inherited: "nothing",
    });
    store.applyEvent({
      serverEvent: "notificationSettingChanged",
      community: null,
      category: work.id,
      channel: null,
      level: null,
    });
    expect(store.notificationLevel(dev.id).level).toBe("nothing");
  });

  it("tells of every message in a small community, and of tags once it is large", () => {
    const store = bootstrapped();
    store.applyEvent({ serverEvent: "community", type: "update", id: aspen.id, small: true });
    expect(store.notificationLevel(general.id)).toEqual({
      level: "all",
      own: null,
      inherited: "all",
    });
    expect(store.communityDefaultNotificationLevel(aspen.id)).toBe("all");
    expect(store.categoryNotificationLevel(work.id, aspen.id).inherited).toBe("all");
    store.replaceNotificationSettings([
      { community: aspen.id, channel: null, level: "tags", category: null },
    ]);
    expect(store.notificationLevel(general.id).level).toBe("tags");
    store.replaceNotificationSettings([]);
    store.applyEvent({ serverEvent: "community", type: "update", id: aspen.id, small: false });
    expect(store.notificationLevel(general.id).level).toBe("tags");
    expect(store.communityDefaultNotificationLevel(aspen.id)).toBe("tags");
  });

  it("notifies of a poll's result, a join, and a community growing as of any message", () => {
    const store = bootstrapped();
    store.ingest({
      readStates: [{ channel: general.id, lastRead: id(1000), lastMessage: null, mentions: 0 }],
    });
    store.replaceNotificationSettings([
      { community: aspen.id, channel: null, level: "all", category: null },
    ]);
    expect(store.notifies({ ...message(2, general.id, bob.id), kind: "pollClosed" })).toBe(true);
    expect(store.notifies({ ...message(3, general.id, bob.id), kind: "memberJoined" })).toBe(true);
    expect(store.notifies({ ...message(4, general.id, bob.id), kind: "threadEcho" })).toBe(false);
    store.replaceNotificationSettings([
      { community: aspen.id, channel: null, level: "tags", category: null },
    ]);
    const grew = {
      ...message(5, general.id, bob.id),
      kind: "communityGrew" as const,
      mentions: { users: [], roles: [], everyone: true },
    };
    expect(store.notifies(grew)).toBe(true);
  });

  it("follows what the deployment says of whether a message may notify, over its own list", () => {
    const store = bootstrapped();
    store.ingest({
      readStates: [{ channel: general.id, lastRead: id(1000), lastMessage: null, mentions: 0 }],
    });
    store.replaceNotificationSettings([
      { community: aspen.id, channel: null, level: "all", category: null },
    ]);
    const said = (kind: Message["kind"], notifies: boolean): Message => ({
      ...message(2, general.id, bob.id),
      kind,
      notifies,
    });
    // A kind this app's own list would tell of, which the deployment says only records.
    expect(store.notifies(said("standard", false))).toBe(false);
    // And one its list leaves out, which the deployment says tells.
    expect(store.notifies(said("command", true))).toBe(true);
    expect(kindNotifies({ kind: "call" })).toBe(false);
    expect(kindNotifies({ kind: "call", notifies: true })).toBe(true);
  });

  it("notifies of others' unread messages as the level asks, never muted or blocked ones", () => {
    const store = bootstrapped();
    store.ingest({
      readStates: [{ channel: general.id, lastRead: id(1000), lastMessage: null, mentions: 0 }],
    });
    const plain = message(2, general.id, bob.id);
    const tagging = {
      ...message(3, general.id, bob.id),
      mentions: { users: [me.id], roles: [], everyone: false },
    };
    expect(store.notifies(plain)).toBe(false);
    expect(store.notifies(tagging)).toBe(true);
    expect(store.notifies({ ...tagging, author: me.id })).toBe(false);
    expect(store.notifies({ ...tagging, id: id(999) })).toBe(false);
    store.replaceNotificationSettings([
      { community: null, channel: general.id, level: "all", category: null },
    ]);
    expect(store.notifies(plain)).toBe(true);
    store.replaceMutes([{ channel: general.id, until: null, muted: true }], []);
    expect(store.notifies(plain)).toBe(false);
    store.replaceMutes([], []);
    store.setBlocked(bob.id, true);
    expect(store.notifies(plain)).toBe(false);
  });

  it("places a message in the feed's views whatever the level, never muted, blocked, or own", () => {
    const store = bootstrapped();
    const thread: Channel = { ...general, id: id(30), ty: "thread", parentChannel: general.id };
    const dm: Channel = { ...general, id: id(31), ty: "dm", community: null };
    store.ingest({ channels: [thread, dm] });
    const plain = message(2, general.id, bob.id);
    const tagging = {
      ...message(3, general.id, bob.id),
      mentions: { users: [me.id], roles: [], everyone: false },
    };
    const reply = message(4, thread.id, bob.id);
    const direct = message(5, dm.id, bob.id);
    const views = (m: typeof plain) =>
      (["all", "mentions", "dms", "threads"] as const).filter((view) => store.inActivity(m, view));
    expect(views(plain)).toEqual(["all"]);
    expect(views(tagging)).toEqual(["all", "mentions"]);
    expect(views(direct)).toEqual(["all", "dms"]);
    expect(views(reply)).toEqual(["all"]);
    store.applyEvent({ serverEvent: "threadFollowChanged", thread: thread.id, following: true });
    expect(views(reply)).toEqual(["all", "threads"]);
    expect(views({ ...tagging, author: me.id })).toEqual([]);
    store.replaceMutes([{ channel: general.id, until: null, muted: true }], []);
    expect(views(tagging)).toEqual([]);
    expect(views(reply)).toEqual([]);
    expect(views(direct)).toEqual(["all", "dms"]);
    store.replaceMutes([], []);
    store.setBlocked(bob.id, true);
    expect(views(direct)).toEqual([]);
  });

  it("lists unread channels newest first, leaving out read and muted ones", () => {
    const store = bootstrapped();
    const other: Channel = { ...general, id: id(32), name: "other" };
    const quiet: Channel = { ...general, id: id(33), name: "quiet" };
    store.ingest({
      channels: [other, quiet],
      readStates: [
        { channel: general.id, lastRead: id(1000), lastMessage: id(1001), mentions: 0 },
        { channel: other.id, lastRead: id(1000), lastMessage: id(1005), mentions: 0 },
        { channel: quiet.id, lastRead: id(1000), lastMessage: null, mentions: 0 },
      ],
    });
    expect(store.unreadChannels()).toEqual([
      { channel: other.id, community: general.community, lastMessage: id(1005) },
      { channel: general.id, community: general.community, lastMessage: id(1001) },
    ]);
    store.replaceMutes([{ channel: other.id, until: null, muted: true }], []);
    expect(store.unreadChannels().map((unread) => unread.channel)).toEqual([general.id]);
    store.setLastRead(general.id, id(1001));
    expect(store.unreadChannels()).toEqual([]);
  });

  it("notifies of every reply in a followed thread, past its parent's level but not its mute", () => {
    const store = bootstrapped();
    const thread: Channel = {
      ...general,
      id: id(30),
      name: "",
      ty: "thread",
      parentChannel: general.id,
      starterMessage: id(1001),
    };
    store.ingest({
      channels: [thread],
      readStates: [{ channel: general.id, lastRead: id(1000), lastMessage: null, mentions: 0 }],
    });
    const reply = message(2, thread.id, bob.id);
    expect(store.notifies(reply)).toBe(false);
    store.applyEvent({ serverEvent: "threadFollowChanged", thread: thread.id, following: true });
    expect(store.follows(thread.id)).toBe(true);
    expect(store.notifies(reply)).toBe(true);
    store.replaceNotificationSettings([
      { community: null, channel: general.id, level: "nothing", category: null },
    ]);
    expect(store.notifies(reply)).toBe(true);
    store.replaceMutes([{ channel: general.id, until: null, muted: true }], []);
    expect(store.notifies(reply)).toBe(false);
    store.replaceMutes([], []);
    store.applyEvent({ serverEvent: "channelRead", channel: thread.id, lastRead: id(1002) });
    expect(store.threadRead(thread.id)).toBe(id(1002));
    expect(store.notifies(reply)).toBe(false);
    store.replaceFollows([]);
    expect(store.notifies(message(3, thread.id, bob.id))).toBe(false);
  });

  it("keeps threads' read positions out of what is unread in the lists", () => {
    const store = bootstrapped();
    const thread: Channel = { ...general, id: id(30), ty: "thread", parentChannel: general.id };
    store.ingest({
      channels: [thread],
      readStates: [{ channel: thread.id, lastRead: id(1000), lastMessage: id(1005), mentions: 2 }],
    });
    expect(store.threadRead(thread.id)).toBe(id(1000));
    expect(store.unreadPlaces().size).toBe(0);
    expect(store.placeMentions(aspen.id)).toBe(0);
    store.setThreadRead(thread.id, id(999));
    expect(store.threadRead(thread.id)).toBe(id(1000));
  });

  it("follows the caller's saves, newest first", () => {
    const store = bootstrapped();
    store.replaceSaves([
      { id: id(5001), message: id(1001) },
      { id: id(5002), message: id(1002) },
    ]);
    expect(store.saves().map((s) => s.message)).toEqual([id(1002), id(1001)]);
    expect(store.isSaved(id(1001))).toBe(true);
    store.applyEvent({ serverEvent: "savedMessageChanged", message: id(1001), saved: null });
    expect(store.isSaved(id(1001))).toBe(false);
    store.applyEvent({ serverEvent: "savedMessageChanged", message: id(1003), saved: id(5003) });
    expect(store.saves().map((s) => s.message)).toEqual([id(1003), id(1002)]);
  });
});

describe("RecordStore bots", () => {
  it("lists a bot the caller made on another device, until it is deleted", () => {
    const store = bootstrapped();
    const listener = vi.fn();
    store.subscribe("bots", listener);
    expect(store.ownedBots()).toEqual([]);
    const helper: User = {
      ...bob,
      id: id(7),
      name: "helper",
      bot: true,
      botOwner: me.id,
    };
    store.applyEvent({ serverEvent: "user", type: "create", ...helper });
    expect(store.ownedBots()).toEqual([helper]);
    expect(listener).toHaveBeenCalledTimes(1);
    // Someone else's bot is not the caller's.
    store.applyEvent({
      serverEvent: "user",
      type: "create",
      ...helper,
      id: id(8),
      botOwner: bob.id,
    });
    expect(store.ownedBots()).toEqual([helper]);
    store.applyEvent({ serverEvent: "user", type: "delete", id: helper.id });
    expect(store.ownedBots()).toEqual([]);
    expect(store.user(helper.id)).toBeUndefined();
  });
});

describe("RecordStore commands", () => {
  it("drops the held commands when a channel moves or a category goes, and not for a rename", () => {
    const store = bootstrapped();
    const told = vi.fn();
    store.subscribe(`commands:${general.id}`, told);
    store.setCommands(general.id, []);
    store.applyEvent({ serverEvent: "channel", type: "update", id: dev.id, name: "development" });
    expect(store.commands(general.id)).toEqual([]);
    // Moved out of its category, the channel is under other overrides, so other bots see it.
    store.applyEvent({ serverEvent: "channel", type: "update", id: dev.id, parentCategory: null });
    expect(store.commands(general.id)).toBeUndefined();
    store.setCommands(general.id, []);
    told.mockClear();
    store.applyEvent({ serverEvent: "category", type: "delete", id: work.id });
    expect(store.commands(general.id)).toBeUndefined();
    expect(told).toHaveBeenCalledTimes(1);
  });
});

describe("RecordStore plugins", () => {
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
    author: null,
    homepage: null,
    annotatesUsers: false,
  };

  function note(n: number, messageId: string, plugin = filter.id) {
    return {
      id: id(5000 + n),
      message: messageId,
      plugin,
      kind: `kind${String(n)}`,
      severity: "notice" as const,
      label: { key: "watched" },
      detail: null,
      link: null,
    };
  }

  it("holds a message's annotations as reads list them, and only of plugins it runs", () => {
    const store = bootstrapped();
    store.setPlugins([filter]);
    const first = message(1);
    store.replaceWindow(general.id, [first], { hasOlder: false, atLatest: true });
    store.setAnnotations([first.id], [note(1, first.id), note(2, first.id, "org.example.gone")]);
    expect(store.annotations(first.id).map((a) => a.kind)).toEqual(["kind1"]);
    // A read that lists none for the message leaves it with none.
    store.setAnnotations([first.id], []);
    expect(store.annotations(first.id)).toEqual([]);
  });

  it("applies annotation events, finding an update's message by the annotation", () => {
    const store = bootstrapped();
    store.setPlugins([filter]);
    const first = message(1);
    store.replaceWindow(general.id, [first], { hasOlder: false, atLatest: true });
    const listener = vi.fn();
    store.subscribe(`annotations:${first.id}`, listener);
    store.applyEvent({ serverEvent: "messageAnnotation", type: "create", ...note(1, first.id) });
    expect(store.annotations(first.id)).toHaveLength(1);
    store.applyEvent({
      serverEvent: "messageAnnotation",
      type: "update",
      id: id(5001),
      severity: "warning",
    });
    expect(store.annotations(first.id)[0]?.severity).toBe("warning");
    store.applyEvent({ serverEvent: "messageAnnotation", type: "delete", id: id(5001) });
    expect(store.annotations(first.id)).toEqual([]);
    expect(listener).toHaveBeenCalledTimes(3);
  });

  it("drops a message's annotations with the message", () => {
    const store = bootstrapped();
    store.setPlugins([filter]);
    const first = message(1);
    store.replaceWindow(general.id, [first], { hasOlder: false, atLatest: true });
    store.setAnnotations([first.id], [note(1, first.id)]);
    store.applyEvent({ serverEvent: "message", type: "delete", id: first.id });
    expect(store.annotations(first.id)).toEqual([]);
  });

  it("drops what a plugin said, and each community's use of it, once the catalogue no longer lists it", () => {
    const store = bootstrapped();
    const other = { ...filter, id: "org.example.other" };
    store.setPlugins([filter, other]);
    const first = message(1);
    store.replaceWindow(general.id, [first], { hasOlder: false, atLatest: true });
    store.setAnnotations([first.id], [note(1, first.id), note(2, first.id, other.id)]);
    store.setUserAnnotations(bob.id, [
      {
        id: id(5003),
        user: bob.id,
        plugin: filter.id,
        kind: "k",
        severity: "notice",
        label: { key: "watched" },
        detail: null,
        link: null,
      },
      {
        id: id(5004),
        user: bob.id,
        plugin: other.id,
        kind: "k",
        severity: "notice",
        label: { key: "watched" },
        detail: null,
        link: null,
      },
    ]);
    store.setCommunityPlugins(aspen.id, [
      { community: aspen.id, plugin: filter.id, enabled: true, settings: {}, secretsSet: [] },
      { community: aspen.id, plugin: other.id, enabled: true, settings: {}, secretsSet: [] },
    ]);
    const onCommunityPlugins = vi.fn();
    store.subscribe(`communityPlugins:${aspen.id}`, onCommunityPlugins);
    expect(store.annotations(first.id)).toHaveLength(2);
    store.setPlugins([other]);
    expect(store.annotations(first.id).map((a) => a.plugin)).toEqual([other.id]);
    expect(store.userAnnotations(bob.id)?.map((a) => a.plugin)).toEqual([other.id]);
    expect(store.communityPlugins(aspen.id)?.map((p) => p.plugin)).toEqual([other.id]);
    expect(onCommunityPlugins).toHaveBeenCalledTimes(1);
    // The annotation that went is gone for good: an update to it finds nothing.
    store.applyEvent({
      serverEvent: "messageAnnotation",
      type: "update",
      id: id(5001),
      severity: "warning",
    });
    expect(store.annotations(first.id)).toHaveLength(1);
    store.setPlugins([]);
    expect(store.annotations(first.id)).toEqual([]);
  });

  it("names the plugin that adds a kind of channel", () => {
    const store = bootstrapped();
    const kind = {
      pluginType: `${filter.id}:board`,
      name: "Board",
      glyph: "board" as const,
      view: "/board",
    };
    store.setPlugins([{ ...filter, channelTypes: [kind] }]);
    expect(store.pluginKind(kind.pluginType)?.kind).toEqual(kind);
    expect(store.pluginKind("org.example.gone:board")).toBeUndefined();
  });

  it("keeps a community's plugin settings current for its managers", () => {
    const store = bootstrapped();
    expect(store.communityPlugins(aspen.id)).toBeUndefined();
    store.setCommunityPlugins(aspen.id, [
      { community: aspen.id, plugin: filter.id, enabled: false, settings: {}, secretsSet: [] },
    ]);
    store.applyEvent({
      serverEvent: "communityPlugin",
      type: "update",
      community: aspen.id,
      plugin: filter.id,
      enabled: true,
    });
    expect(store.communityPlugins(aspen.id)?.[0]?.enabled).toBe(true);
  });
});

describe("RecordStore previews and held messages", () => {
  const photo = {
    id: id(6000),
    fileName: "photo.jpg",
    mimeType: "image/jpeg",
    downloadUrl: "https://media.example/attachments/photo",
    width: 4032,
    height: 3024,
    preview: null,
    description: null,
  };
  const preview = {
    url: "https://media.example/attachment-previews/photo",
    mimeType: "image/webp",
    width: 1280,
    height: 960,
  };
  const held = {
    id: id(6100),
    channelId: general.id,
    content: "look",
    attachments: [photo.id],
    echoToParent: false,
    heldAt: "2026-10-05T12:00:00Z",
    waiting: "preview" as const,
    kind: "message" as const,
    replyTo: null,
    target: null,
  };

  it("gives an attachment the preview made after it was read", () => {
    const store = new RecordStore();
    store.ingest({ attachments: [photo] });
    store.applyEvent({
      serverEvent: "attachmentPreviewed",
      attachment: photo.id,
      message: null,
      preview,
    });
    expect(store.attachment(photo.id)?.preview).toEqual(preview);
  });

  it("keeps a preview when a read from before it was made lands after its event", () => {
    const store = new RecordStore();
    store.ingest({ attachments: [{ ...photo, preview }] });
    store.ingest({ attachments: [photo] });
    expect(store.attachment(photo.id)?.preview).toEqual(preview);
  });

  it("shows a held message until it is posted", () => {
    const store = new RecordStore();
    store.putHeldMessage(held);
    expect(store.heldMessages(general.id)).toEqual([
      { message: held, failure: null, startsThreadOf: null },
    ]);
    expect(store.heldMessages(dev.id)).toEqual([]);
    store.applyEvent({
      serverEvent: "heldMessagePosted",
      held: held.id,
      channel: general.id,
      message: id(6200),
    });
    expect(store.heldMessages(general.id)).toEqual([]);
  });

  it("tells whoever shows a place's held messages when one is kept or let go", () => {
    const store = new RecordStore();
    const told = vi.fn();
    store.subscribe(`held:${general.id}`, told);
    store.putHeldMessage(held);
    expect(told).toHaveBeenCalledTimes(1);
    store.forgetHeldMessage(held.id);
    expect(told).toHaveBeenCalledTimes(2);
    expect(store.heldMessages(general.id)).toEqual([]);
  });

  it("tells whoever shows a channel's scheduled messages of each change, soonest first", () => {
    const store = new RecordStore();
    const scheduled = {
      id: id(6300),
      channelId: general.id,
      content: "later",
      attachments: [],
      replyTo: null,
      tagReplied: false,
      sendAt: "2026-11-06T09:00:00Z",
      status: "scheduled" as const,
      failure: null,
    };
    const sooner = { ...scheduled, id: id(6301), sendAt: "2026-11-05T09:00:00Z" };
    const told = vi.fn();
    store.subscribe(`scheduled:${general.id}`, told);
    store.fillScheduledMessage(scheduled);
    expect(told).toHaveBeenCalledTimes(1);
    store.applyEvent({ serverEvent: "scheduledMessageChanged", scheduled: sooner });
    expect(told).toHaveBeenCalledTimes(2);
    expect(store.scheduledMessages(general.id)).toEqual([sooner, scheduled]);
    expect(store.scheduledMessages(dev.id)).toEqual([]);
    // A response does not replace what the stream told.
    store.fillScheduledMessage({ ...sooner, status: "failed", failure: "stale" });
    expect(store.scheduledMessage(sooner.id)).toEqual(sooner);
    expect(told).toHaveBeenCalledTimes(2);
    store.forgetScheduledMessage(scheduled.id);
    expect(told).toHaveBeenCalledTimes(3);
    store.replaceScheduledMessages([scheduled]);
    expect(store.scheduledMessages(general.id)).toEqual([scheduled]);
    store.clear();
    expect(store.scheduledMessages(general.id)).toEqual([]);
  });

  it("keeps a bulk ban further along whichever arrives last, and only the latest few", () => {
    const store = new RecordStore();
    const begun = {
      id: id(6400),
      community: general.id,
      total: 120,
      banned: 0,
      skipped: 0,
      deletedMessages: 0,
      status: "running" as const,
    };
    const halfway = { ...begun, banned: 48, skipped: 2 };
    const ended = { ...begun, banned: 50, skipped: 70, status: "stopped" as const };
    const told = vi.fn();
    store.subscribe(`bulkBan:${begun.id}`, told);
    store.applyEvent({ serverEvent: "bulkBanChanged", bulkBan: halfway });
    // The request's answer, read before the first batch, does not undo the batch.
    store.putBulkBan(begun);
    expect(store.bulkBan(begun.id)).toEqual(halfway);
    // A replayed event from before the end does not reopen it.
    store.applyEvent({ serverEvent: "bulkBanChanged", bulkBan: ended });
    store.applyEvent({ serverEvent: "bulkBanChanged", bulkBan: halfway });
    expect(store.bulkBan(begun.id)).toEqual(ended);
    expect(told).toHaveBeenCalledTimes(2);
    for (let n = 1; n <= 20; n++) {
      store.putBulkBan({ ...begun, id: id(6400 + n) });
    }
    expect(store.bulkBan(begun.id)).toBeUndefined();
    expect(store.bulkBan(id(6401))).toBeDefined();
    store.clear();
    expect(store.bulkBan(id(6420))).toBeUndefined();
  });

  it("does not bring back a held message whose posting was heard of before its 202", () => {
    const store = new RecordStore();
    store.applyEvent({
      serverEvent: "heldMessagePosted",
      held: held.id,
      channel: general.id,
      message: id(6200),
    });
    store.putHeldMessage(held);
    expect(store.heldMessages(general.id)).toEqual([]);
  });

  it("keeps a dropped held message, with why, through a fresh read, until it is let go", () => {
    const store = new RecordStore();
    store.putHeldMessage(held);
    store.applyEvent({
      serverEvent: "heldMessageFailed",
      held: held.id,
      channel: general.id,
      detail: "You can no longer post here.",
    });
    store.replaceHeldMessages([]);
    expect(store.heldMessages(general.id)).toEqual([
      { message: held, failure: "You can no longer post here.", startsThreadOf: null },
    ]);
    store.forgetHeldMessage(held.id);
    expect(store.heldMessages(general.id)).toEqual([]);
  });

  it("moves a dropped first reply to its starter when its thread goes with it", () => {
    const store = new RecordStore();
    const starter = id(6301);
    const thread: Channel = {
      ...general,
      id: id(6300),
      name: "",
      ty: "thread",
      parentChannel: general.id,
      starterMessage: starter,
    };
    store.ingest({ channels: [thread] });
    const reply = { ...held, channelId: thread.id };
    store.putHeldMessage(reply);
    store.applyEvent({
      serverEvent: "heldMessageFailed",
      held: reply.id,
      channel: thread.id,
      detail: "You can no longer post here.",
    });
    store.applyEvent({ serverEvent: "channel", type: "delete", id: thread.id });
    expect(store.heldMessages(thread.id)).toEqual([]);
    expect(store.heldMessages(`thread-of:${starter}`)).toEqual([
      { message: reply, failure: "You can no longer post here.", startsThreadOf: starter },
    ]);
    store.forgetHeldMessage(reply.id);
    expect(store.heldMessages(`thread-of:${starter}`)).toEqual([]);
  });
});

describe("RecordStore reads that land after events", () => {
  /** A store on a clock the test moves, bootstrapped as `bootstrapped()` is. */
  function clocked() {
    const clock = { now: 0 };
    const store = new RecordStore({ now: () => clock.now });
    store.setBootstrap(me, [aspen, birch], {
      channels: [general, dev],
      categories: [work],
      users: [me, bob],
      userCommunities: [
        { community: aspen.id, user: me.id, sortIndex: 0, roles: [], nickname: null },
        { community: aspen.id, user: bob.id, sortIndex: 0, roles: [], nickname: null },
        { community: birch.id, user: me.id, sortIndex: 0, roles: [], nickname: null },
      ],
    });
    return { store, clock };
  }
  const tagging = (n: number): Message => ({
    ...message(n, general.id, bob.id),
    mentions: { users: [me.id], roles: [], everyone: false },
  });

  it("keeps an edit the stream made while a window read was in flight", () => {
    const { store, clock } = clocked();
    const since = 20;
    clock.now = 30;
    store.replaceWindow(general.id, [message(1)], { hasOlder: false, atLatest: true });
    store.applyEvent({ serverEvent: "message", type: "update", id: message(1).id, content: "new" });
    // The response, sent before the edit, carries the text from before it.
    store.replaceWindow(
      general.id,
      [message(1), message(2)],
      { hasOlder: false, atLatest: true },
      { since },
    );
    expect(store.message(message(1).id)?.content).toBe("new");
    expect(store.messages(general.id)?.ids).toEqual([message(1).id, message(2).id]);
    // A read sent after the edit is as new as the stream.
    store.prependWindow(general.id, [message(1)], false, { since: 40 });
    expect(store.message(message(1).id)?.content).toBe("message 1");
  });

  it("keeps the caller's votes the stream gave while a read listing older ones was in flight", () => {
    const { store, clock } = clocked();
    const lunch = poll(8, true);
    store.ingest({ polls: [lunch], pollVotes: [{ poll: lunch.id, option: 0 }], ownWriteIns: [] });
    const since = 20;
    clock.now = 30;
    // The caller took their vote back, here or on another device.
    store.applyEvent({
      serverEvent: "pollVotesChanged",
      poll: lunch.id,
      options: [],
      writeIns: [],
    });
    // The response, sent before that, still lists the vote and a write-in.
    store.ingest(
      {
        polls: [lunch],
        pollVotes: [{ poll: lunch.id, option: 0 }],
        ownWriteIns: [{ poll: lunch.id, option: 2 }],
      },
      { since },
    );
    expect(Array.from(store.myVotes(lunch.id))).toEqual([]);
    expect(Array.from(store.myWriteIns(lunch.id))).toEqual([]);
    // A read sent after it is as new as the stream.
    store.ingest(
      { polls: [lunch], pollVotes: [{ poll: lunch.id, option: 1 }], ownWriteIns: [] },
      { since: 40 },
    );
    expect(Array.from(store.myVotes(lunch.id))).toEqual([1]);
  });

  it("does not bring back a message deleted while a read was in flight", () => {
    const { store, clock } = clocked();
    store.replaceWindow(general.id, [message(1), message(2)], { hasOlder: true, atLatest: true });
    clock.now = 30;
    store.applyEvent({ serverEvent: "message", type: "delete", id: message(2).id });
    store.prependWindow(general.id, [message(0), message(2)], false, { since: 20 });
    expect(store.messages(general.id)?.ids).toEqual([message(0).id, message(1).id]);
    expect(store.message(message(2).id)).toBeUndefined();
    // A deleted poll is not brought back by its read either.
    const lunch = poll(3);
    store.applyEvent({ serverEvent: "poll", type: "create", ...lunch });
    store.applyEvent({ serverEvent: "poll", type: "delete", id: lunch.id });
    store.ingest({ polls: [lunch] }, { since: 20 });
    expect(store.poll(lunch.id)).toBeUndefined();
    store.ingest({ polls: [lunch] }, { since: 40 });
    expect(store.poll(lunch.id)).toEqual(lunch);
  });

  it("keeps a message that arrived while an at-latest read was in flight in the window", () => {
    const { store, clock } = clocked();
    store.replaceWindow(general.id, [message(1)], { hasOlder: false, atLatest: true });
    clock.now = 30;
    store.applyEvent({ serverEvent: "message", type: "create", ...message(3) });
    store.replaceWindow(
      general.id,
      [message(1), message(2)],
      { hasOlder: false, atLatest: true },
      { since: 20 },
    );
    expect(store.messages(general.id)?.ids).toEqual([1, 2, 3].map((n) => message(n).id));
    // One that arrived loose while the window was behind joins it as a read reaches the latest.
    const inDev = (n: number) => message(n, dev.id);
    store.replaceWindow(dev.id, [inDev(1)], { hasOlder: false, atLatest: false });
    store.applyEvent({ serverEvent: "message", type: "create", ...inDev(5) });
    expect(store.messages(dev.id)?.ids).toEqual([inDev(1).id]);
    store.appendWindow(dev.id, [inDev(2)], true, { since: 20 });
    expect(store.messages(dev.id)?.ids).toEqual([1, 2, 5].map((n) => inDev(n).id));
    // A window not at the latest takes only what the read brought.
    store.replaceWindow(dev.id, [inDev(1)], { hasOlder: false, atLatest: false }, { since: 20 });
    expect(store.messages(dev.id)?.ids).toEqual([inDev(1).id]);
  });

  it("keeps a user renamed, and roles given, while a member read was in flight", () => {
    const { store, clock } = clocked();
    clock.now = 30;
    store.applyEvent({ serverEvent: "user", type: "update", id: bob.id, name: "robert" });
    store.applyEvent({
      serverEvent: "userCommunity",
      type: "update",
      community: aspen.id,
      user: bob.id,
      roles: [id(40)],
    });
    store.ingest(
      {
        users: [bob],
        userCommunities: [
          { community: aspen.id, user: bob.id, sortIndex: 0, roles: [], nickname: null },
        ],
      },
      { since: 20 },
    );
    store.noteMemberships(
      [{ community: aspen.id, user: bob.id, sortIndex: 0, roles: [], nickname: null }],
      {
        since: 20,
      },
    );
    expect(store.user(bob.id)?.name).toBe("robert");
    expect(store.memberRoles(aspen.id, bob.id)).toEqual([id(40)]);
    // A frame's status outranks a read sent before it, and not one sent after.
    store.noteStatuses([{ id: bob.id, onlineStatus: "online" }]);
    store.applyStatuses([{ id: bob.id, onlineStatus: "offline" }], { since: 20 });
    expect(store.user(bob.id)?.onlineStatus).toBe("online");
    store.applyStatuses([{ id: bob.id, onlineStatus: "offline" }], { since: 40 });
    expect(store.user(bob.id)?.onlineStatus).toBe("offline");
    store.ingest({ users: [bob] }, { since: 40 });
    expect(store.user(bob.id)?.name).toBe("bob");
  });

  it("keeps reactions the stream counted while a read was in flight", () => {
    const { store, clock } = clocked();
    store.replaceWindow(general.id, [message(1)], { hasOlder: false, atLatest: true });
    clock.now = 30;
    store.applyEvent({
      serverEvent: "react",
      type: "create",
      messageId: message(1).id,
      emoji: "👍",
      userId: bob.id,
    });
    store.setReactions([message(1).id], [], { since: 20 });
    expect(store.reactions(message(1).id).get("👍")?.count).toBe(1);
    store.setReactions([message(1).id], [], { since: 40 });
    expect(store.reactions(message(1).id).size).toBe(0);
  });

  it("never rolls a read state back to what a read brought", () => {
    const { store, clock } = clocked();
    store.ingest({
      readStates: [{ channel: general.id, lastRead: id(1005), lastMessage: null, mentions: 0 }],
    });
    // Reading on here outranks a position a read brings.
    store.setLastRead(general.id, id(1008));
    store.ingest(
      {
        readStates: [
          { channel: general.id, lastRead: id(1003), lastMessage: id(1009), mentions: 0 },
        ],
      },
      { since: 20 },
    );
    expect(store.readState(general.id)).toEqual({
      channel: general.id,
      lastRead: id(1008),
      lastMessage: id(1009),
      mentions: 0,
    });
    // A message that arrived while the read was in flight outranks what the read says is newest.
    clock.now = 30;
    store.applyEvent({ serverEvent: "message", type: "create", ...tagging(10) });
    store.ingest(
      {
        readStates: [
          { channel: general.id, lastRead: id(1008), lastMessage: id(1009), mentions: 0 },
        ],
      },
      { since: 20 },
    );
    expect(store.readState(general.id)?.lastMessage).toBe(id(1010));
    expect(store.mentions(general.id)).toBe(1);
    // A bootstrap's read states stand whole, with the events held back meanwhile applied after.
    store.setBootstrap(me, [aspen, birch], {
      channels: [general, dev],
      categories: [work],
      users: [me, bob],
      userCommunities: [
        { community: aspen.id, user: me.id, sortIndex: 0, roles: [], nickname: null },
      ],
      readStates: [{ channel: general.id, lastRead: id(1003), lastMessage: id(1009), mentions: 0 }],
    });
    expect(store.readState(general.id)?.lastRead).toBe(id(1003));
  });

  it("forgets what an event changed after a while, and the oldest past a bound", () => {
    const { store, clock } = clocked();
    clock.now = 30;
    store.applyEvent({ serverEvent: "user", type: "update", id: bob.id, name: "robert" });
    clock.now = 31 + TOUCH_MEMORY_MS;
    // Another event's touch prunes the stale ones as it is remembered.
    store.applyEvent({ serverEvent: "user", type: "update", id: me.id, name: "kate2" });
    store.ingest({ users: [bob] }, { since: 20 });
    expect(store.user(bob.id)?.name).toBe("bob");
    expect(TOUCHES_MAX).toBeGreaterThan(0);
  });
});

describe("RecordStore counting tags once", () => {
  const tagging = (n: number): Message => ({
    ...message(n, general.id, bob.id),
    mentions: { users: [me.id], roles: [], everyone: false },
  });

  it("does not count a tag the state already reckons with, as a replay brings it", () => {
    const store = bootstrapped();
    store.ingest({
      readStates: [{ channel: general.id, lastRead: id(1001), lastMessage: id(1002), mentions: 1 }],
    });
    store.applyEvent({ serverEvent: "message", type: "create", ...tagging(2) });
    expect(store.mentions(general.id)).toBe(1);
    store.applyEvent({ serverEvent: "message", type: "create", ...tagging(3) });
    expect(store.mentions(general.id)).toBe(2);
    store.applyEvent({ serverEvent: "message", type: "create", ...tagging(3) });
    expect(store.mentions(general.id)).toBe(2);
    expect(store.readState(general.id)?.lastMessage).toBe(id(1003));
  });
});

describe("RecordStore unread counts after deletions and edits", () => {
  const tagging = (n: number): Message => ({
    ...message(n, general.id, bob.id),
    mentions: { users: [me.id], roles: [], everyone: false },
  });
  const none = { users: [], roles: [], everyone: false };

  it("counts again from the window when a tagging message goes or loses its tag", () => {
    const store = bootstrapped();
    store.ingest({
      readStates: [{ channel: general.id, lastRead: id(1001), lastMessage: null, mentions: 0 }],
    });
    store.replaceWindow(general.id, [message(1)], { hasOlder: false, atLatest: true });
    for (const n of [2, 3, 4]) {
      store.applyEvent({ serverEvent: "message", type: "create", ...tagging(n) });
    }
    store.applyEvent({ serverEvent: "message", type: "create", ...message(5, general.id, bob.id) });
    expect(store.mentions(general.id)).toBe(3);
    expect(store.readState(general.id)?.lastMessage).toBe(id(1005));
    // The newest goes: the one before it is newest now.
    store.applyEvent({ serverEvent: "message", type: "delete", id: id(1005) });
    expect(store.readState(general.id)?.lastMessage).toBe(id(1004));
    expect(store.mentions(general.id)).toBe(3);
    store.applyEvent({ serverEvent: "message", type: "delete", id: id(1004) });
    expect(store.readState(general.id)?.lastMessage).toBe(id(1003));
    expect(store.mentions(general.id)).toBe(2);
    // A tag edited out, and one edited in.
    store.applyEvent({ serverEvent: "message", type: "update", id: id(1003), mentions: none });
    expect(store.mentions(general.id)).toBe(1);
    store.applyEvent({
      serverEvent: "message",
      type: "update",
      id: id(1003),
      mentions: { ...none, everyone: true },
    });
    expect(store.mentions(general.id)).toBe(2);
    // Deleting every message by someone else leaves the channel read.
    store.applyEvent({ serverEvent: "message", type: "delete", id: id(1003) });
    store.applyEvent({ serverEvent: "message", type: "delete", id: id(1002) });
    expect(store.readState(general.id)?.lastMessage).toBeNull();
    expect(store.unread(general.id)).toBe(false);
    expect(store.mentions(general.id)).toBe(0);
  });

  it("leaves the server's count when the window does not hold everything that counts", () => {
    const store = bootstrapped();
    store.ingest({
      readStates: [{ channel: general.id, lastRead: id(1001), lastMessage: id(1004), mentions: 2 }],
    });
    // A window at the latest that starts after the position may miss unread tags before it.
    store.replaceWindow(general.id, [tagging(3), tagging(4)], { hasOlder: true, atLatest: true });
    store.applyEvent({ serverEvent: "message", type: "delete", id: id(1004) });
    expect(store.readState(general.id)).toEqual({
      channel: general.id,
      lastRead: id(1001),
      lastMessage: id(1004),
      mentions: 2,
    });
    // And a window behind the latest may miss newer ones.
    store.replaceWindow(general.id, [message(1), tagging(3)], { hasOlder: false, atLatest: false });
    store.applyEvent({ serverEvent: "message", type: "update", id: id(1003), mentions: none });
    expect(store.mentions(general.id)).toBe(2);
  });
});

describe("RecordStore threads of a removed channel", () => {
  const thread: Channel = {
    ...general,
    id: id(29),
    ty: "thread",
    parentChannel: general.id,
    starterMessage: id(1001),
  };

  it("takes a deleted channel's threads with it, their windows and follows too", () => {
    const store = bootstrapped();
    store.ingest({ channels: [thread] });
    store.replaceWindow(thread.id, [message(120, thread.id, bob.id)], {
      hasOlder: false,
      atLatest: true,
    });
    store.applyEvent({ serverEvent: "threadFollowChanged", thread: thread.id, following: true });
    store.applyEvent({ serverEvent: "channelRead", channel: thread.id, lastRead: id(1120) });
    expect(store.threadRead(thread.id)).toBe(id(1120));
    store.applyEvent({ serverEvent: "channel", type: "delete", id: general.id });
    expect(store.channel(thread.id)).toBeUndefined();
    expect(store.channelRemoved(thread.id)).toBe(true);
    expect(store.messages(thread.id)).toBeUndefined();
    expect(store.message(id(1120))).toBeUndefined();
    expect(store.follows(thread.id)).toBe(false);
    expect(store.threadRead(thread.id)).toBeUndefined();
  });

  it("keeps a thread whose parent is not held out of the activity feed", () => {
    const store = bootstrapped();
    const orphan: Channel = { ...thread, id: id(28), parentChannel: id(99) };
    store.ingest({ channels: [thread, orphan] });
    expect(store.inActivity(message(121, thread.id, bob.id), "all")).toBe(true);
    expect(store.inActivity(message(122, orphan.id, bob.id), "all")).toBe(false);
  });
});

describe("RecordStore letting go of a category", () => {
  it("drops the caller's mute, fold, and level of a deleted category", () => {
    const store = bootstrapped();
    store.ingest({
      categoryMutes: [{ category: work.id, until: "2026-10-09T12:00:00Z" }],
      categoryCollapses: [{ category: work.id }],
      notificationSettings: [{ category: work.id, level: "all", channel: null, community: null }],
    });
    expect(store.categoryMute(work.id)).toBeDefined();
    expect(store.nextMuteEnd()).toBe(Date.parse("2026-10-09T12:00:00Z"));
    expect(store.collapsed(work.id)).toBe(true);
    expect(store.categoryNotificationLevel(work.id, aspen.id).own).toBe("all");
    store.applyEvent({ serverEvent: "category", type: "delete", id: work.id });
    expect(store.categoryMute(work.id)).toBeUndefined();
    expect(store.nextMuteEnd()).toBeNull();
    expect(store.collapsed(work.id)).toBe(false);
    expect(store.categoryNotificationLevel(work.id, aspen.id).own).toBeNull();
  });
});

describe("RecordStore ending a chosen presence by the clock", () => {
  it("leaves the caller's own status to the next read when a timed override runs out", () => {
    const store = bootstrapped();
    store.setChosenPresence({ presenceOverride: "away", until: "2026-10-09T12:00:00Z" });
    expect(store.me()?.onlineStatus).toBe("away");
    expect(store.expireChosenPresence(Date.parse("2026-10-09T11:59:59Z"))).toBe(false);
    expect(store.expireChosenPresence(Date.parse("2026-10-09T12:00:00Z"))).toBe(true);
    expect(store.chosenPresence()).toBeNull();
    expect(store.me()?.onlineStatus).toBe("away");
    store.applyStatuses([{ id: me.id, onlineStatus: "online" }]);
    expect(store.me()?.onlineStatus).toBe("online");
  });
});

describe("RecordStore over a long session", () => {
  /** Someone new, the `n`th the session hears of. */
  const person = (n: number): User => ({
    ...bob,
    id: id(1_000_000 + n),
    name: `person${String(n)}`,
    onlineStatus: "online",
  });
  /** A round of a busy session: everything that comes once per person heard of. */
  const round = (store: RecordStore, n: number) => {
    const who = person(n);
    store.applyEvent({ serverEvent: "user", type: "create", ...who });
    store.applyEvent({
      serverEvent: "userCommunity",
      type: "create",
      community: aspen.id,
      user: who.id,
      sortIndex: 0,
      roles: [],
      nickname: `nick${String(n)}`,
    });
    // A message no window holds, tagging the caller, which someone else reacts to.
    const said = { ...message(10_000 + n, dev.id, who.id) };
    store.applyEvent({
      serverEvent: "message",
      type: "create",
      ...said,
      mentions: { users: [me.id], roles: [], everyone: false },
    });
    store.applyEvent({
      serverEvent: "react",
      type: "create",
      messageId: said.id,
      emoji: "👍",
      userId: person(n + 1).id,
    });
    // Someone not held given a role, as events about members tell of people never read.
    store.applyEvent({
      serverEvent: "userCommunity",
      type: "update",
      community: birch.id,
      user: id(2_000_000 + n),
      roles: [id(3_000_000)],
    });
    if (n % 3 === 0) {
      store.applyEvent({
        serverEvent: "channel",
        type: "create",
        ...general,
        id: id(4_000_000 + n),
        name: `thread ${String(n)}`,
        ty: "thread",
        parentChannel: general.id,
      });
    }
    // What is read one at a time: a link, a refusal, an icon, whether someone is banned.
    store.ingest({
      linkedMessages: [{ id: id(5_000_000 + n), state: "unavailable", community: null }],
    });
    store.markMissing("user", id(6_000_000 + n));
    store.putIcon({ id: id(7_000_000 + n), mimeType: "image/webp", downloadUrl: "/icon" });
    store.setStandingBan(aspen.id, id(8_000_000 + n), null);
  };
  /** Rounds enough to pass every bound on what grows with the session, twice over. */
  const ROUNDS = 2 * Math.max(USERS_KEPT_MAX, UNREAD_TAGS_MAX, 3 * THREADS_KEPT_MAX);

  it("holds no more in a stretch three times as long as in the first", { timeout: 120_000 }, () => {
    const store = bootstrapped();
    // Someone shown throughout, whom nothing held names.
    const shown = person(-1);
    store.applyEvent({ serverEvent: "user", type: "create", ...shown });
    const unsubscribe = store.subscribe(`user:${shown.id}`, () => undefined);
    // The most held at once in each stretch, as passes letting things go come and go.
    let first = 0;
    for (let n = 0; n < ROUNDS; n++) {
      round(store, n);
      if (n % 50 === 0) {
        first = Math.max(first, store.heldSize());
      }
    }
    let later = 0;
    for (let n = ROUNDS; n < 4 * ROUNDS; n++) {
      round(store, n);
      if (n % 50 === 0) {
        later = Math.max(later, store.heldSize());
      }
    }
    expect(later).toBeLessThanOrEqual(first * 1.05);
    // Past the bounds: the earliest let go, but not who is shown, sampled, or named.
    expect(store.user(person(MEMBERS_SAMPLED_MAX + 1).id)).toBeUndefined();
    expect(store.user(shown.id)).toEqual(shown);
    expect(store.user(person(0).id)).toEqual(person(0));
    expect(store.members(aspen.id)).toHaveLength(MEMBERS_SAMPLED_MAX);
    const latest = 4 * ROUNDS - 1;
    expect(store.user(person(latest).id)).toEqual(person(latest));
    expect(store.channel(id(4_000_000))).toBeUndefined();
    expect(store.channel(id(4_000_000 + latest - (latest % 3)))).toBeDefined();
    // Unread tags outlive the messages: the newest are remembered by id.
    expect(store.message(message(10_000 + latest - UNREAD_TAGS_MAX / 2).id)).toBeUndefined();
    expect(store.unreadTagIn(message(10_000 + latest - UNREAD_TAGS_MAX / 2).id)).toBe(dev.id);
    expect(store.unreadTagIn(message(10_000).id)).toBeUndefined();
    expect(store.memberRoles(birch.id, id(2_000_000))).toBeUndefined();
    unsubscribe();
  });

  it("keeps a thread something shows, follows, or a held message starts", () => {
    const store = bootstrapped();
    const thread = (n: number): Channel => ({
      ...general,
      id: id(4_000_000 + n),
      ty: "thread",
      parentChannel: general.id,
    });
    store.applyEvent({ serverEvent: "channel", type: "create", ...thread(0) });
    store.applyEvent({ serverEvent: "channel", type: "create", ...thread(1) });
    store.applyEvent({ serverEvent: "channel", type: "create", ...thread(2) });
    const unsubscribe = store.subscribe(`channel:${thread(0).id}`, () => undefined);
    store.replaceFollows([thread(1).id]);
    store.replaceWindow(general.id, [{ ...message(1), thread: thread(2).id }], {
      hasOlder: false,
      atLatest: true,
    });
    for (let n = 3; n < 2 * THREADS_KEPT_MAX; n++) {
      store.applyEvent({ serverEvent: "channel", type: "create", ...thread(n) });
    }
    expect(store.channel(thread(0).id)).toBeDefined();
    expect(store.channel(thread(1).id)).toBeDefined();
    expect(store.channel(thread(2).id)).toBeDefined();
    expect(store.channel(thread(3).id)).toBeUndefined();
    // Let go, not removed: the server never said it went.
    expect(store.channelRemoved(thread(3).id)).toBe(false);
    unsubscribe();
  });
});
