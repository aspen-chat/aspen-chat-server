import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { deviceLinkPath, parseAspenLink, type AspenLink } from "./aspenLinks";

/**
 * The shared vectors of links to the app, which the GPUI client reads alike
 * (`client/gpui/core/src/route.rs`).
 */
interface LinksFile {
  hosts: { home: string[] };
  vectors: { name: string; input: string; link: AspenLink | null }[];
}

const links = JSON.parse(
  readFileSync(
    join(dirname(fileURLToPath(import.meta.url)), "../../../../../../spec/markup/aspen_links.json"),
    "utf8",
  ),
) as LinksFile;

const ID = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-abcde";

describe("parseAspenLink", () => {
  it.each(links.vectors)("reads what the vector says: $name", ({ input, link }) => {
    expect(parseAspenLink(input, links.hosts.home)).toEqual(link);
  });

  it("reads the sign-in code deviceLinkPath writes", () => {
    expect(
      parseAspenLink(`aspen://app${deviceLinkPath("https://api.example.org", ID)}`, []),
    ).toEqual({ kind: "deviceLink", server: "https://api.example.org", id: ID });
  });
});
