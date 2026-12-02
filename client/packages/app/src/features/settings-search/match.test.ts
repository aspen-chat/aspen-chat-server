import { describe, expect, it } from "vitest";
import en from "@/i18n/locales/en.json";
import type { Messages } from "@/i18n/messages";
import { foldForSearch, queryWords, searchSettings } from "./match";
import { settingIndex } from "./settingEntries";

const m = en as Messages;

describe("foldForSearch", () => {
  it("takes accents and case off", () => {
    expect(foldForSearch("Configuración", "es")).toBe("configuracion");
  });

  it("finds full-width letters by their plain forms", () => {
    expect(foldForSearch("ＡＢＣ", "en")).toBe("abc");
  });

  it("lowercases by the language's rules", () => {
    expect(foldForSearch("İ", "tr")).toBe("i");
  });
});

describe("queryWords", () => {
  it("splits on any space and drops empty words", () => {
    expect(queryWords("  Two\u3000words ", "en")).toEqual(["two", "words"]);
  });
});

describe("searchSettings", () => {
  interface Context {
    allowed: boolean;
  }
  const entries = settingIndex<Context>()([
    {
      id: "hint",
      label: () => "Speaker",
      hint: () => "Plays notification sounds",
      place: () => ["Audio"],
    },
    { id: "label", label: () => "Notification sounds", place: () => ["Audio"] },
    {
      id: "tagged",
      label: () => "Microphone",
      place: () => ["Audio"],
      tags: () => "mic, input",
    },
    {
      id: "gated",
      label: () => "Delete community",
      place: () => ["Overview"],
      availability: (c) => (c.allowed ? "available" : "denied"),
    },
  ]);
  const ids = (query: string, allowed = true) =>
    searchSettings(entries, query, { allowed }, m, "en").map((f) => f.entry.id);

  it("finds nothing for an empty query", () => {
    expect(ids("   ")).toEqual([]);
  });

  it("lists matches in the label before matches elsewhere", () => {
    expect(ids("notification sounds")).toEqual(["label", "hint"]);
  });

  it("needs every word, in any order", () => {
    expect(ids("sounds plays")).toEqual(["hint"]);
    expect(ids("sounds camera")).toEqual([]);
  });

  it("finds an entry by its tags and its place", () => {
    expect(ids("mic")).toEqual(["tagged"]);
    expect(ids("audio")).toEqual(["hint", "label", "tagged"]);
  });

  it("lists what the reader may not use, marked", () => {
    const found = searchSettings(entries, "delete", { allowed: false }, m, "en");
    expect(found.map((f) => [f.entry.id, f.availability])).toEqual([["gated", "denied"]]);
    expect(ids("delete", true)).toEqual(["gated"]);
  });
});
