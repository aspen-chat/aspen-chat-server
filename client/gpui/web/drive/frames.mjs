// What the app's frames are given, by the spec both clients read.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const FRAMES = JSON.parse(
  readFileSync(new URL("../../../../spec/embed_frames.json", import.meta.url), "utf8"),
);

/** Checks that the page's one frame has the attributes of a `kind` of page. */
export async function given(app, kind) {
  const frames = await app.page.evaluate(() =>
    [...document.querySelectorAll("iframe")].map((frame) =>
      ["sandbox", "allow", "referrerpolicy"].map((name) => frame.getAttribute(name)),
    ),
  );
  const { sandbox, allow = null, referrerPolicy } = FRAMES[kind];
  assert.deepEqual(frames, [[sandbox, allow, referrerPolicy]]);
}
