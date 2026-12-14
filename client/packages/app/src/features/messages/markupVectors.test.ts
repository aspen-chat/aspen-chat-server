// The shared vectors in `spec/markup/`, which the GPUI client's reading of a message runs too
// (`client/gpui/markup/tests/vectors.rs`), so the two read every message alike. `trees.json`
// holds message texts and the syntax tree `Markdown` draws from each, written in the form its
// `description` gives; `link_targets.json` holds links and what `MessageLink` makes of each;
// `spoilers.json` holds message texts with their spoilers written out and the links they hide.
//
// The answers are this client's own: run with `ASPEN_WRITE_MARKUP_VECTORS=1` set, this
// writes each case's answer into its file instead of comparing, which is how a new case gets
// its answer. Read what it wrote before committing it.

import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import type { Nodes, Root } from "mdast";
import remarkParse from "remark-parse";
import { unified } from "unified";
import { describe, expect, it } from "vitest";
import { namedInvite } from "@/features/invites/inviteCode";
import { messageLinkUrl } from "@/features/layout/safeUrl";
import { maskSpoilers } from "@/features/messages/maskSpoilers";
import { MARKDOWN_REMARK_PLUGINS } from "@/features/messages/remarkPipeline";
import { opensTooDeeply } from "@/features/messages/markdownLimits";
import { parseSelfLink, type KnownHosts } from "@/features/messages/selfLinks";
import { spoileredLinks } from "@/features/messages/spoileredLinks";

type Json = null | boolean | number | string | Json[] | JsonObject;
// An interface, since a type alias of `Record<string, Json>` would refer to itself.
interface JsonObject {
  [key: string]: Json;
}

const SPEC = join(dirname(fileURLToPath(import.meta.url)), "../../../../../../spec/markup");
const WRITE = process.env.ASPEN_WRITE_MARKUP_VECTORS === "1";

const processor = unified().use(remarkParse).use(MARKDOWN_REMARK_PLUGINS);

/**
 * What `Markdown` draws `content` from, as the vectors write it: the root's children. A body
 * `opensTooDeeply` is drawn as one paragraph of its text with what follows it, as `Markdown`
 * draws it without parsing.
 */
function tree(content: string): Json[] {
  if (opensTooDeeply(content)) {
    return [
      {
        type: "paragraph",
        children: [{ type: "text", value: content }, { type: "afterText" }],
      },
    ];
  }
  const root = processor.runSync(processor.parse(content), content) as Root;
  return root.children.map(normalized);
}

/** The fields each node type keeps, beside its `type` and `children`. */
const FIELDS: Record<string, readonly string[]> = {
  root: [],
  paragraph: [],
  heading: ["depth"],
  thematicBreak: [],
  blockquote: [],
  list: ["ordered", "start", "spread"],
  listItem: ["checked", "spread"],
  code: ["lang", "meta", "value"],
  html: ["value"],
  table: ["align"],
  tableRow: [],
  tableCell: [],
  footnoteDefinition: ["identifier", "label"],
  footnoteReference: ["identifier", "label"],
  text: ["value"],
  emphasis: [],
  strong: [],
  delete: [],
  inlineCode: ["value"],
  break: [],
  link: ["url", "title"],
  spoiler: [],
  mention: ["kind", "id"],
  customEmoji: ["id"],
  afterText: [],
  afterTextRow: [],
};

/**
 * `node` as the vectors write it: its type, the fields drawing depends on, and its children,
 * with positions and plugins' bookkeeping left out. A type this does not know fails the case.
 */
function normalized(node: Nodes): Json {
  const type = node.type as string;
  const fields = FIELDS[type];
  if (fields === undefined) {
    throw new Error(`a node of type ${type}, which the vectors do not write`);
  }
  const out: JsonObject = { type };
  const record = node as unknown as Record<string, unknown>;
  const properties = (node.data as { hProperties?: Record<string, unknown> } | undefined)
    ?.hProperties;
  for (const field of fields) {
    // A tag's and a custom emoji's fields are what the plugin that made them hands the renderer.
    const value =
      type === "mention" && field === "kind"
        ? properties?.dataMention
        : (type === "mention" || type === "customEmoji") && field === "id"
          ? (properties?.dataId ?? properties?.dataEmoji)
          : record[field];
    out[field] = (value ?? null) as Json;
  }
  if ("children" in node && type !== "afterText") {
    out.children = node.children.map((child) => normalized(child as Nodes));
  }
  return out;
}

