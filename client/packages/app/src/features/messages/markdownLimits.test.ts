import type { Nodes, Root } from "mdast";
import remarkParse from "remark-parse";
import { unified } from "unified";
import { describe, expect, it } from "vitest";
import { MAX_NESTING } from "@/features/messages/markdownLimits";
import { MESSAGE_REMARK_PLUGINS } from "@/features/messages/remarkPipeline";

const processor = unified().use(remarkParse).use(MESSAGE_REMARK_PLUGINS);

function depth(tree: Root): number {
  let deepest = 0;
  const stack: [Nodes, number][] = [[tree, 0]];
  for (let next = stack.pop(); next !== undefined; next = stack.pop()) {
    const [node, at] = next;
    deepest = Math.max(deepest, at);
    if ("children" in node) {
      stack.push(...node.children.map((child): [Nodes, number] => [child, at + 1]));
    }
  }
  return deepest;
}

describe("a text of thousands of containers", () => {
  // The parser asks each container it has open about each line, so what bounds its time is how many
  // it opens, which is the parsed tree's depth.
  it.each([
    ["footnotes", "[^a]: ", "\n\n"],
    ["footnotes with lines after them", "[^a]:", "\n"],
    ["lists and footnotes", "- - [^a]: ", "\n"],
    ["quotes", "> ", "\n"],
    ["numbered items", "1. ", "\n"],
  ])("has no more opened than make it plain text: %s", (_, marker, after) => {
    const text = marker.repeat(1000) + after.repeat(1000) + "a";
    const tree = processor.parse(text);
    // A list is a level around its item.
    expect(depth(tree)).toBeGreaterThan(MAX_NESTING);
    expect(depth(tree)).toBeLessThanOrEqual(2 * (MAX_NESTING + 1) + 2);
    const shown = processor.runSync(tree, text) as Root;
    expect(shown.children).toMatchObject([
      { type: "paragraph", children: [{ type: "text", value: text }] },
    ]);
  });

  it("opens as many, one after another, as a text has", () => {
    const tree = processor.parse("> - a\n\n[^a]: b\n\n".repeat(100));
    expect(tree.children).toHaveLength(200);
  });
});
