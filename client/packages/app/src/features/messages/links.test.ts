import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { channelUrl, communityUrl, messageUrl } from "@/features/messages/links";
import { parseSelfLink } from "@/features/messages/selfLinks";

const c = "01a0da3e-2ad1-71c3-9f7a-c8e1c917695f";
const ch = "01a0da3e-2ad6-7371-aa93-f00b2c6d541e";
const msg = "01a0dbf0-e813-7371-9e7c-86ae12110432";

describe("message links", () => {
  it("are read back as they are made, in a community and in a DM", () => {
    const hosts = { home: ["chat.example", "localhost:8000"], foreign: [] };
    expect(parseSelfLink(messageUrl("https://chat.example", c, ch, msg), hosts)).toEqual({
      domain: null,
      route: { kind: "message", community: c, channel: ch, message: msg },
    });
    expect(parseSelfLink(messageUrl("http://localhost:8000/", null, ch, msg), hosts)).toEqual({
      domain: null,
      route: { kind: "message", community: null, channel: ch, message: msg },
    });
  });
});

describe("channel and community links", () => {
  it("are read back as they are made", () => {
    const hosts = { home: ["chat.example"], foreign: [] };
    expect(parseSelfLink(channelUrl("https://chat.example", c, ch), hosts)).toEqual({
      domain: null,
      route: { kind: "channel", community: c, channel: ch },
    });
    expect(parseSelfLink(channelUrl("https://chat.example", null, ch), hosts)).toEqual({
      domain: null,
      route: { kind: "channel", community: null, channel: ch },
    });
    expect(parseSelfLink(communityUrl("https://chat.example", c), hosts)).toEqual({
      domain: null,
      route: { kind: "community", community: c },
    });
  });
});

/** A case of `spec/markup/share_links.json`, whose `description` says what each field holds. */
interface ShareLinkCase {
  readonly name: string;
  readonly base: string;
  readonly community: string | null;
  readonly channel: string | null;
  readonly message: string | null;
  readonly url: string;
}

// The GPUI client makes the same links (`client/gpui/markup/tests/vectors.rs` runs these too).
const shareLinks = JSON.parse(
  readFileSync(
    join(dirname(fileURLToPath(import.meta.url)), "../../../../../../spec/markup/share_links.json"),
    "utf8",
  ),
) as { vectors: ShareLinkCase[] };

/** The link a case names: a message's, else a channel's, else a community's. */
function made({ name, base, community, channel, message }: ShareLinkCase): string {
  if (channel !== null) {
    return message === null
      ? channelUrl(base, community, channel)
      : messageUrl(base, community, channel, message);
  }
  if (community === null || message !== null) {
    throw new Error(`${name}: a case names a channel, or a community alone`);
  }
  return communityUrl(base, community);
}

describe("the shared links' vectors", () => {
  it.each(shareLinks.vectors.map((vector) => [vector.name, vector] as const))("%s", (_, vector) => {
    expect(made(vector)).toBe(vector.url);
  });
});
