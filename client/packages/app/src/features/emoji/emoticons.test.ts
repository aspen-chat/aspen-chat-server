import { describe, expect, it } from "vitest";
import spec from "../../../../../../spec/emoticon_vectors.json";
import type { PickedText, PickKind } from "@/features/messages/picks";
import {
  EMOTICONS,
  convertLast,
  convertTyped,
  emoticonEndingAt,
  emoticonsIn,
  inCode,
} from "./emoticons";

const plain = (text: string): PickedText => ({ text, picks: [] });

describe("emoticons", () => {
  it("are the vectors' emoticons, each another text", () => {
    expect([...EMOTICONS]).toEqual(spec.emoticons);
    for (const [emoticon, emoji] of EMOTICONS) {
      expect(emoticonEndingAt(emoticon, emoticon.length)?.emoji).toBe(emoji);
      expect(emoji).not.toBe(emoticon);
    }
  });

  it.each(spec.endingAt)("end at: $name", ({ text, end, found }) => {
    expect(emoticonEndingAt(text, end)).toEqual(found);
  });

  it.each(spec.within)("within: $name", ({ text, found }) => {
    expect(emoticonsIn(text)).toEqual(found);
  });

  it.each(spec.code)("code: $name", ({ text, start, end, code }) => {
    expect(inCode(text, { start, end })).toBe(code);
  });

  it.each(spec.typed)("typed: $name", (vector) => {
    const { was, at, character, kept } = vector;
    const picks = vector.picks.map((pick) => ({ ...pick, kind: pick.kind as PickKind }));
    const typed: PickedText = {
      text: was.slice(0, at) + character + was.slice(at),
      picks: picks.map((pick) =>
        pick.start >= at ? { ...pick, start: pick.start + 1, end: pick.end + 1 } : pick,
      ),
    };
    const conversion = convertTyped(typed, was, at + character.length, kept);
    if (vector.text === null) {
      expect(conversion).toBeNull();
      return;
    }
    expect(conversion?.held.text).toBe(vector.text);
    expect(conversion?.held.text.slice(0, conversion.caret)).toBe(vector.caretAfter);
    expect(conversion?.held.picks).toEqual(vector.picksAfter);
    expect(conversion?.typed).toEqual(typed);
    expect(conversion?.typedCaret).toBe(at + character.length);
  });

  it.each(spec.sent)("sent: $name", ({ text, kept, sent }) => {
    expect(convertLast(plain(text), kept).text).toBe(sent);
  });

  it("converts nothing but a character typed after the emoticon", () => {
    // Pasted: more than one character arrived.
    expect(convertTyped(plain("hi :) "), "hi", 6, [])).toBeNull();
    // Deleted.
    expect(convertTyped(plain(":) "), ":) x", 3, [])).toBeNull();
  });
});
