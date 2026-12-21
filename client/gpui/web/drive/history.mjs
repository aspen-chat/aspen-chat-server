// A long history for one channel, in place of what the deployment holds of it: 600 messages of tall
// pictures (most with their size known), long paragraphs, and short lines, each page taking a
// phone's connection's time and each picture a time of its own, as the TypeScript client's
// `historyScroll.spec.ts` serves them. Everything else the app asks is answered by the deployment.

import { deflateSync } from "node:zlib";

export const COUNT = 600;
/** How long a page of history takes to come, as on an ordinary phone connection. */
const PAGE_DELAY_MS = 300;

const PARAGRAPH =
  "We walked the long way round the reservoir, past the boathouse and the old pumping station, " +
  "and stopped where the path climbs into the beeches to watch the light go. ";

/** A deterministic spread of numbers, so every run reads the same history. */
const spread = (n, max) => ((n * 2654435761) >>> 0) % max;

const uuid = (family, n) => `0190f0a0-0000-7000-800${family}-${n.toString(16).padStart(12, "0")}`;

/** The message's number, which each begins with. */
export const numbered = /^(\d+): /;

function crc(bytes) {
  let remainder = 0xffffffff;
  for (const byte of bytes) {
    remainder ^= byte;
    for (let bit = 0; bit < 8; bit += 1) {
      remainder = remainder & 1 ? (remainder >>> 1) ^ 0xedb88320 : remainder >>> 1;
    }
  }
  return ~remainder >>> 0;
}

