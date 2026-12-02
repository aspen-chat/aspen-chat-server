import { describe, expect, it } from "vitest";
import { ADMIN_SETTINGS } from "./adminSettings";
import { COMMUNITY_SETTINGS } from "./communitySettings";
import { USER_SETTINGS } from "./userSettings";

/** Every component's source, which is where the anchors are. */
const sources = import.meta.glob<string>(["../../**/*.tsx", "!../../**/*.test.tsx"], {
  query: "?raw",
  import: "default",
  eager: true,
});

const INDEXES = { user: USER_SETTINGS, community: COMMUNITY_SETTINGS, admin: ADMIN_SETTINGS };

/** How many times `id` is written, as a string, in the components. */
function written(id: string): number {
  const literal = `"${id}"`;
  return Object.values(sources).reduce((count, text) => count + text.split(literal).length - 1, 0);
}

describe("the settings search's indexes", () => {
  for (const [name, entries] of Object.entries(INDEXES)) {
    it(`${name}: names each entry once`, () => {
      const ids = entries.map((entry) => entry.id);
      expect(new Set(ids).size).toBe(ids.length);
    });

    // An anchor names its id as a string (`settingAnchor("…")`, `setting="…"`, a table of
    // them), and its type admits only ids an index has; written once, it is on one element,
    // the one the search goes to.
    it(`${name}: has each entry anchored once in the components`, () => {
      expect(Object.keys(sources).length).toBeGreaterThan(100);
      const unanchored = entries.filter((entry) => written(entry.id) !== 1).map((e) => e.id);
      expect(unanchored).toEqual([]);
    });
  }
});
