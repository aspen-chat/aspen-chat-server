// The shared vectors in `spec/plugin_settings_vectors.json`, which the GPUI client's
// `aspen_client_core::plugins::settings` runs too, so a plugin's settings form starts from the
// same values and saves the same patch in both clients.

import type { SettingField } from "@aspen/protocol";
import { describe, expect, it } from "vitest";
import vectors from "../../../../../../spec/plugin_settings_vectors.json";
import {
  changedFields,
  clearable,
  initial,
  patchOf,
  textDraft,
  type Draft,
} from "./settingsDrafts";

const fields = vectors.fields as SettingField[];

function field(name: string): SettingField {
  const found = fields.find((f) => f.name === name);
  if (found === undefined) {
    throw new Error(`the vectors declare no field ${name}`);
  }
  return found;
}

/** An edit as the form makes it: text typed in one line or several, or a draft set directly. */
type Edit = { field: string } & ({ typed: string } | { lines: string } | { draft: Draft });

function drafted(edit: Edit): Draft {
  if ("typed" in edit) {
    return textDraft(edit.typed);
  }
  if ("lines" in edit) {
    return field(edit.field).type === "textList" ? edit.lines.split("\n") : edit.lines;
  }
  return edit.draft;
}

describe("plugin settings vectors", () => {
  it.each(vectors.initial)("starts $name", ({ field: name, values, draft }) => {
    expect(initial(field(name), values)).toEqual(draft);
  });

  it.each(vectors.clearable)(
    "offers clearing $name: $clearable",
    ({ field: name, secretSet, clearable: offered }) => {
      expect(clearable(field(name), secretSet)).toBe(offered);
    },
  );

  it.each(vectors.saves)("$name", ({ values, edits, clearing, patch }) => {
    const drafts: Record<string, Draft> = Object.fromEntries(
      fields.map((f) => [f.name, initial(f, values)]),
    );
    for (const edit of edits as Edit[]) {
      drafts[edit.field] = drafted(edit);
    }
    const cleared = new Set(clearing);
    expect(patchOf(changedFields(fields, drafts, values, cleared), drafts, cleared)).toEqual(patch);
  });
});
