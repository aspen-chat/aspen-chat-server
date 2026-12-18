import type { Link, Root, Text } from "mdast";
import { visit } from "unist-util-visit";
import { linkify, linkifyDestination, type TextRun } from "@/features/messages/linkify";

/**
 * A remark plugin that turns bare domains and URLs in text into links, using the same
 * tokenizer as the server's preview extractor: `http(s)` URLs, and bare domains such as
 * `github.io/pages`. GitHub-flavoured Markdown's own literal links reach it as text
 * (`remarkLiteralLinks`), and so do named links, whose words and destination are each read alone
 * (`Part`), a destination as the one address Markdown says it is (`linkifyDestination`). Code
 * spans and blocks are not text nodes, or are a part that holds no link, so they are untouched.
 */
export function remarkBareLinks() {
  return (tree: Root) => {
    visit(tree, "text", (node: Text, index, parent) => {
      if (parent === undefined || index === undefined || parent.type === "link") {
        return;
      }
      const runs = runsOf(node);
      if (!runs.some((run) => run.kind === "link")) {
        return;
      }
      const nodes: (Text | Link)[] = runs.map((run) =>
        run.kind === "text"
          ? { type: "text", value: run.text }
          : { type: "link", url: run.url, children: [{ type: "text", value: run.text }] },
      );
      parent.children.splice(index, 1, ...nodes);
      return index + nodes.length;
    });
  };
}

/**
 * The runs of `node`'s value, each of its parts and each stretch of it between parts read alone;
 * no two runs of plain text are beside each other.
 */
function runsOf(node: Text): readonly TextRun[] {
  const parts = node.data?.parts;
  if (parts === undefined) {
    return linkify(node.value);
  }
  const runs: TextRun[] = [];
  const add = (added: readonly TextRun[]) => {
    for (const run of added) {
      const before = runs.at(-1);
      if (run.kind === "text" && before?.kind === "text") {
        runs[runs.length - 1] = { kind: "text", text: before.text + run.text };
      } else {
        runs.push(run);
      }
    }
  };
  let at = 0;
  for (const { start, end, holds } of parts) {
    add(linkify(node.value.slice(at, start)));
    const written = node.value.slice(start, end);
    switch (holds) {
      case "text":
        add(linkify(written));
        break;
      case "destination":
        add(linkifyDestination(written));
        break;
      case "code":
        add([{ kind: "text", text: written }]);
        break;
      default:
        holds satisfies never;
    }
    at = end;
  }
  add(linkify(node.value.slice(at)));
  return runs;
}