/** What `MessageLink` makes of a link to `href`, for a reader who uses `hosts`. */
function linkTarget(href: string, hosts: KnownHosts): Json {
  const self = parseSelfLink(href, hosts);
  if (self !== null) {
    return { selfLink: { domain: self.domain, route: { ...self.route } } };
  }
  const invite = namedInvite(href);
  if (invite !== null) {
    return { invite: { code: invite.code, domain: invite.domain } };
  }
  const external = messageLinkUrl(href);
  return external === undefined ? "text" : { external };
}

/** What `spoilers.json` says of `content`. */
function spoilers(content: string): { masked: string; links: string[] } {
  return {
    masked: maskSpoilers(content, "[spoiler]"),
    // By code unit, which is how `sort` orders strings without a comparison.
    links: [...spoileredLinks(content)].sort(),
  };
}

/**
 * JSON with two-space indents, but for an object or array holding no object or array, which
 * stays on one line, so a tree reads a node to a line.
 */
function written(value: Json, indent = ""): string {
  if (value === null || typeof value !== "object") {
    return JSON.stringify(value);
  }
  const entries = Array.isArray(value)
    ? value.map((item) => [null, item] as const)
    : Object.entries(value).map(([key, item]) => [key, item] as const);
  const flat = entries.every(([, item]) => item === null || typeof item !== "object");
  const inner = indent + "  ";
  const parts = entries.map(([key, item]) => {
    const head = key === null ? "" : `${JSON.stringify(key)}: `;
    return flat ? head + written(item) : inner + head + written(item, inner);
  });
  const [open, close] = Array.isArray(value) ? ["[", "]"] : ["{", "}"];
  if (parts.length === 0) {
    return open + close;
  }
  return flat
    ? `${open}${parts.join(", ")}${close}`
    : `${open}\n${parts.join(",\n")}\n${indent}${close}`;
}

interface TreeFile {
  description: string;
  vectors: { name: string; content: string; tree: Json }[];
}

interface LinkFile {
  description: string;
  hosts: KnownHosts;
  vectors: { name: string; href: string; target: Json }[];
}

interface SpoilerFile {
  description: string;
  vectors: { name: string; content: string; masked: Json; links: Json }[];
}

function read(name: string): unknown {
  return JSON.parse(readFileSync(join(SPEC, name), "utf8"));
}

function write(name: string, value: TreeFile | LinkFile | SpoilerFile): void {
  writeFileSync(join(SPEC, name), `${written(value as unknown as Json)}\n`);
}

describe("the markup vectors", () => {
  const trees = read("trees.json") as TreeFile;
  const links = read("link_targets.json") as LinkFile;
  const spoiled = read("spoilers.json") as SpoilerFile;

  if (WRITE) {
    it("are written from this client's answers", () => {
      for (const vector of trees.vectors) {
        vector.tree = tree(vector.content);
      }
      write("trees.json", trees);
      for (const vector of links.vectors) {
        vector.target = linkTarget(vector.href, links.hosts);
      }
      write("link_targets.json", links);
      for (const vector of spoiled.vectors) {
        Object.assign(vector, spoilers(vector.content));
      }
      write("spoilers.json", spoiled);
    });
    return;
  }

  it("name each case once", () => {
    for (const vectors of [trees.vectors, links.vectors, spoiled.vectors]) {
      const names = vectors.map((vector) => vector.name);
      expect(new Set(names).size).toBe(names.length);
    }
  });

  it.each(trees.vectors)("draw the tree the vector says: $name", ({ content, tree: expected }) => {
    expect(tree(content)).toEqual(expected);
  });

  it.each(links.vectors)("lead where the vector says: $name", ({ href, target }) => {
    expect(linkTarget(href, links.hosts)).toEqual(target);
  });

  it.each(spoiled.vectors)("hide what the vector says: $name", ({ content, masked, links }) => {
    expect(spoilers(content)).toEqual({ masked, links });
  });
});
