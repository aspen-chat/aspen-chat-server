import { blockQuote, list } from "micromark-core-commonmark";
import { gfmFootnote } from "micromark-extension-gfm-footnote";
import type {
  Code,
  Construct,
  ConstructRecord,
  ContainerState,
  Effects,
  Extension,
  TokenizeContext,
} from "micromark-util-types";

const ASTERISK = 42;
const PLUS = 43;
const DASH = 45;
const DIGITS = [48, 49, 50, 51, 52, 53, 54, 55, 56, 57];
const GREATER_THAN = 62;
const LEFT_BRACKET = 91;

/** The containers a text has open, by the offset each starts at. */
type Open = Map<number, ContainerState | undefined>;

/**
 * A micromark extension that opens a quote, a list item, or a footnote's definition only while no
 * more than `max` of them are open at once; the marker of one more is text. micromark asks each
 * open container about every line, so a text of half `[^a]: ` and half line breaks would take it
 * time in the square of its length. A container is a level of the syntax tree, so past `max` the
 * tree is already deeper than that.
 */
export function containerLimit(max: number): Extension {
  const openIn = new WeakMap<TokenizeContext, Open>();
  const footnote = footnoteDefinition();
  const limited = (construct: Construct) => limit(construct, max, openIn);
  const item = limited(list);
  const document: ConstructRecord = {
    [ASTERISK]: item,
    [PLUS]: item,
    [DASH]: item,
    [GREATER_THAN]: limited(blockQuote),
    [LEFT_BRACKET]: limited(footnote),
  };
  for (const digit of DIGITS) {
    document[digit] = item;
  }
  // Those replaced, which would open what the limited ones do not.
  const replaced = [list, blockQuote, footnote].flatMap(({ name }) => name ?? []);
  return { document, disable: { null: replaced } };
}

/** The construct `remark-gfm` reads a footnote's definition with, which its package keeps. */
function footnoteDefinition(): Construct {
  const construct = gfmFootnote().document?.[LEFT_BRACKET];
  if (construct === undefined || Array.isArray(construct)) {
    throw new Error("micromark-extension-gfm-footnote has no one construct for a definition");
  }
  return construct;
}

/** `container`, opened only while no more than `max` are open in the text being read. */
function limit(
  container: Construct,
  max: number,
  openIn: WeakMap<TokenizeContext, Open>,
): Construct {
  const { continuation } = container;
  return {
    ...container,
    name: `${container.name ?? "container"}Limited`,
    tokenize(effects, ok, nok) {
      const open: Open = openIn.get(this) ?? new Map<number, ContainerState | undefined>();
      openIn.set(this, open);
      // micromark looks for a container at an offset before it opens it there, so the offset may be
      // in `open` from the look.
      const at = this.now().offset;
      if (!open.has(at) && open.size > max) {
        return nok;
      }
      const opened = (code: Code) => {
        open.set(at, this.containerState);
        return ok(code);
      };
      return container.tokenize.call(this, effects, opened, nok);
    },
    ...(continuation && {
      continuation: {
        ...continuation,
        tokenize(effects, ok, nok) {
          return continuation.tokenize.call(this, withoutNames(effects), ok, nok);
        },
      },
    }),
    exit(effects) {
      const open = openIn.get(this);
      for (const [at, state] of open ?? []) {
        if (state === this.containerState) {
          open?.delete(at);
        }
      }
      container.exit?.call(this, effects);
    },
  };
}

/**
 * `effects` that attempt a construct by no name. A quote and a list go on by attempting the very
 * construct {@link containerLimit} disables, by its name, for opening others.
 */
function withoutNames(effects: Effects): Effects {
  return {
    ...effects,
    attempt(construct, ok, nok) {
      const isOne = !Array.isArray(construct) && typeof construct.tokenize === "function";
      return effects.attempt(isOne ? { ...construct, name: undefined } : construct, ok, nok);
    },
  };
}
