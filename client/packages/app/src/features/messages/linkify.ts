import tlds from "tlds";

/** A run of message text: either plain, or a link to open. */
export type TextRun = { kind: "text"; text: string } | { kind: "link"; url: string; text: string };

/**
 * Every TLD IANA delegates, lower case, for recognising bare domains such as `github.io`. The
 * server finds links to preview by the same set (`server/app/src/link_preview/tlds.txt`).
 */
export const KNOWN_TLDS: ReadonlySet<string> = new Set(tlds);

/**
 * TLDs that are far more often file extensions in chat about software (`main.rs`, `setup.py`)
 * than domains. A bare two-label token with one of these is left as text; a port, a path, or a
 * `www.` prefix makes the intent clear and links it anyway.
 */
const EXTENSION_LIKE_TLDS: ReadonlySet<string> = new Set(["rs", "py", "sh", "md", "pl", "ps"]);

/** Where an explicit `http` or `https` URL is, its scheme in either case. */
const EXPLICIT = String.raw`[hH][tT][tT][pP][sS]?://[^\s<>]+`;
/**
 * A letter of the Latin script, in ASCII or outside it, which a bare domain's name is written
 * in, and a combining mark, which belongs to the letter before it.
 */
const LATIN_LETTER = String.raw`(?=\p{L})\p{Script=Latin}`;
const MARK = String.raw`\p{M}`;
/**
 * A bare domain: dot-separated labels of ASCII letters, digits, and inner hyphens, ending in a
 * TLD, then an optional port and path.
 *
 * It must not follow a word character, `@`, `.`, `/`, or `-`, which rules out email addresses,
 * the tails of URLs already matched, and version numbers. Nor may a letter, digit, or hyphen
 * follow its TLD, nor a dot and another label, so a file name (`first.mp4`, `holiday.photo.mp4`)
 * is no domain whose TLD begins its extension or stands among its labels. A letter of the Latin
 * script outside ASCII, written as one character (`ü`) or with combining marks (`u` and U+0308),
 * is of the name too, directly before the domain, directly after it, or after a dot that follows
 * it, so no domain with one is found (`bücher.de`, `example.comé`). Text in another script may
 * stand directly before or after a domain, as Chinese and Japanese have no spaces between words
 * (`見てexample.comです`).
 */
const DOMAIN =
  String.raw`(?<![\w@./-])(?=[A-Za-z0-9])(?<!${LATIN_LETTER}${MARK}*)` +
  String.raw`((?:[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?\.)+([A-Za-z]{2,63}))` +
  String.raw`(?![A-Za-z0-9-]|${MARK}|${LATIN_LETTER}|\.(?:[0-9]|${LATIN_LETTER}))` +
  String.raw`(:\d{1,5})?((?:/[^\s<>]*)?)`;
/**
 * Candidate links, leftmost first, as the server's extractor
 * (`server/app/src/link_preview/urls.rs`) and the GPUI client (`client/gpui/markup/src/linkify.rs`)
 * find them. Without the `i` flag, which with `u` would take `ſ` for an `s`.
 */
const CANDIDATE = new RegExp(`(${EXPLICIT})|${DOMAIN}`, "gu");
/** `CANDIDATE` where a text begins with one. */
const BEGINS_WITH = new RegExp(CANDIDATE.source, "uy");
/**
 * Punctuation that usually belongs to the sentence rather than the link when it ends one, and
 * `|`, which no address ends with unencoded (a spoiler's closing `||`).
 */
const TRAILING: ReadonlySet<string> = new Set([".", ",", ";", ":", "!", "?", "'", '"', "|"]);

/**
 * The longest candidate that becomes a link; a longer one is left as text. The server's preview
 * extractor (`server/app/src/link_preview/urls.rs`) skips longer ones too, so what renders as a
 * link is what gets a preview.
 */
export const MAX_LINK_LENGTH = 2048;

/** How many texts' runs `linkify` keeps, so a message drawn again is not scanned again. */
const CACHE_SIZE = 512;
const cache = new Map<string, readonly TextRun[]>();

