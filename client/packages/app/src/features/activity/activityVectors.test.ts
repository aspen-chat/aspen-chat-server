import type { ActivityView } from "@aspen/protocol";
import { describe, expect, it } from "vitest";
import vectors from "../../../../../../spec/activity_vectors.json";
import { ACTIVITY_TAB, ACTIVITY_TABS, NO_COMMUNITY, hiddenKey, readFilter, shows } from "./filter";
import type { FeedPart } from "./filter";
import { foldThreads } from "./threads";
import { unreadEntries } from "./unread";

const reply = (message: { id: string; channelId: string }) => ({ ...message, timestamp: "" });

describe("the activity feed's decisions both clients make", () => {
  it("stands its tabs in order, opening on the first", () => {
    expect(ACTIVITY_TABS).toEqual(vectors.tabs);
    expect(ACTIVITY_TAB.fallback).toBe(vectors.tabs[0]);
    expect(NO_COMMUNITY).toBe(vectors.noCommunity);
  });

  it.each(vectors.hiddenKeys)("remembers $key", ({ part, key }) => {
    expect(hiddenKey(part as FeedPart)).toBe(key);
  });

  it.each(vectors.readFilter)("asks for $name", (vector) => {
    const { hidden, domain, communities, expected } = vector;
    const view = "view" in vector ? (vector.view as ActivityView) : undefined;
    expect(readFilter(new Set(hidden), domain, communities, view)).toEqual(expected);
  });

  it.each(vectors.shows)("shows what is not hidden ($expected)", (vector) => {
    const { hidden, domain, community, expected } = vector;
    expect(shows(new Set(hidden), domain, community)).toBe(expected);
  });

  it.each(vectors.unreadEntries)("lists $name", ({ channels, threads, expected }) => {
    expect(
      unreadEntries(
        channels,
        threads.map((feed) => ({ ...feed, messages: feed.messages.map(reply) })),
      ),
    ).toEqual(expected);
  });

  it.each(vectors.foldThreads)("folds $name", ({ threads, messages, expected }) => {
    const folded = foldThreads(
      messages.map((message) => ({ key: message.key, message })),
      (key, channelId) => threads.includes(`${key}/${channelId}`),
    );
    expect(
      folded.map((entry) => ({ key: entry.key, id: entry.message.id, thread: entry.thread })),
    ).toEqual(expected);
  });
});
