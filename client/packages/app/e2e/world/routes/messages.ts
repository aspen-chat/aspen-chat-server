import { compareIds } from "../../../../protocol/src/order";
import {
  dm,
  dmMessages,
  dmRecord,
  freshId,
  me,
  general,
  generalMessages,
  generalPage,
  lunchPoll,
  messageId,
  minutesAgo,
  reactedId,
  reactionSummaries,
  searchMessages,
  thread,
  threadRecord,
  threadReplies,
  users,
} from "../fixtures";
import { type Asked, type WorldRoute, listed, reply } from "../reply";

/** The routes of message search and history, the thread, Bob's poll, and the caller's preferences and presence. */
export function messageRoutes({
  request,
  url,
  path,
  poll,
  publish,
  personal,
}: Asked): WorldRoute[] {
  const { saves, follows } = personal;
  const everyMessage = [...generalMessages, ...threadReplies, ...dmMessages];
  return [
    // Saving and following answer as the server does, and tell the caller's devices by event.
    [
      "GET",
      /^\/users\/@me\/saved-messages$/,
      () =>
        listed(
          Array.from(saves, ([message, id]) => ({ id, message })).sort((a, b) =>
            b.id.localeCompare(a.id),
          ),
        ),
    ],
    [
      "GET",
      /^\/users\/@me\/saved-messages\/messages$/,
      () => ({
        data: Array.from(saves, ([message, id]) => ({ id, message }))
          .sort((a, b) => b.id.localeCompare(a.id))
          .flatMap(({ message }) => everyMessage.filter((m) => m.id === message)),
        included: { users, channels: [threadRecord] },
        nextCursor: null,
      }),
    ],
    [
      "PUT",
      /^\/users\/@me\/saved-messages\/[^/]+$/,
      () => {
        const message = path.split("/").pop() ?? "";
        const id = saves.get(message) ?? freshId();
        const made = !saves.has(message);
        saves.set(message, id);
        publish({ serverEvent: "savedMessageChanged", message, saved: id });
        return reply({ id, message }, made ? 201 : 200);
      },
    ],
    [
      "DELETE",
      /^\/users\/@me\/saved-messages\/[^/]+$/,
      () => {
        const message = path.split("/").pop() ?? "";
        if (saves.delete(message)) {
          publish({ serverEvent: "savedMessageChanged", message, saved: null });
        }
        return reply(null, 204);
      },
    ],
    [
      "GET",
      /^\/users\/@me\/thread-follows$/,
      () =>
        listed(
          Array.from(follows, (followed) => ({ thread: followed, followedAt: minutesAgo(1) })),
        ),
    ],
    [
      "PUT",
      /^\/channels\/[^/]+\/follows\/@me$/,
      () => {
        const followed = path.split("/")[2] ?? "";
        follows.add(followed);
        publish({ serverEvent: "threadFollowChanged", thread: followed, following: true });
        return reply({ thread: followed, followedAt: minutesAgo(0) }, 201);
      },
    ],
    [
      "DELETE",
      /^\/channels\/[^/]+\/follows\/@me$/,
      () => {
        const followed = path.split("/")[2] ?? "";
        follows.delete(followed);
        publish({ serverEvent: "threadFollowChanged", thread: followed, following: false });
        return reply(null, 204);
      },
    ],
    // The feed holds Bob's DMs, and his replies in the thread once the caller follows it; its
    // views hold the DMs (whose one message tags the caller), those replies, or both with the
    // general channel's messages.
    [
      "GET",
      /^\/users\/@me\/activity$/,
      () => {
        const view = url.searchParams.get("filter[view]");
        const dms = url.searchParams.get("filter[dms]") === "false" ? [] : dmMessages;
        const replies = follows.has(thread) ? threadReplies : [];
        const held =
          view === "mentions" || view === "dms"
            ? dms
            : view === "threads"
              ? replies
              : view === "all"
                ? [...dms, ...generalMessages, ...threadReplies]
                : [...dms, ...replies];
        return {
          data: held.filter((m) => m.author !== me).sort((a, b) => compareIds(b.id, a.id)),
          included: { users, channels: [threadRecord, dmRecord] },
          nextCursor: null,
        };
      },
    ],
    ["GET", /^\/messages$/, () => searchMessages(url)],
    ["GET", /^\/users\/@me\/preferences$/, () => ({ values: {}, updatedAt: minutesAgo(600) })],
    [
      "PATCH",
      /^\/users\/@me\/preferences$/,
      () => ({ values: request.postDataJSON() as unknown, updatedAt: minutesAgo(0) }),
    ],
    [
      "GET",
      /^\/users\/statuses$/,
      () => listed(users.map((u) => ({ id: u.id, onlineStatus: "online" }))),
    ],
    [
      "GET",
      new RegExp(`^/channels/${general}/messages$`),
      () => {
        const { messages, moreBefore, moreAfter } = generalPage(url);
        return {
          data: messages,
          included: {
            users,
            channels: [threadRecord],
            messages: [threadReplies[1]],
            reactions: messages.some((m) => m.id === reactedId) ? reactionSummaries : [],
          },
          moreBefore,
          moreAfter,
        };
      },
    ],
    // The other channels' windows hold every message they have.
    [
      "GET",
      new RegExp(`^/channels/${thread}/messages$`),
      () => ({
        data: [...threadReplies].reverse(),
        included: { users },
        moreBefore: false,
        moreAfter: false,
      }),
    ],
    [
      "GET",
      new RegExp(`^/channels/${dm}/messages$`),
      () => ({ data: dmMessages, included: { users }, moreBefore: false, moreAfter: false }),
    ],
    [
      "GET",
      /^\/channels\/[^/]+\/messages$/,
      () => ({ data: [], included: { users }, moreBefore: false, moreAfter: false }),
    ],
    ["GET", new RegExp(`^/channels/${thread}$`), () => threadRecord],
    ["GET", new RegExp(`^/polls/${lunchPoll}$`), poll.read],
    [
      "GET",
      new RegExp(`^/polls/${lunchPoll}/votes/\\d+$`),
      () => poll.voters(Number(path.split("/").pop()), url),
    ],
    [
      "POST",
      new RegExp(`^/polls/${lunchPoll}/write-ins$`),
      () => poll.writeIn((request.postDataJSON() as { label: string }).label),
    ],
    [
      "DELETE",
      new RegExp(`^/polls/${lunchPoll}/write-ins/\\d+$`),
      () => poll.remove(Number(path.split("/").pop())),
    ],
    [
      "GET",
      new RegExp(`^/messages/${messageId(203)}$`),
      () => ({
        data: generalMessages.find((m) => m.id === messageId(203)),
        included: { users, channels: [threadRecord], attachments: [], polls: [], pollVotes: [] },
      }),
    ],
  ];
}
