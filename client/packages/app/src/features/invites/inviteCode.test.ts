import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { namedInvite, parseInvite } from "./inviteCode";

/**
 * The shared vectors of pasted invites, which the GPUI client's join form reads alike
 * (`client/gpui/markup/tests/vectors.rs`).
 */
interface PastedFile {
  hosts: { home: string[] };
  vectors: {
    name: string;
    input: string;
    home?: string[];
    invite: { code: string; domain: string | null } | null;
  }[];
}

const pasted = JSON.parse(
  readFileSync(
    join(
      dirname(fileURLToPath(import.meta.url)),
      "../../../../../../spec/markup/pasted_invites.json",
    ),
    "utf8",
  ),
) as PastedFile;

describe("parseInvite", () => {
  it.each(pasted.vectors)("reads what the vector says: $name", ({ input, home, invite }) => {
    expect(parseInvite(input, home ?? pasted.hosts.home)).toEqual(invite);
  });
});

describe("namedInvite", () => {
  it("is an invite link that names its deployment itself", () => {
    const at = { code: "abc123", domain: "b.example" };
    expect(namedInvite("https://a.example/invite/abc123?at=b.example")).toEqual(at);
    expect(namedInvite("https://a.example/at/b.example/invite/abc123")).toEqual(at);
    expect(namedInvite("aspen://app/invite/abc123?at=b.example")).toEqual(at);
  });

  it("is not a link that only has an invite's path, nor a bare code", () => {
    expect(namedInvite("https://discord.example/invite/abc123")).toBeNull();
    expect(namedInvite("https://a.example/invite/abc123?at=")).toBeNull();
    expect(namedInvite("https://a.example/watch?v=/invite/abc123&at=b.example")).toBeNull();
    expect(namedInvite("abc123")).toBeNull();
  });
});
