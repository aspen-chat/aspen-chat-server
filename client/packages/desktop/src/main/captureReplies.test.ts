import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import { parseReply } from "./captureReplies.ts";

void describe("parseReply", () => {
  void it("reads each kind of reply", () => {
    assert.deepEqual(parseReply('{"type":"done","id":4}'), { type: "done", id: 4 });
    assert.deepEqual(parseReply('{"type":"done","id":4,"encoder":"obs_x264"}'), {
      type: "done",
      id: 4,
      encoder: "obs_x264",
    });
    assert.deepEqual(parseReply('{"type":"failed","id":5,"reason":"no"}'), {
      type: "failed",
      id: 5,
      reason: "no",
    });
    assert.deepEqual(
      parseReply('{"type":"kinds","id":6,"kinds":[],"applicationAudio":null,"pictures":true}'),
      { type: "kinds", id: 6, kinds: [], applicationAudio: null, pictures: true },
    );
    assert.deepEqual(parseReply('{"type":"ended","reason":"the game quit"}'), {
      type: "ended",
      reason: "the game quit",
    });
  });

  void it("takes a line that is not a reply for none", () => {
    for (const line of [
      "info: ---------------------------------",
      "",
      "7",
      "null",
      '"done"',
      '{"type":"done"}',
      '{"type":"done","id":"4"}',
      '{"type":"progress","id":4}',
      '{"id":4}',
      '{"type":"ended"}',
      '{"type":"ended","reason":4}',
    ]) {
      assert.equal(parseReply(line), null, line);
    }
  });
});

/** The lines the GPUI client reads alike (`aspen_client_core::game_capture::Reply::parse`). */
const vectors = JSON.parse(
  readFileSync(new URL("../../../../../spec/game_capture_vectors.json", import.meta.url), "utf8"),
) as { replies: { name: string; line: string; reply: unknown }[] };

void describe("spec/game_capture_vectors.json", () => {
  void it("reads each line as the reply the vectors say", () => {
    assert.ok(vectors.replies.length > 0);
    for (const vector of vectors.replies) {
      assert.deepEqual(parseReply(vector.line), vector.reply, vector.name);
    }
  });
});
