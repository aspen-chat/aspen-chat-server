import { describe, expect, it } from "vitest";
import spec from "../../../../../../spec/reply_preview_vectors.json";
import { REPLY_PREVIEW_MAX_CHARS, replyPreview as preview } from "./replyPreview";

describe("replyPreview", () => {
  it("keeps the line as long as the vectors say", () => {
    expect(spec.maxChars).toBe(REPLY_PREVIEW_MAX_CHARS);
  });

  it.each(spec.vectors)("$name", ({ content, spoiler, preview: line }) => {
    expect(preview(content, spoiler, (text) => text)).toBe(line);
  });

  it("writes names after spoilers are found, and none inside one", () => {
    const named = (text: string) => text.replaceAll("<@1>", "@a||b");
    expect(preview("<@1> said ||<@1> did it|| to <@1>", "[spoiler]", named)).toBe(
      "@a||b said [spoiler] to @a||b",
    );
  });
});
