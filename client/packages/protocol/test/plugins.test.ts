// The shared vectors in `spec/plugin_text_vectors.json`, which the GPUI client's
// `aspen_client_core::plugins::plugin_text` runs too, so both clients show a plugin's text alike.

import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { pluginKey, pluginText } from "../src/plugins";
import type { PluginInfo } from "../src/storeTypes";

const vectors = JSON.parse(
  readFileSync(new URL("../../../../spec/plugin_text_vectors.json", import.meta.url), "utf8"),
) as {
  messages: Record<string, string>;
  cases: { name: string; key: string; args: Record<string, string>; text: string }[];
};

const plugin: PluginInfo = {
  id: "org.example.filter",
  version: "1.0.0",
  name: "Filter",
  description: "Filters",
  author: null,
  homepage: null,
  annotatesUsers: false,
  mode: "optIn",
  dms: false,
  principal: null,
  principalPermissions: [],
  communitySettings: [],
  channelTypes: [],
  messages: vectors.messages,
};

describe("plugin text vectors", () => {
  it.each(vectors.cases)("$name", ({ key, args, text }) => {
    expect(pluginText(plugin, { key, args })).toBe(text);
  });

  it("shows a key with nothing filled in as pluginText does", () => {
    expect(pluginKey(plugin, "watched")).toBe("Mentions %{word}");
    expect(pluginKey(plugin, "missing")).toBe("missing");
  });
});
