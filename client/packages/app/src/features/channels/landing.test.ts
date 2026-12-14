import type { Channel, ChannelType, Community } from "@aspen/protocol";
import { describe, expect, it } from "vitest";
import vectors from "../../../../../../spec/landing_vectors.json";
import { landingChannel } from "./landing";

const channel = (id: string, ty: ChannelType): Channel => ({
  id,
  community: "community",
  name: id,
  ty,
  sortIndex: 0,
  recipients: [],
  replyCount: 0,
  lastReplyAt: null,
  parentCategory: null,
  parentChannel: null,
  pluginType: null,
  starterMessage: null,
});

const community = (defaultChannel: string | null): Community => ({
  id: "community",
  name: "Community",
  defaultChannel,
  icon: null,
  owner: null,
});

describe("landingChannel", () => {
  it.each(vectors.cases)("$name", (vector) => {
    const channels = vector.channels.map((c) => channel(c.id, c.ty as ChannelType));
    const held = vector.community === null ? undefined : community(vector.community.defaultChannel);
    expect(landingChannel(held, channels)?.id ?? null).toBe(vector.landing);
  });
});
