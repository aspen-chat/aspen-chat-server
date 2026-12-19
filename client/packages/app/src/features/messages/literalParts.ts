import type { Root, Text } from "mdast";
import type { Data, Processor } from "unified";

/**
 * A stretch of a text node's value that was one part of a named link, a picture, a reference, or
 * a definition written out (`remarkLiteralLinks`), as Markdown says where each begins and ends:
 * addresses are looked for in it apart from the text around it (`remarkBareLinks`).
 */
export interface Part {
  start: number;
  end: number;
  /**
   * What it holds: words, a title, or the syntax between them (`text`), a destination whole, or
   * a code span, in which nothing is a link.
   */
  holds: "text" | "destination" | "code";
}

declare module "mdast" {
  interface TextData {
    /** The parts of the text's value, in order; none overlaps another. */
    parts?: Part[];
  }
  interface RootData {
    /** Where the parser saw each part, in the source, from `noteParts` to `partsOf`'s reader. */
    written?: Part[];
  }
}

type FromMarkdownExtension = Exclude<
  NonNullable<Data["fromMarkdownExtensions"]>[number],
  unknown[]
>;
type Handle = NonNullable<FromMarkdownExtension["enter"]>[string];
type CompileContext = ThisParameterType<Handle>;
type Token = Parameters<Handle>[0];

/**
 * Has the parser note where each part of a link, a picture, a reference, or a definition, and
 * each code span, was written (`RootData.written`), which the syntax tree does not say. Only
 * tokens `mdast-util-from-markdown` handles nothing for are listened to, since a handler here
 * would take the place of its own; where that is the token around a part, the markers on either
 * side are left out.
 */
export function noteParts(processor: Processor): void {
  const note = (holds: Part["holds"], markers: 0 | 1) =>
    function (this: CompileContext, token: Token) {
      add(this, {
        start: token.start.offset + markers,
        end: token.end.offset - markers,
        holds,
      });
    };
  // A code span's sequences of backticks, of which the second ends what the first began.
  let code: Part | null = null;
  const extension: FromMarkdownExtension = {
    enter: {
      labelText: note("text", 0),
      definitionLabel: note("text", 1),
      resourceDestinationRaw: note("destination", 0),
      resourceDestinationLiteral: note("destination", 1),
      definitionDestinationRaw: note("destination", 0),
      definitionDestinationLiteral: note("destination", 1),
      resourceTitle: note("text", 1),
      definitionTitle: note("text", 1),
      codeTextSequence(this: CompileContext, token: Token) {
        if (code === null) {
          code = { start: token.start.offset, end: token.end.offset, holds: "code" };
          add(this, code);
        } else {
          code.end = token.end.offset;
          code = null;
        }
      },
    },
    exit: { reference: note("text", 1) },
  };
  const data = processor.data();
  data.fromMarkdownExtensions = [...(data.fromMarkdownExtensions ?? []), extension];
}

function add(context: CompileContext, part: Part): void {
  const root = context.stack[0];
  if (root?.type === "root") {
    root.data = { ...root.data, written: root.data?.written ?? [] };
    root.data.written?.push(part);
  }
}

/** Takes what `noteParts` left on `tree`, by where each starts, one holding another before it. */
export function takeWritten(tree: Root): readonly Part[] {
  const written = tree.data?.written ?? [];
  if (tree.data !== undefined) {
    delete tree.data.written;
  }
  return written;
}

/**
 * The parts of what was written from `start` to `end` of the source, from end to end of it: its
 * destinations and its code spans each whole, and as text each stretch between two ends of any
 * part `written` names. One may be written inside another, a picture inside a link's words.
 */
export function partsOf(written: readonly Part[], start: number, end: number): Part[] {
  const cuts = new Set([start, end]);
  const whole = new Map<number, Part["holds"]>();
  for (let i = firstFrom(written, start); i < written.length; i += 1) {
    const part = written[i];
    if (part === undefined || part.start >= end) {
      break;
    }
    if (part.start < part.end) {
      cuts.add(part.start).add(part.end);
      if (part.holds !== "text") {
        whole.set(part.start, part.holds);
      }
    }
  }
  const ends = [...cuts].sort((a, b) => a - b);
  return ends.slice(1).map((to, i) => {
    const from = ends[i] ?? start;
    return { start: from - start, end: to - start, holds: whole.get(from) ?? "text" };
  });
}

/** The index of the first of `parts`, which are in order, that starts at `at` or after it. */
function firstFrom(parts: readonly Part[], at: number): number {
  let low = 0;
  let high = parts.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if ((parts[middle]?.start ?? at) < at) {
      low = middle + 1;
    } else {
      high = middle;
    }
  }
  return low;
}

/**
 * The parts of `node`'s value from `from` to `to`, as offsets into that stretch, or `undefined`
 * for none. A destination cut short is no longer one whole, and is read as text.
 */
export function partsWithin(node: Text, from: number, to: number): Part[] | undefined {
  const within = (node.data?.parts ?? []).flatMap((part): Part[] => {
    const start = Math.max(part.start, from);
    const end = Math.min(part.end, to);
    if (start >= end) {
      return [];
    }
    const cut = start !== part.start || end !== part.end;
    const holds = cut && part.holds === "destination" ? "text" : part.holds;
    return [{ start: start - from, end: end - from, holds }];
  });
  return within.length === 0 ? undefined : within;
}
