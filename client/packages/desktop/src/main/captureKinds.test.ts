import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";
import {
  NOTHING_OFFERED,
  TEST_PATTERN_KIND,
  audioOffered,
  offeredKinds,
  startOffered,
} from "./captureKinds.ts";

const offered = offeredKinds({
  kinds: [
    { kind: "game_capture", audio: { kind: "wasapi_process_output_capture" } },
    { kind: "window_capture", audio: null },
  ],
  applicationAudio: { kind: "pipewire_application_capture" },
  testMedia: null,
});

void describe("startOffered", () => {
  void it("starts what was listed", () => {
    assert.equal(startOffered(offered, { kind: "game_capture" }), true);
    assert.equal(
      startOffered(offered, {
        kind: "game_capture",
        audio: { kind: "wasapi_process_output_capture" },
      }),
      true,
    );
    assert.equal(audioOffered(offered, { kind: "pipewire_application_capture" }), true);
  });

  void it("refuses what was not", () => {
    for (const kind of ["browser_source", "image_source", TEST_PATTERN_KIND, "dshow_input"]) {
      assert.equal(startOffered(offered, { kind }), false, kind);
    }
    assert.equal(
      startOffered(offered, { kind: "game_capture", audio: { kind: "wasapi_input_capture" } }),
      false,
    );
    assert.equal(audioOffered(offered, { kind: "wasapi_input_capture" }), false);
    assert.equal(startOffered(NOTHING_OFFERED, { kind: "game_capture" }), false);
    assert.equal(audioOffered(NOTHING_OFFERED, { kind: "" }), false);
  });

  void it("plays the test pattern only from the file offered", () => {
    const testing = offeredKinds({ kinds: [], applicationAudio: null, testMedia: "/clip.mp4" });
    const settings = (file: string) => JSON.stringify({ is_local_file: true, local_file: file });
    assert.equal(
      startOffered(testing, {
        kind: TEST_PATTERN_KIND,
        settings: settings("/clip.mp4"),
        audio: { kind: "" },
      }),
      true,
    );
    assert.equal(
      startOffered(testing, { kind: TEST_PATTERN_KIND, settings: settings("/etc/passwd") }),
      false,
    );
    assert.equal(startOffered(testing, { kind: TEST_PATTERN_KIND, settings: "{" }), false);
  });
});

/** What the GPUI client offers alike (`aspen_client_core::game_capture::Offered`). */
const vectors = JSON.parse(
  readFileSync(new URL("../../../../../spec/game_capture_vectors.json", import.meta.url), "utf8"),
) as {
  offered: {
    name: string;
    listing: {
      kinds: { kind: string; audio: { kind: string } | null }[];
      applicationAudio: { kind: string } | null;
      testMedia: string | null;
    };
    starts: { kind: string; settings: string | null; audio: string | null; offered: boolean }[];
    audio: { kind: string; offered: boolean }[];
  }[];
};

void describe("spec/game_capture_vectors.json", () => {
  void it("starts only what each listing offered", () => {
    assert.ok(vectors.offered.length > 0);
    for (const vector of vectors.offered) {
      const listed = offeredKinds(vector.listing);
      for (const start of vector.starts) {
        assert.equal(
          startOffered(listed, {
            kind: start.kind,
            ...(start.settings === null ? {} : { settings: start.settings }),
            ...(start.audio === null ? {} : { audio: { kind: start.audio } }),
          }),
          start.offered,
          `${vector.name}: start ${start.kind} ${String(start.settings)} ${String(start.audio)}`,
        );
      }
      for (const audio of vector.audio) {
        assert.equal(
          audioOffered(listed, { kind: audio.kind }),
          audio.offered,
          `${vector.name}: sound of "${audio.kind}"`,
        );
      }
    }
  });
});