/** A PNG of one colour. */
export function png(width, height, [red, green, blue]) {
  const chunk = (type, data) => {
    const named = Buffer.concat([Buffer.from(type, "latin1"), data]);
    const [length, check] = [Buffer.alloc(4), Buffer.alloc(4)];
    length.writeUInt32BE(data.length);
    check.writeUInt32BE(crc(named));
    return Buffer.concat([length, named, check]);
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(width, 0);
  head.writeUInt32BE(height, 4);
  head.set([8, 2, 0, 0, 0], 8);
  const row = Buffer.alloc(1 + width * 3);
  for (let x = 0; x < width; x += 1) {
    row.set([red, green, blue], 1 + x * 3);
  }
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", head),
    chunk("IDAT", deflateSync(Buffer.concat(Array(height).fill(row)))),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

/** Message `n` (1 the oldest), and the picture it holds: one in three does. */
function entry(n, like, authors) {
  const picture =
    n % 3 === 0
      ? {
          id: uuid(3, n),
          // Most are tall, as phone photos are; every seventh is wide, wider than the column.
          width: n % 7 === 0 ? 1600 : 600,
          height: n % 7 === 0 ? 900 : 900 + spread(n, 600),
          // Every fifth picture is from before sizes were recorded.
          known: n % 5 !== 0,
        }
      : undefined;
  const words = n % 3 === 1 ? PARAGRAPH.repeat(1 + spread(n, 4)) : picture ? "Look" : "Line";
  return {
    picture,
    message: {
      ...like,
      id: uuid(2, n),
      author: authors[n % authors.length],
      timestamp: new Date(Date.UTC(2026, 0, 1) + n * 60_000).toISOString(),
      content: `${n}: ${words}`,
      attachments: picture ? [picture.id] : [],
    },
  };
}

/** Serves the history to `app` as what `channel`, which holds nothing, holds, its messages like those
 *  of `like`, another channel, and by the same people. `content` gives a message's words in place of
 *  its own, `sized` says every picture's size, so that none grows as it arrives, and `late` what a
 *  message's picture waits for beside its own time, by the message's number. Answers what has been
 *  read of it: the number of the oldest message, and how many pictures are on their way. */
export async function serve_history(
  app,
  channel,
  like,
  { count = COUNT, content, sized = false, late = () => undefined } = {},
) {
  const read = { oldest: count + 1, coming: 0 };
  const media = `http://media.${new URL(app.origin).host.replace("127.0.0.1", "localhost")}/drawn/`;
  let entries;
  await app.page.route(`**/api/v1/channels/${channel}/messages*`, async (route) => {
    if (route.request().method() !== "GET") {
      return route.continue();
    }
    const answer = await route.fetch({
      url: `${app.origin}/api/v1/channels/${like}/messages${new URL(route.request().url()).search.replace(/[?&](before|after|around)=[^&]*/, "")}`,
    });
    const page = await answer.json();
    if (!entries) {
      const plain = {
        ...page.data.find(({ kind }) => kind === "standard"),
        channelId: channel,
        linkPreviews: [],
      };
      const authors = [...new Set(page.data.map(({ author }) => author))];
      entries = Array.from({ length: count }, (_, at) => entry(count - at, plain, authors));
      if (content) {
        entries.forEach((each, at) => (each.message.content = content(count - at)));
      }
    }
    const asked = new URL(route.request().url()).searchParams;
    const limit = Number(asked.get("limit") ?? "50");
    const [before, after, around] = ["before", "after", "around"].map((side) => asked.get(side));
    let [from, to] = [0, limit];
    if (before !== null) {
      from = entries.findIndex(({ message }) => message.id < before);
      from = from === -1 ? entries.length : from;
      to = from + limit;
    } else if (after !== null) {
      to = entries.findIndex(({ message }) => message.id <= after);
      to = to === -1 ? entries.length : to;
      from = Math.max(0, to - limit);
    } else if (around !== null) {
      const at = entries.findIndex(({ message }) => message.id === around);
      [from, to] = [Math.max(0, at - limit), at + limit + 1];
    }
    const slice = entries.slice(from, to);
    if (before !== null || after !== null || around !== null) {
      await new Promise((next) => setTimeout(next, PAGE_DELAY_MS));
    }
    read.oldest = Math.min(read.oldest, count - Math.min(to, count) + 1);
    await route.fulfill({
      json: {
        ...page,
        data: slice.map(({ message }) => message),
        included: {
          ...page.included,
          attachments: slice
            .filter(({ picture }) => picture)
            .map(({ picture: { id, width, height, known } }) => ({
              id,
              fileName: `${id}.png`,
              mimeType: "image/png",
              downloadUrl: `${media}${id}.png`,
              width: known || sized ? width : null,
              height: known || sized ? height : null,
              preview: null,
              description: null,
            })),
        },
        moreBefore: to < entries.length,
        moreAfter: from > 0,
      },
    });
  });
  await app.page.route(`${media}*`, async (route) => {
    const name = new URL(route.request().url()).pathname.split("/").at(-1).replace(".png", "");
    const at = entries.findIndex(({ picture }) => picture?.id === name);
    const { width, height } = entries[at].picture;
    read.coming += 1;
    // Most take a moment; every fourth half a second or more, as on a slow connection.
    const slow = spread(height, 4) === 0;
    const delay = slow ? 500 + spread(height, 1000) : 150 + spread(height, 500);
    await Promise.all([new Promise((next) => setTimeout(next, delay)), late(count - at)]);
    const colour = [0, 8, 16].map((shift) => ((spread(height, 0xffffff) >> shift) & 0xff) | 0x40);
    await route.fulfill({
      contentType: "image/png",
      headers: { "access-control-allow-origin": "*", "cache-control": "no-store" },
      body: png(width, height, colour),
    });
    read.coming -= 1;
  });
  return read;
}

/** Where the top of each numbered message drawn in the view is, by its number: what lies `within`
 *  a rectangle of the page. */
export async function tops(app, within) {
  await app.page.evaluate(
    () => new Promise((next) => requestAnimationFrame(() => requestAnimationFrame(next))),
  );
  const tree = await app.tree();
  const found = new Map();
  for (const { name, role, bounds } of tree.nodes) {
    const number = role === "Label" && name?.match(numbered)?.[1];
    const bottom = within.y + within.height;
    if (number && bounds.width > 0 && bounds.y + bounds.height > within.y && bounds.y < bottom) {
      found.set(Number(number), bounds.y);
    }
  }
  return found;
}

/** How far each message in view both `before` and `after` moved. */
export const moves = (before, after) =>
  [...before].filter(([number]) => after.has(number)).map(([n, top]) => after.get(n) - top);
