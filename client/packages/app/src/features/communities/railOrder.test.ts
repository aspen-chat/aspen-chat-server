import type { RailFolder } from "@aspen/protocol";
import { describe, expect, it } from "vitest";
import vectors from "../../../../../../spec/rail_order_vectors.json";
import {
  arrangeRail,
  folderKey,
  moveInRail,
  railKey,
  railSequence,
  ungroupFolder,
  updateFolder,
  type RailLayout,
  type RailPlace,
  type RailUnit,
} from "./railOrder";

/** The rail as the vectors picture it: communities by key, a folder as `[a b]`, open as `[a b]+`. */
function shape(units: readonly RailUnit<RailPlace>[]): string {
  return units
    .map((unit) =>
      unit.kind === "community"
        ? railKey(unit.entry)
        : `[${unit.entries.map(railKey).join(" ")}]${unit.folder.open ? "+" : ""}`,
    )
    .join(" ");
}

/** A layout as the vectors write it, whose tints JSON types as plain strings. */
function layoutOf(layout: { order: string[]; folders: unknown[] }): RailLayout {
  return { order: layout.order, folders: layout.folders as RailFolder[] };
}

const fiveAtHome: RailPlace[] = ["a", "b", "c", "d", "e"].map((communityId) => ({
  domain: null,
  communityId,
}));
const newId = () => "new";

describe("rail keys", () => {
  it.each(vectors.keys)("keys $place.communityId as $key", ({ place, key }) => {
    expect(railKey(place)).toBe(key);
  });

  it.each(vectors.folderKeys)("keys folder $id as $key", ({ id, key }) => {
    expect(folderKey(id)).toBe(key);
  });
});

describe("arrangeRail", () => {
  it.each(vectors.arrange)("$name", (vector) => {
    const places = "places" in vector ? vector.places : fiveAtHome;
    const units = arrangeRail(places, layoutOf(vector.layout));
    expect(shape(units)).toBe(vector.shape);
    if ("sequence" in vector) {
      expect(railSequence(units)).toEqual(vector.sequence);
    }
  });
});

describe("moveInRail", () => {
  it.each(vectors.move)("$name", (vector) => {
    const moved = moveInRail(
      arrangeRail(fiveAtHome, layoutOf(vector.layout)),
      vector.dragged,
      { key: vector.key, position: vector.position as "before" | "after" | "on" },
      newId,
    );
    expect(moved === null ? null : shape(arrangeRail(fiveAtHome, moved))).toBe(vector.shape);
    if ("folders" in vector) {
      expect(moved?.folders).toEqual(vector.folders);
    }
  });
});

describe("updateFolder", () => {
  it.each(vectors.update)("$name", (vector) => {
    const changed = updateFolder(
      arrangeRail(fiveAtHome, layoutOf(vector.layout)),
      vector.folder,
      vector.change as Partial<Pick<RailFolder, "name" | "color" | "open">>,
    );
    expect(changed.folders).toEqual(vector.folders);
    expect(shape(arrangeRail(fiveAtHome, changed))).toBe(vector.shape);
  });
});

describe("ungroupFolder", () => {
  it.each(vectors.ungroup)("$name", (vector) => {
    const undone = ungroupFolder(arrangeRail(fiveAtHome, layoutOf(vector.layout)), vector.folder);
    expect(undone.folders).toEqual(vector.folders);
    expect(shape(arrangeRail(fiveAtHome, undone))).toBe(vector.shape);
  });
});
