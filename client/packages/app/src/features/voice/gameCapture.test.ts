import { describe, expect, it } from "vitest";
import vectors from "../../../../../../spec/game_capture_vectors.json";
import {
  applicationAudioShare,
  audioTargetKey,
  captureChoice,
  captureOptions,
  captureStart,
  gameCaptureShare,
  NO_AUDIO,
  refreshAudioChoice,
  testPattern,
  type CaptureCatalogue,
  type GameCaptureBridge,
} from "./gameCapture";

/** The voice server's offers of the capture connection, by revision. */
function offer(revision: number) {
  return { revision, sdp: `offer ${String(revision)}`, sections: [] };
}

/** A bridge that records what it is asked to do and lets a test end the capture. */
function recordingBridge(fail?: Error) {
  const calls: string[] = [];
  const ended: { listener: (() => void) | null } = { listener: null };
  const bridge: GameCaptureBridge = {
    kinds: () => Promise.resolve({ kinds: [], applicationAudio: null, testMedia: null }),
    start: (options) => {
      const audio = options.audio === undefined ? "none" : options.audio.kind;
      calls.push(`start ${options.kind} (${options.offer}) audio=${audio}`);
      return fail === undefined
        ? Promise.resolve(`answer to ${options.offer}`)
        : Promise.reject(fail);
    },
    startAudio: ({ audio, offer: sdp }) => {
      calls.push(`startAudio ${audio.kind} ${audio.settings ?? ""} (${sdp})`);
      return fail === undefined ? Promise.resolve(`answer to ${sdp}`) : Promise.reject(fail);
    },
    answer: (sdp) => {
      calls.push(`answer (${sdp})`);
      return Promise.resolve(`answer to ${sdp}`);
    },
    stop: () => {
      calls.push("stop");
      return Promise.resolve();
    },
    onEnded: (listener) => {
      ended.listener = listener;
      return () => {
        ended.listener = null;
      };
    },
  };
  return { bridge, calls, ended };
}

describe("captureChoice", () => {
  it("speaks each source's vocabulary and points the audio source at the same window", () => {
    const game = {
      kind: "game_capture",
      property: "window",
      targets: [],
      audio: { kind: "wasapi_process_output_capture", property: "window", targets: null },
    };
    expect(captureChoice(game, { name: "Doom", value: "Doom:Class:doom.exe" })).toEqual({
      kind: "game_capture",
      settings: { capture_mode: "window", window: "Doom:Class:doom.exe" },
      audio: {
        kind: "wasapi_process_output_capture",
        settings: { window: "Doom:Class:doom.exe" },
      },
    });
    const mac = {
      kind: "screen_capture",
      property: "application",
      targets: [],
      audio: { kind: "", property: "", targets: null },
    };
    // The application capture's own sound: no source of its own, so nothing to point at.
    expect(captureChoice(mac, { name: "Doom", value: "com.id.doom" })).toEqual({
      kind: "screen_capture",
      settings: { type: 2, application: "com.id.doom" },
      audio: { kind: "", settings: {} },
    });
    const silent = { kind: "window_capture", property: "window", targets: [], audio: null };
    expect(captureChoice(silent, { name: "Doom", value: "w" }).audio).toBeNull();
  });

  it("plays the shell's clip with its sound", () => {
    expect(testPattern("/tmp/clip.mp4")).toEqual({
      kind: "ffmpeg_source",
      settings: {
        is_local_file: true,
        local_file: "/tmp/clip.mp4",
        looping: true,
        hw_decode: false,
      },
      audio: { kind: "", settings: {} },
    });
  });
});

describe("gameCaptureShare", () => {
  it("starts the helper with the first offer, answers the next through it, and stops it, watching for its death meanwhile", async () => {
    const { bridge, calls, ended } = recordingBridge();
    let endings = 0;
    const share = gameCaptureShare(
      bridge,
      { kind: "color_source", settings: {}, audio: { kind: "", settings: {} } },
      true,
      () => {
        endings += 1;
      },
    );
    expect(share.audio).toBe(true);
    expect(await share.answer(offer(1))).toBe("answer to offer 1");
    expect(await share.answer(offer(2))).toBe("answer to offer 2");
    expect(calls).toEqual(["start color_source (offer 1) audio=", "answer (offer 2)"]);
    ended.listener?.();
    expect(endings).toBe(1);
    share.stop();
    expect(calls.at(-1)).toBe("stop");
    expect(ended.listener).toBeNull();
  });

  it("leaves audio out when the user declines it, and stops watching when the helper refuses", async () => {
    const { bridge, calls, ended } = recordingBridge(new Error("no such source"));
    const declined = gameCaptureShare(
      bridge,
      { kind: "nope", settings: {}, audio: { kind: "x", settings: {} } },
      false,
      () => undefined,
    );
    expect(declined.audio).toBe(false);
    await expect(declined.answer(offer(1))).rejects.toThrow("no such source");
    expect(calls).toEqual(["start nope (offer 1) audio=none"]);
    expect(ended.listener).toBeNull();
  });
});