/**
 * Splits message text into plain runs and links. Explicit URLs and bare domains with a known
 * TLD both link, the latter over `https`. Sentence punctuation after a link is left as text,
 * and a closing bracket is only kept when the link itself opened one, so a parenthesised URL
 * such as `(see https://example.org/a_(b))` ends at the right place. A candidate longer than
 * `MAX_LINK_LENGTH` stays text. The runs of the last `CACHE_SIZE` texts are kept and shared, so
 * they must not be changed.
 */
export function linkify(content: string): readonly TextRun[] {
  const cached = cache.get(content);
  if (cached !== undefined) {
    return cached;
  }
  const runs = scan(content);
  if (cache.size >= CACHE_SIZE) {
    const oldest = cache.keys().next();
    if (oldest.done !== true) {
      cache.delete(oldest.value);
    }
  }
  cache.set(content, runs);
  return runs;
}

function scan(content: string): readonly TextRun[] {
  const runs: TextRun[] = [];
  let last = 0;
  for (const match of content.matchAll(CANDIDATE)) {
    if (match[0].length > MAX_LINK_LENGTH) {
      continue;
    }
    const [, explicit, domain, tld, port, path] = match;
    let text: string;
    if (explicit !== undefined) {
      text = explicit;
    } else {
      if (domain === undefined || tld === undefined || !isLinkableDomain(domain, tld, port, path)) {
        continue;
      }
      text = domain + (port ?? "") + (path ?? "");
    }
    text = trimTrailing(text);
    if (text.length === 0) {
      continue;
    }
    const start = match.index;
    if (start > last) {
      runs.push({ kind: "text", text: content.slice(last, start) });
    }
    runs.push(link(text, explicit !== undefined));
    last = start + text.length;
  }
  if (last < content.length) {
    runs.push({ kind: "text", text: content.slice(last) });
  }
  return runs;
}

/**
 * Splits the destination of a named link, a picture, or a definition into runs. Markdown has said
 * where it begins and ends, so one that is an address is a link whole, whatever it ends with and
 * whatever white space it holds (`<https://a b>`), which its `url` has percent-encoded, since
 * reading a URL drops a tab and white space ending it. One that is none, or begins with something
 * else, is read as `linkify` reads any text.
 */
export function linkifyDestination(written: string): readonly TextRun[] {
  BEGINS_WITH.lastIndex = 0;
  const match = BEGINS_WITH.exec(written);
  if (match === null) {
    return linkify(written);
  }
  const [begins, explicit, domain, tld, port, path] = match;
  if (explicit === undefined) {
    const addressed =
      domain !== undefined &&
      tld !== undefined &&
      isLinkableDomain(domain, tld, port, path) &&
      (path !== "" || begins.length === written.length);
    if (!addressed) {
      return linkify(written);
    }
  }
  return written.length > MAX_LINK_LENGTH
    ? [{ kind: "text", text: written }]
    : [link(written, explicit !== undefined)];
}

/** A link to the address `text` is, over `https` unless it is `explicit`. */
function link(text: string, explicit: boolean): TextRun {
  const url = (explicit ? text : `https://${text}`).replaceAll(" ", "%20").replaceAll("\t", "%09");
  return { kind: "link", url, text };
}

function isLinkableDomain(
  domain: string,
  tld: string,
  port: string | undefined,
  path: string | undefined,
): boolean {
  const lower = tld.toLowerCase();
  if (!KNOWN_TLDS.has(lower)) {
    return false;
  }
  if (!EXTENSION_LIKE_TLDS.has(lower)) {
    return true;
  }
  const explicitEnough =
    port !== undefined || (path !== undefined && path.length > 0) || /^www\./i.test(domain);
  return explicitEnough;
}

/**
 * `text` without the sentence punctuation that ends it, nor a closing bracket it did not open
 * (with the punctuation before that), in one pass from each end.
 */
function trimTrailing(text: string): string {
  let unmatched = 0;
  for (const c of text) {
    if (c === ")") {
      unmatched += 1;
    } else if (c === "(") {
      unmatched -= 1;
    }
  }
  let end = text.length;
  for (;;) {
    while (end > 0 && TRAILING.has(text.charAt(end - 1))) {
      end -= 1;
    }
    if (end > 0 && text.charAt(end - 1) === ")" && unmatched > 0) {
      unmatched -= 1;
      end -= 1;
    } else {
      return text.slice(0, end);
    }
  }
}
