import { allowLoopbackPlainText, plainFileName, type LinkPreview } from "@aspen/protocol";
import { afterEach, describe, expect, it } from "vitest";
import spec from "../../../../../../spec/media_vectors.json";
import { mailtoUrl, mediaUrl, messageLinkUrl, webPageUrl } from "@/features/layout/safeUrl";
import { linkPictures } from "@/features/messages/linkPictures";
import {
  NAMED_FILES,
  PLAIN_EXTENSIONS,
  TEXT_EXTENSIONS,
  TEXT_TYPES,
  headLines,
  textLanguage,
} from "@/features/messages/textPreview";
import { NEEDS_PARENT, PLAYER_HOSTS, playerSrc } from "@/features/messages/video";

// The vectors `spec/media_vectors.json` holds this client and the GPUI client's
// `aspen_client_core::media` and `safe_url` to.
describe("media vectors", () => {
  afterEach(() => {
    allowLoopbackPlainText(false);
  });

  it("lists the text files and players the GPUI client does", () => {
    expect([...TEXT_TYPES]).toEqual(spec.textFiles.types);
    expect([...TEXT_EXTENSIONS]).toEqual(spec.textFiles.extensions);
    expect([...PLAIN_EXTENSIONS]).toEqual(spec.textFiles.plainExtensions);
    expect(NAMED_FILES).toEqual(spec.textFiles.namedFiles);
    expect([...PLAYER_HOSTS]).toEqual(spec.playerHosts);
    expect([...NEEDS_PARENT]).toEqual(spec.needsParent);
  });

  it.each(spec.plainFileName)("shows $name plainly", ({ name, shown }) => {
    expect(plainFileName(name)).toBe(shown);
  });

  it.each(spec.textLanguage)("reads $fileName ($mimeType)", ({ fileName, mimeType, language }) => {
    expect(textLanguage(fileName, mimeType)).toBe(language === false ? undefined : language);
  });

  it.each(spec.headLines)("heads $text", ({ text, complete, maxLines, head }) => {
    expect(headLines(text, complete, maxLines)).toEqual(head);
  });

  it.each(spec.safeUrls)("checks $url", (vector) => {
    expect(webPageUrl(vector.url) ?? null).toBe(vector.webPage);
    expect(messageLinkUrl(vector.url) ?? null).toBe(vector.messageLink);
    expect(mediaUrl(vector.url) ?? null).toBe(vector.media);
    allowLoopbackPlainText(true);
    expect(mediaUrl(vector.url) ?? null).toBe(vector.mediaLoopback);
  });

  it.each(spec.mailto)("mails $address", ({ address, url }) => {
    expect(mailtoUrl(address)).toBe(url);
  });

  it.each(spec.playerSrc)("frames $src from $hostname", ({ src, hostname, player }) => {
    expect(playerSrc(src, hostname)).toBe(player);
  });

  it.each(spec.linkPictures)("$name", (vector) => {
    const previews = vector.previews.map((preview): LinkPreview => ({
      ...preview,
      imageUrl: mediaUrl(preview.imageUrl) ?? null,
    }));
    const sorted = linkPictures(vector.content, previews);
    expect(
      sorted.pictures.map(({ src, name, width, height }) => ({
        src,
        name,
        width: width ?? null,
        height: height ?? null,
      })),
    ).toEqual(vector.pictures);
    expect(
      sorted.cards.map((card) => ({
        url: card.url,
        imageUrl: card.imageUrl,
        spoilered: sorted.isSpoilered(card),
      })),
    ).toEqual(vector.cards);
    expect(sorted.pictureOnly).toBe(vector.pictureOnly);
  });
});
