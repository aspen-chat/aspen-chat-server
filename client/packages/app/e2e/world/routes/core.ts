import type { Schemas } from "@aspen/protocol";
import { signedIn } from "../../stubs";
import {
  archive,
  channels,
  community,
  customEmojiIcon,
  customEmojiId,
  customEmojiName,
  dm,
  dmRecord,
  farMember,
  freshId,
  general,
  helper,
  iconRecord,
  inviteCode,
  me,
  message,
  messageId,
  minutesAgo,
  organiserRole,
  planning,
  reactedId,
  roles,
  user,
  users,
  bob,
  communityReadStates,
  generalMessages,
  threadReplies,
} from "../fixtures";
import { type Asked, type WorldRoute, listed, paged, reply } from "../reply";

/** The routes of signing in, the community and its channels, messages, emoji, bots, bans, blocks, plugins, muting, notifications, and invites. */
export function coreRoutes({
  route,
  request,
  url,
  path,
  publish,
  blocks,
  bans,
}: Asked): WorldRoute[] {
  return [
    [
      "GET",
      /^\/auth\/methods$/,
      () => ({
        passkeys: null,
        twoFactorRequired: false,
        registrationInviteRequired: false,
        federationDomain: null,
        protocol: { version: 1, minimum: 1, capabilities: [] },
        software: { name: "aspen", version: "0.1.0" },
        push: null,
      }),
    ],
    ["POST", /^\/auth\/login$/, () => JSON.parse(signedIn()) as unknown],
    [
      "POST",
      /^\/auth\/token-refresh$/,
      () => ({ sessionToken: "s", sessionTokenExpires: minutesAgo(-60) }),
    ],
    ["GET", /^\/users\/@me$/, () => users[0]],
    [
      "GET",
      /^\/users\/@me\/communities$/,
      () => ({
        // Bob owns the community; the signed-in user organises it, managing everything but
        // other people's messages.
        data: [{ id: community, name: "Family", icon: null, owner: bob, defaultChannel: general }],
        included: {
          channels,
          roles,
          channelOverrides: [],
          categoryOverrides: [],
          categories: [
            { id: planning, community, name: "Planning", sortIndex: 0 },
            { id: archive, community, name: "Archive", sortIndex: 1 },
          ],
          users,
          userCommunities: [
            { community, user: me, sortIndex: 0, roles: [organiserRole] },
            { community, user: bob, sortIndex: 1, roles: [] },
            { community, user: helper, sortIndex: null, roles: [] },
          ],
          voiceSessions: [],
          voiceParticipants: [],
          readStates: communityReadStates,
          customEmoji: [
            {
              id: customEmojiId,
              community,
              name: customEmojiName,
              icon: customEmojiIcon,
              createdBy: bob,
            },
          ],
        },
      }),
    ],
    // Icons: the emoji's picture, and the two-phase upload of a new one, whose bytes go to a
    // path under the API the world answers too.
    ["GET", /^\/icons\/[^/]+$/, () => iconRecord(path.split("/")[2] ?? "")],
    [
      "POST",
      /^\/icons$/,
      () =>
        reply(
          {
            id: freshId(),
            uploadUrl: `${url.origin}/api/v1/uploads/icon`,
            expiresAt: new Date(Date.now() + 600_000).toISOString(),
          },
          201,
        ),
    ],
    ["PUT", /^\/uploads\/icon$/, () => reply({}, 200)],
    ["POST", /^\/icons\/[^/]+\/confirm$/, () => iconRecord(path.split("/")[2] ?? "")],
    // The community's emoji: adding, renaming, and removing answer as the server does, and
    // tell everyone by event.
    [
      "POST",
      new RegExp(`^/communities/${community}/emoji$`),
      () => {
        const request = route.request().postDataJSON() as { name: string; icon: string };
        const record = {
          id: freshId(),
          community,
          name: request.name,
          icon: request.icon,
          createdBy: me,
        };
        publish({ serverEvent: "customEmoji", type: "create", ...record });
        return reply(record, 201);
      },
    ],
    [
      "PATCH",
      /^\/emoji\/[^/]+$/,
      () => {
        const id = path.split("/")[2] ?? "";
        const request = route.request().postDataJSON() as { name?: string };
        publish({
          serverEvent: "customEmoji",
          type: "update",
          id,
          ...(request.name === undefined ? {} : { name: request.name }),
        });
        return reply(
          {
            id,
            community,
            name: request.name ?? customEmojiName,
            icon: customEmojiIcon,
            createdBy: bob,
          },
          200,
        );
      },
    ],
    [
      "DELETE",
      /^\/emoji\/[^/]+$/,
      () => {
        publish({ serverEvent: "customEmoji", type: "delete", id: path.split("/")[2] ?? "" });
        return reply(null, 204);
      },
    ],
    [
      "GET",
      /^\/users\/@me\/dms$/,
      () => ({
        data: [dmRecord],
        included: {
          users,
          readStates: [
            { channel: dm, lastRead: messageId(1), lastMessage: messageId(220), mentions: 0 },
          ],
        },
        nextCursor: null,
      }),
    ],
    ["PUT", /^\/channels\/[^/]+\/read-states\/@me$/, () => reply(null, 204)],
    ["PUT", /^\/users\/@me\/read-states$/, () => reply(null, 204)],
    ["GET", /^\/channels\/[^/]+\/pins$/, () => listed([])],
    // A member search: everyone in the world whose name holds what was typed, Dana included,
    // though she is not in the member sample, a page at a time.
    [
      "GET",
      new RegExp(`^/communities/${community}/members$`),
      () => {
        const name = (url.searchParams.get("filter[name]") ?? "").toLowerCase();
        const found = paged(
          [...users, farMember].filter((u) =>
            [u.name, u.displayName ?? ""].some((n) => n.toLowerCase().includes(name)),
          ),
          url,
          100,
        );
        return {
          ...found,
          included: {
            userCommunities: found.data.map((u) => ({
              community,
              user: u.id,
              sortIndex: 0,
              roles: u.id === me ? [organiserRole] : [],
            })),
          },
        };
      },
    ],
    // Everyone who reacted with an emoji, a page at a time.
    [
      "GET",
      new RegExp(`^/messages/${reactedId}/reactions/[^/]+$`),
      () => paged(path.endsWith("👍") ? [users[0], users[1]] : [users[1]], url, 50),
    ],
    // Reacting answers with the reaction, which the app applies as its event.
    [
      "PUT",
      /^\/messages\/[^/]+\/reactions\/[^/]+\/@me$/,
      () => {
        const [, , messageId = "", , emoji = ""] = path.split("/");
        return reply({ emoji: decodeURIComponent(emoji), messageId, userId: me }, 201);
      },
    ],
    // Taking a reaction back answers with nothing, which the app applies as its event.
    ["DELETE", /^\/messages\/[^/]+\/reactions\/[^/]+\/@me$/, () => reply(null, 204)],
    // The caller reacts with 🎉 most lately and 👍 most of all: the quick reactions take those
    // two first and the defaults after them.
    [
      "GET",
      /^\/users\/@me\/frequent-emoji$/,
      () =>
        listed([
          { emoji: "🎉", recentUses: 4, uses: 9 },
          { emoji: "👍", recentUses: 0, uses: 20 },
        ]),
    ],
    // Folding a category answers as the server does, and tells the caller's devices by event.
    [
      "PUT",
      /^\/categories\/[^/]+\/collapses\/@me$/,
      () => {
        const category = path.split("/")[2] ?? "";
        publish({
          serverEvent: "categoryCollapseChanged",
          categories: [category],
          collapsed: true,
        });
        return reply({ category }, 201);
      },
    ],
    [
      "DELETE",
      /^\/categories\/[^/]+\/collapses\/@me$/,
      () => {
        const category = path.split("/")[2] ?? "";
        publish({
          serverEvent: "categoryCollapseChanged",
          categories: [category],
          collapsed: false,
        });
        return reply(null, 204);
      },
    ],
    // A community's categories all at once: the world's two.
    [
      "PUT",
      /^\/communities\/[^/]+\/category-collapses\/@me$/,
      () => {
        publish({
          serverEvent: "categoryCollapseChanged",
          categories: [planning, archive],
          collapsed: true,
        });
        return reply({ categories: [planning, archive] }, 200);
      },
    ],
    [
      "DELETE",
      /^\/communities\/[^/]+\/category-collapses\/@me$/,
      () => {
        publish({
          serverEvent: "categoryCollapseChanged",
          categories: [planning, archive],
          collapsed: false,
        });
        return reply(null, 204);
      },
    ],
    // Arranging and renaming: a patch answers with the record changed and tells of it by
    // event, as does making a category or deleting one.
    [
      "PATCH",
      /^\/categories\/[^/]+$/,
      () => {
        const id = path.split("/")[2] ?? "";
        const patch = route.request().postDataJSON() as { name?: string; sortIndex?: number };
        publish({ serverEvent: "category", type: "update", id, ...patch });
        return { id, community, name: "Planning", sortIndex: 0, ...patch };
      },
    ],
    [
      "DELETE",
      /^\/categories\/[^/]+$/,
      () => {
        publish({ serverEvent: "category", type: "delete", id: path.split("/")[2] ?? "" });
        return reply(null, 204);
      },
    ],
    [
      "POST",
      new RegExp(`^/communities/${community}/categories$`),
      () => {
        const request = route.request().postDataJSON() as { name: string; sortIndex: number };
        const record = { id: freshId(), community, ...request };
        publish({ serverEvent: "category", type: "create", ...record });
        return reply(record, 201);
      },
    ],
    [
      "PATCH",
      /^\/channels\/[^/]+$/,
      () => {
        const channel = channels.find((c) => c.id === path.split("/")[2]);
        const patch = route.request().postDataJSON() as Schemas["ChannelUpdateRequest"];
        publish({ serverEvent: "channel", type: "update", id: path.split("/")[2] ?? "", ...patch });
        return channel === undefined ? undefined : { ...channel, ...patch };
      },
    ],
    // Posting answers with the message as the server would record it, tagging the people of
    // the world it names, and, for a reply, the author of what it answers unless told not to.
    [
      "POST",
      /^\/channels\/[^/]+\/messages$/,
      () => {
        const { content, replyTo, tagReplied } = request.postDataJSON() as {
          content: string;
          replyTo?: string;
          tagReplied?: boolean;
        };
        const tagged = users.filter((u) => content.includes(`<@${u.id}>`)).map((u) => u.id);
        const original = [...generalMessages, ...threadReplies].find((m) => m.id === replyTo);
        const answered = original?.author;
        if (answered !== undefined && answered !== me && tagReplied !== false) {
          tagged.unshift(answered);
        }
        return reply(
          message(990, me, content, 0, {
            channelId: path.split("/")[2] ?? general,
            mentions: { users: [...new Set(tagged)], roles: [], everyone: false },
            replyTo: replyTo ?? null,
          }),
          201,
        );
      },
    ],
    // Kate's bots: Helper, and whatever she makes, each answered as the server does. Nothing is
    // kept between requests; the app takes its records from the answers.
    ["GET", /^\/users\/@me\/bots$/, () => listed(users.filter((u) => u.botOwner === me))],
    [
      "POST",
      /^\/users\/@me\/bots$/,
      () => {
        const { name, displayName } = request.postDataJSON() as {
          name: string;
          displayName: string | null;
        };
        const bot = {
          ...user(`0190f0a0-0000-7000-8000-${String(Date.now()).slice(-12)}`, name, displayName),
          bot: true,
          botOwner: me,
        };
        return reply({ bot, token: "aspenbot_example" }, 201);
      },
    ],
    ["POST", /^\/bots\/[^/]+\/token$/, () => ({ token: "aspenbot_another" })],
    [
      "PATCH",
      /^\/bots\/[^/]+$/,
      () => {
        const bot = users.find((u) => u.id === path.split("/")[2]);
        const { public: botPublic } = request.postDataJSON() as { public: boolean };
        return bot === undefined ? undefined : { ...bot, botPublic };
      },
    ],
    // Bans: the standing list, banning (which ends the membership and tells everyone), and
    // lifting.
    [
      "GET",
      new RegExp(`^/communities/${community}/bans$`),
      () => paged(Array.from(bans.values()), url, 100),
    ],
    [
      "PUT",
      new RegExp(`^/communities/${community}/bans/[^/]+$`),
      () => {
        const user = path.split("/").pop() ?? "";
        const request = route.request().postDataJSON() as {
          reason?: string;
          durationSeconds?: number;
          deleteMessagesSeconds?: number;
        };
        const ban = {
          community,
          user,
          reason: request.reason ?? null,
          until:
            request.durationSeconds === undefined
              ? null
              : new Date(Date.now() + request.durationSeconds * 1000).toISOString(),
          bannedBy: me,
          bannedAt: new Date().toISOString(),
        };
        const replaced = bans.has(user);
        bans.set(user, ban);
        publish({ serverEvent: "userCommunity", type: "delete", community, user });
        publish({ serverEvent: "communityBan", type: "create", ...ban });
        return reply({ ban, deletedMessages: 0 }, replaced ? 200 : 201);
      },
    ],
    [
      "DELETE",
      new RegExp(`^/communities/${community}/bans/[^/]+$`),
      () => {
        const user = path.split("/").pop() ?? "";
        bans.delete(user);
        publish({ serverEvent: "communityBan", type: "delete", community, user });
        return reply(null, 204);
      },
    ],
    [
      "PUT",
      new RegExp(`^/communities/${community}/members/[^/@][^/]*$`),
      () => reply({ community, user: path.split("/").pop(), sortIndex: null, roles: [] }, 201),
    ],
    // The deployment runs no plugins, and they say nothing about anyone; `plugins.spec.ts`
    // answers these itself.
    ["GET", /^\/plugins$/, () => listed([])],
    // Nothing of the caller's is held for its previews.
    ["GET", /^\/users\/@me\/held-messages$/, () => paged([], url, 100)],
    // Nor is anything scheduled for later; `scheduledMessages.spec.ts` answers these itself.
    ["GET", /^\/users\/@me\/scheduled-messages$/, () => listed([])],
    ["GET", /^\/users\/[^/]+\/annotations$/, () => listed([])],
    // Blocking answers as the server does, and tells the caller's devices by event.
    [
      "GET",
      /^\/users\/@me\/blocks$/,
      () => ({
        data: Array.from(blocks, (user) => ({ user, createdAt: minutesAgo(1) })),
        included: { users: users.filter((u) => blocks.has(u.id)) },
      }),
    ],
    [
      "PUT",
      /^\/users\/@me\/blocks\/[^/]+$/,
      () => {
        const user = path.split("/").pop() ?? "";
        blocks.add(user);
        publish({ serverEvent: "userBlockChanged", user, blocked: true });
        return reply({ user, createdAt: minutesAgo(0) }, 201);
      },
    ],
    [
      "DELETE",
      /^\/users\/@me\/blocks\/[^/]+$/,
      () => {
        const user = path.split("/").pop() ?? "";
        blocks.delete(user);
        publish({ serverEvent: "userBlockChanged", user, blocked: false });
        return reply(null, 204);
      },
    ],
    // A chosen presence starts unset, and answers as the server does, by event too.
    ["GET", /^\/users\/@me\/presence-override$/, () => ({ presenceOverride: null, until: null })],
    [
      "PUT",
      /^\/users\/@me\/presence-override$/,
      () => {
        const { presenceOverride, durationSeconds } = request.postDataJSON() as {
          presenceOverride: Schemas["PresenceOverride"] | null;
          durationSeconds: number | null;
        };
        const until =
          durationSeconds === null
            ? null
            : new Date(Date.now() + durationSeconds * 1000).toISOString();
        publish({ serverEvent: "presenceOverrideChanged", presenceOverride, until });
        return reply({ presenceOverride, until }, 201);
      },
    ],
    [
      "DELETE",
      /^\/users\/@me\/presence-override$/,
      () => {
        publish({ serverEvent: "presenceOverrideChanged", presenceOverride: null, until: null });
        return reply(null, 204);
      },
    ],
    // Muting, a channel or a category, and keeping a channel unmuted, answers as the server
    // does, and tells the caller's devices by event.
    [
      "PUT",
      /^\/(channels|categories)\/[^/]+\/mutes\/@me$/,
      () => {
        const [, kind, id = ""] = path.split("/");
        const body = request.postDataJSON() as {
          durationSeconds?: number | null;
          muted?: boolean;
        };
        const durationSeconds = body.durationSeconds ?? null;
        const until =
          durationSeconds === null
            ? null
            : new Date(Date.now() + durationSeconds * 1000).toISOString();
        if (kind === "categories") {
          publish({ serverEvent: "categoryMuteChanged", category: id, muted: true, until });
          return reply({ category: id, until }, 201);
        }
        const muted = body.muted ?? true;
        publish({ serverEvent: "channelMuteChanged", channel: id, muted, until });
        return reply({ channel: id, until, muted }, 201);
      },
    ],
    [
      "PUT",
      /^\/(channels|categories|communities)\/[^/]+\/notification-settings\/@me$/,
      () => {
        const [, kind, id] = path.split("/");
        const { level } = request.postDataJSON() as { level: Schemas["NotificationLevel"] | null };
        const setting = {
          community: kind === "communities" ? (id ?? null) : null,
          category: kind === "categories" ? (id ?? null) : null,
          channel: kind === "channels" ? (id ?? null) : null,
          level,
        };
        publish({ serverEvent: "notificationSettingChanged", ...setting });
        return reply(setting, 201);
      },
    ],
    [
      "DELETE",
      /^\/(channels|categories|communities)\/[^/]+\/notification-settings\/@me$/,
      () => {
        const [, kind, id] = path.split("/");
        publish({
          serverEvent: "notificationSettingChanged",
          community: kind === "communities" ? (id ?? null) : null,
          category: kind === "categories" ? (id ?? null) : null,
          channel: kind === "channels" ? (id ?? null) : null,
          level: null,
        });
        return reply(null, 204);
      },
    ],
    [
      "DELETE",
      /^\/(channels|categories)\/[^/]+\/mutes\/@me$/,
      () => {
        const [, kind, id = ""] = path.split("/");
        publish(
          kind === "categories"
            ? { serverEvent: "categoryMuteChanged", category: id, muted: false, until: null }
            : { serverEvent: "channelMuteChanged", channel: id, muted: null, until: null },
        );
        return reply(null, 204);
      },
    ],
    [
      "GET",
      new RegExp(`^/invites/${inviteCode}$`),
      () => ({
        data: {
          code: inviteCode,
          community,
          createdAt: minutesAgo(60),
          createdBy: me,
          expiresAt: null,
        },
        included: {
          communities: [
            { id: community, name: "Family", icon: null, owner: bob, defaultChannel: general },
          ],
        },
      }),
    ],
    [
      "GET",
      new RegExp(`^/communities/${community}/invites$`),
      () =>
        paged(
          [
            {
              code: inviteCode,
              community,
              createdAt: minutesAgo(60),
              createdBy: me,
              expiresAt: null,
            },
          ],
          url,
          100,
        ),
    ],
  ];
}