describe("applicationAudioShare", () => {
  const kind = { kind: "aspen_pipewire_app_audio", property: "", targets: [] };
  const doom = { name: "doom.exe", pid: 20, settings: { application: "doom.exe", pid: 20 } };

  it("captures the chosen application's sound alone on the connection the first offer offers", async () => {
    const { bridge, calls, ended } = recordingBridge();
    let endings = 0;
    const audio = applicationAudioShare(bridge, kind, doom, () => {
      endings += 1;
    });
    expect(await audio.answer(offer(1))).toBe("answer to offer 1");
    expect(calls).toEqual([
      'startAudio aspen_pipewire_app_audio {"application":"doom.exe","pid":20} (offer 1)',
    ]);
    ended.listener?.();
    expect(endings).toBe(1);
    audio.stop();
    expect(calls.at(-1)).toBe("stop");
    expect(ended.listener).toBeNull();
  });

  it("stops watching the helper when it refuses", async () => {
    const { bridge, ended } = recordingBridge(new Error("PipeWire did not answer"));
    const audio = applicationAudioShare(bridge, kind, doom, () => undefined);
    await expect(audio.answer(offer(1))).rejects.toThrow("PipeWire did not answer");
    expect(ended.listener).toBeNull();
  });
});

describe("refreshAudioChoice", () => {
  const game = { name: "Doom", pid: 42, settings: { pid: 42 } };
  const music = { name: "Music", pid: 7, settings: { pid: 7 } };
  const nameless = { name: "Radio", pid: null, settings: { name: "Radio" } };

  it("names an application by its process, or by name without one", () => {
    expect(audioTargetKey(game)).toBe("pid:42");
    expect(audioTargetKey(nameless)).toBe("name:Radio");
  });

  it("preselects the only application playing until the sharer picks", () => {
    const none = { key: NO_AUDIO, chosen: false };
    const one = refreshAudioChoice(none, [game]);
    expect(one).toEqual({ key: "pid:42", chosen: false });
    expect(refreshAudioChoice(one, [game, music])).toEqual(none);
    expect(refreshAudioChoice(one, [])).toEqual(none);
  });

  it("keeps a pick while its application plays, wherever it moves in the list", () => {
    const picked = { key: "pid:42", chosen: true };
    expect(refreshAudioChoice(picked, [music, game])).toBe(picked);
    expect(refreshAudioChoice(picked, [game])).toBe(picked);
  });

  it("falls to no audio when the picked application goes, and never picks another", () => {
    expect(refreshAudioChoice({ key: "pid:42", chosen: true }, [music])).toEqual({
      key: NO_AUDIO,
      chosen: true,
    });
    const silent = { key: NO_AUDIO, chosen: true };
    expect(refreshAudioChoice(silent, [game])).toBe(silent);
  });
});

describe("spec/game_capture_vectors.json", () => {
  it("follows the listing as the vectors say, as the GPUI client's AudioChoice does", () => {
    expect(vectors.audioChoices.length).toBeGreaterThan(0);
    for (const vector of vectors.audioChoices) {
      expect(refreshAudioChoice(vector.choice, vector.targets), vector.name).toEqual(vector.next);
    }
  });
});

describe("spec/game_capture_vectors.json pictures", () => {
  it("offers each picture once, as the GPUI client's Catalogue::picture_options does", () => {
    expect(vectors.options.length).toBeGreaterThan(0);
    for (const vector of vectors.options) {
      const catalogue = { ...vector.listing, applicationAudio: null } as CaptureCatalogue;
      expect(captureOptions(catalogue), vector.name).toEqual(vector.options);
    }
  });

  it("starts a choice as the GPUI client's CaptureChoice::start does", () => {
    expect(vectors.starts.length).toBeGreaterThan(0);
    for (const vector of vectors.starts) {
      const start = captureStart(vector.choice, vector.withAudio);
      const read = {
        ...start,
        settings: JSON.parse(start.settings ?? "null") as unknown,
        ...(start.audio === undefined
          ? {}
          : {
              audio: {
                kind: start.audio.kind,
                settings: JSON.parse(start.audio.settings ?? "null") as unknown,
              },
            }),
      };
      expect(read, vector.name).toEqual(vector.start);
    }
  });
});
