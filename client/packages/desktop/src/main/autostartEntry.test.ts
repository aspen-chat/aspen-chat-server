import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import { autostartEntry, execArgument } from "./autostartEntry.ts";

/** The entries the GPUI client's autostart writes too (`client/gpui/desktop/src/autostart.rs`). */
const vectors = JSON.parse(
  readFileSync(
    new URL("../../../../../spec/autostart_entry_vectors.json", import.meta.url),
    "utf8",
  ),
) as { cases: { description: string; executable: string; name: string; entry: string }[] };

void describe("execArgument", () => {
  void it("quotes a plain path", () => {
    assert.equal(execArgument("/opt/Aspen/aspen"), '"/opt/Aspen/aspen"');
  });

  void it("escapes what the quoting reserves and doubles a field code's percent", () => {
    assert.equal(execArgument('/home/a"b/$x`y\\z%f'), '"/home/a\\"b/\\$x\\`y\\\\z%%f"');
  });
});

void describe("autostartEntry", () => {
  void it("opens the app in the background", () => {
    const entry = autostartEntry("/home/me/Apps/Aspen 1.0.AppImage", "Aspen");
    assert.match(entry, /^Exec="\/home\/me\/Apps\/Aspen 1\.0\.AppImage" --background$/m);
    assert.match(entry, /^Type=Application$/m);
    assert.match(entry, /^Name=Aspen$/m);
  });

  void it("escapes a backslash once for the quoting and once for the string", () => {
    const entry = autostartEntry("/a\\b", "Aspen");
    // Quoting makes `\\`, and the string's own escaping makes each of those `\\`.
    assert.match(entry, /^Exec="\/a\\\\\\\\b" --background$/m);
  });

  void it("keeps a name to one line", () => {
    assert.match(autostartEntry("/a", "As\npen"), /^Name=As pen$/m);
  });

  for (const vector of vectors.cases) {
    void it(`writes ${vector.description.toLowerCase()} as spec/autostart_entry_vectors.json says`, () => {
      assert.equal(autostartEntry(vector.executable, vector.name), vector.entry);
    });
  }
});
