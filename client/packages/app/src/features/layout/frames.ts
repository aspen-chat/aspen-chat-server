import type { HTMLAttributeReferrerPolicy } from "react";
import frames from "../../../../../../spec/embed_frames.json";

/** What a frame holding another site's page is given, besides its `src` and `title`. */
interface FrameAttributes {
  sandbox: string;
  allow?: string;
  referrerPolicy: HTMLAttributeReferrerPolicy;
}

const REFERRER_POLICIES: readonly HTMLAttributeReferrerPolicy[] = [
  "",
  "no-referrer",
  "no-referrer-when-downgrade",
  "origin",
  "origin-when-cross-origin",
  "same-origin",
  "strict-origin",
  "strict-origin-when-cross-origin",
  "unsafe-url",
];

function attributes(read: { sandbox: string; allow?: string; referrerPolicy: string }) {
  const policy = REFERRER_POLICIES.find((known) => known === read.referrerPolicy);
  if (policy === undefined) {
    throw new Error(`spec/embed_frames.json names no referrer policy ${read.referrerPolicy}`);
  }
  const framed: FrameAttributes = { sandbox: read.sandbox, referrerPolicy: policy };
  if (read.allow !== undefined) {
    framed.allow = read.allow;
  }
  return framed;
}

/**
 * The attributes of a provider's player (`VideoCard`) and a plugin's view (`PluginChannel`), as
 * `spec/embed_frames.json` holds them, which the GPUI client's shell page gives its frame too, so
 * a page runs in the same sandbox, with the same opaque origin, in either client.
 */
export const PLAYER_FRAME = attributes(frames.player);
export const PLUGIN_VIEW_FRAME = attributes(frames.pluginView);

/**
 * The frame of a mail the deployment wrote (the newsletter's preview), which runs nothing and
 * reaches nothing of this page, as `spec/embed_frames.json` holds it for both clients.
 */
export const MAIL_FRAME = attributes(frames.mail);

/** The document a mail's `html` is written into its frame as (`mailDocument`). */
export function mailDocument(html: string): string {
  return frames.mailDocument.replace("{html}", () => html);
}
