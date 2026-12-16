import type { SyncStatus } from "@aspen/protocol";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import vectors from "../../../../../../spec/notification_vectors.json";
import {
  DISCONNECTED_GRACE_MS,
  watchConnectionSounds,
  type ConnectionSoundSource,
} from "./connectionSounds";
import {
  ReadBudget,
  SERVER_TEXT_WAIT_MS,
  TEXT_READ_EVERY_MS,
  TEXT_READS_AT_ONCE,
} from "./messageBody";
import { MAX_PLAYING_PER_SOUND, REPEAT_GAP_MS, SOUND_FILES, type Sound } from "./sounds";
import { END_GRACE_MS, KEEP_AWAKE_MS, START_LIMIT_MS, WAKE_SECONDS } from "./speakers";

describe("telling of messages, as the GPUI client does", () => {
  it("waits for and budgets the deployment's wording as the vectors say", () => {
    expect(SERVER_TEXT_WAIT_MS).toBe(vectors.serverTextWaitMs);
    expect(TEXT_READS_AT_ONCE).toBe(vectors.textReadsAtOnce);
    expect(TEXT_READ_EVERY_MS).toBe(vectors.textReadEveryMs);
  });

  it.each(vectors.readBudget)("$name", (budgetCase) => {
    const budget = new ReadBudget();
    if ("takes" in budgetCase && budgetCase.takes !== undefined) {
      for (const [at, allowed] of budgetCase.takes as [number, boolean][]) {
        expect(budget.take(at), `at ${at}`).toBe(allowed);
      }
      return;
    }
    const { everyMs, untilMs, taken } = budgetCase as {
      everyMs: number;
      untilMs: number;
      taken: number;
    };
    let allowed = 0;
    for (let at = 0; at < untilMs; at += everyMs) {
      if (budget.take(at)) {
        allowed += 1;
      }
    }
    expect(allowed).toBe(taken);
  });
});

describe("a deployment's connection, as the GPUI client hears it", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("waits the vectors' grace", () => {
    expect(DISCONNECTED_GRACE_MS).toBe(vectors.disconnectedGraceMs);
  });

  it.each(vectors.connectionSounds)("$name", ({ steps, played }) => {
    let status: SyncStatus = "live";
    const listeners = new Set<() => void>();
    const sync: ConnectionSoundSource = {
      get status() {
        return status;
      },
      subscribe: (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
    };
    const heard: { at: number; sound: Sound }[] = [];
    vi.setSystemTime(0);
    watchConnectionSounds(sync, (sound) => heard.push({ at: Date.now(), sound }));
    for (const step of steps) {
      vi.advanceTimersByTime(step.at - Date.now());
      status = step.status as SyncStatus;
      for (const listener of listeners) {
        listener();
      }
    }
    vi.advanceTimersByTime(vectors.disconnectedGraceMs * 2);
    expect(heard).toEqual(played);
  });
});

describe("the app's own sounds, as the GPUI client plays them", () => {
  it.each(vectors.sounds)("plays $sound from $file", ({ sound, file, repeatGapMs }) => {
    expect(SOUND_FILES[sound as Sound]).toBe(file);
    expect(REPEAT_GAP_MS[sound as Sound] ?? 0).toBe(repeatGapMs);
  });

  it("names every sound the vectors do", () => {
    expect(Object.keys(SOUND_FILES).sort()).toEqual(
      vectors.sounds.map(({ sound }) => sound).sort(),
    );
  });

  it("wakes, keeps, and gives up on a speaker as the vectors say", () => {
    expect(MAX_PLAYING_PER_SOUND).toBe(vectors.maxPlayingPerSound);
    expect(WAKE_SECONDS * 1000).toBe(vectors.wakeMs);
    expect(KEEP_AWAKE_MS).toBe(vectors.keepAwakeMs);
    expect(START_LIMIT_MS).toBe(vectors.startLimitMs);
    expect(END_GRACE_MS).toBe(vectors.endGraceMs);
  });
});
