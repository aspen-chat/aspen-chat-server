import type { CaptureOffer, ExternalAudio, ExternalShare } from "@aspen/protocol";

/**
 * Game capture on the desktop shell. The Electron main process runs the libobs helper (see
 * `packages/desktop/native/capture`), which captures a game or window, encodes it to
 * H.264, and sends it straight to the voice server over a WebRTC connection of its own, the
 * capture connection; the renderer only passes the voice server's offers of that connection to
 * the helper and its answers back. On Windows and macOS it captures a game's picture and its
 * sound; on Linux it captures one application's sound only, and the picture is the browser's own
 * screen share. Nothing here exists in a browser:
 * `gameCaptureBridge()` is `null` there.
 */

export interface CaptureTarget {
  readonly name: string;
  readonly value: string;
}

/** An application playing sound, as the platform lists them (Linux, through PipeWire). */
export interface AudioTarget {
  /** The application's name; empty when it gave none. */
  readonly name: string;
  readonly pid: number | null;
  /** The audio source's settings that capture it. */
  readonly settings: Readonly<Record<string, unknown>>;
}

/**
 * An audio source: pointed at a captured window's application through `property`, which takes
 * the window's value, when `targets` is null; otherwise at one of `targets`, chosen on its own.
 * An empty `kind` (and `property`) is the sound the picture's own source makes, as macOS's
 * application capture takes it from the same stream as the picture.
 */
export interface AudioKind {
  readonly kind: string;
  readonly property: string;
  readonly targets: readonly AudioTarget[] | null;
}

export interface CaptureKind {
  /** The libobs source id, such as `game_capture`. */
  readonly kind: string;
  /** The setting that names the window. */
  readonly property: string;
  readonly targets: readonly CaptureTarget[];
  /** The audio source for the captured window's application, where this platform has one. */
  readonly audio: AudioKind | null;
}

/**
 * What the shell can capture: the game capture kinds (none on Linux), the applications whose
 * sound can be captured on its own (Linux only), and in development a clip to test with.
 */
export interface CaptureCatalogue {
  readonly kinds: readonly CaptureKind[];
  readonly applicationAudio: AudioKind | null;
  readonly testMedia: string | null;
}

/** One application's sound for the helper to send as Opus. */
export interface AudioCaptureStart {
  readonly kind: string;
  readonly settings?: string;
  readonly bitrateKbps?: number;
}

export interface CaptureStart {
  readonly kind: string;
  readonly settings?: string;
  readonly width?: number;
  readonly height?: number;
  readonly fps?: number;
  readonly bitrateKbps?: number;
  /** The voice server's first offer of the capture connection. */
  readonly offer: string;
  /** The application's sound, sent on the same connection. */
  readonly audio?: AudioCaptureStart;
}

/** The preload bridge's game capture surface. */
export interface GameCaptureBridge {
  kinds(): Promise<CaptureCatalogue>;
  /** Starts a capture; resolves to the capture connection's answer to the first offer. */
  start(options: CaptureStart): Promise<string>;
  /** Captures one application's sound alone. */
  startAudio(options: {
    readonly audio: AudioCaptureStart;
    readonly offer: string;
  }): Promise<string>;
  /** Answers a later offer of the running capture's connection. */
  answer(offer: string): Promise<string>;
  stop(): Promise<void>;
  /** The capture ended without being asked to: the program it showed exited, or the helper died. */
  onEnded(listener: () => void): () => void;
}

export function gameCaptureBridge(): GameCaptureBridge | null {
  return window.aspenDesktop?.gameCapture ?? null;
}

/**
 * What to capture: a source kind and the settings that point it at one target, and the audio
 * source that captures the same application's sound when the platform has one. An audio kind
 * of `""` means no source of its own: the sound the video source itself produces, as a media
 * file does.
 */
export interface CaptureChoice {
  readonly kind: string;
  readonly settings: Record<string, unknown>;
  readonly audio: { readonly kind: string; readonly settings: Record<string, unknown> } | null;
}

/**
 * The settings that make a capture kind capture one window, in each source's own vocabulary:
 * `game_capture` wants a capture mode along with the window, and macOS's `screen_capture`
 * captures an application (type 2), every window it has. The audio source, where the platform
 * has one of its own, is pointed at the same window.
 */
export function captureChoice(kind: CaptureKind, target: CaptureTarget): CaptureChoice {
  const settings: Record<string, unknown> = { [kind.property]: target.value };
  if (kind.kind === "game_capture") {
    settings.capture_mode = "window";
  } else if (kind.kind === "screen_capture") {
    settings.type = 2;
  }
  const audio =
    kind.audio === null
      ? null
      : {
          kind: kind.audio.kind,
          settings: kind.audio.property === "" ? {} : { [kind.audio.property]: target.value },
        };
  return { kind: kind.kind, settings, audio };
}

/** How often the dialog lists the applications playing sound again while it is open. */
export const AUDIO_REFRESH_MS = 500;

/** The audio choice that sends no application's sound. */
export const NO_AUDIO = "none";

/**
 * A key naming one application across refreshes of the list: its process, or its name when it
 * gave no process id, as the helper groups them.
 */
export function audioTargetKey(target: AudioTarget): string {
  return target.pid === null ? `name:${target.name}` : `pid:${String(target.pid)}`;
}

/** Which application's sound is selected, and whether the sharer picked it themself. */
export interface AudioChoice {
  readonly key: string;
  readonly chosen: boolean;
}

/**
 * The selection once the applications playing sound are listed again. Until the sharer picks,
 * the only application playing is preselected, being the likely game, and none when several
 * or none play. A pick stands while its application is listed and falls to no audio when it
 * goes, rather than moving to some other application's sound.
 */
export function refreshAudioChoice(
  choice: AudioChoice,
  targets: readonly AudioTarget[],
): AudioChoice {
  if (!choice.chosen) {
    const only = targets.length === 1 ? targets[0] : undefined;
    return { key: only === undefined ? NO_AUDIO : audioTargetKey(only), chosen: false };
  }
  const listed =
    choice.key === NO_AUDIO || targets.some((target) => audioTargetKey(target) === choice.key);
  return listed ? choice : { key: NO_AUDIO, chosen: true };
}

/** Whether two listings name the same applications with the same settings, in the same order. */
export function sameAudioTargets(
  a: readonly AudioTarget[] | null,
  b: readonly AudioTarget[] | null,
): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

/**
 * A test pattern for trying the pipeline without a game: the media file the shell names,
 * looping through libobs's media source, picture and sound both.
 */
export function testPattern(testMedia: string): CaptureChoice {
  return {
    kind: "ffmpeg_source",
    settings: { is_local_file: true, local_file: testMedia, looping: true, hw_decode: false },
    audio: { kind: "", settings: {} },
  };
}

/**
 * A picture the game dialog offers: a target, named by its own name, or the test pattern
 * (`target` null), which the app names in its own words.
 */
export interface CaptureOption {
  readonly id: string;
  readonly target: string | null;
  readonly choice: CaptureChoice;
}

/**
 * The pictures the game dialog offers, in the order shown: one per target, since the helper
 * lists its kinds best first (`KINDS` in its `obs/capture.rs`), and a window two kinds can
 * capture (a game, which Windows's game capture and window capture both list) is offered by the
 * first, whose capture falls back on the other's where it must; then the test pattern. A target
 * is known by its value, which the kinds share. `spec/game_capture_vectors.json` holds the GPUI
 * client's `Catalogue::picture_options` to the same.
 */
export function captureOptions(catalogue: CaptureCatalogue): CaptureOption[] {
  const options: CaptureOption[] = [];
  const offered = new Set<string>();
  for (const kind of catalogue.kinds) {
    for (const target of kind.targets) {
      if (offered.has(target.value)) {
        continue;
      }
      offered.add(target.value);
      options.push({
        id: `${kind.kind}:${target.value}`,
        target: target.name,
        choice: captureChoice(kind, target),
      });
    }
  }
  if (catalogue.testMedia !== null) {
    options.push({ id: "test-pattern", target: null, choice: testPattern(catalogue.testMedia) });
  }
  return options;
}

/**
 * The helper's `start` options for `choice` (the offer left out), with its sound when `withAudio`
 * and the choice has a source for it.
 */
export function captureStart(
  choice: CaptureChoice,
  withAudio: boolean,
): Omit<CaptureStart, "offer"> {
  const audio = withAudio ? choice.audio : null;
  return {
    kind: choice.kind,
    settings: JSON.stringify(choice.settings),
    width: 1920,
    height: 1080,
    fps: 60,
    bitrateKbps: 12000,
    ...(audio === null
      ? {}
      : { audio: { kind: audio.kind, settings: JSON.stringify(audio.settings) } }),
  };
}

/**
 * A sender outside the browser through the helper: the first offer of the capture connection
 * starts the capture with `start`, each later one is answered by the running capture, and
 * `stop` ends it. `onEnded` is called when the capture ends mid-share (its program exited, or the
 * helper died), so the caller can end the share.
 */
function helperSender(
  bridge: GameCaptureBridge,
  start: (offer: string) => Promise<string>,
  onEnded: () => void,
): ExternalAudio {
  let unsubscribe: (() => void) | null = null;
  let started = false;
  return {
    async answer(offer: CaptureOffer) {
      if (started) {
        return bridge.answer(offer.sdp);
      }
      started = true;
      unsubscribe = bridge.onEnded(onEnded);
      try {
        return await start(offer.sdp);
      } catch (error) {
        unsubscribe();
        unsubscribe = null;
        throw error;
      }
    },
    stop() {
      unsubscribe?.();
      unsubscribe = null;
      void bridge.stop();
    },
  };
}

/**
 * A game capture as an external share for `VoiceCall.startExternalScreenShare`, with the
 * application's sound when `withAudio` and the choice has a source for it.
 */
export function gameCaptureShare(
  bridge: GameCaptureBridge,
  choice: CaptureChoice,
  withAudio: boolean,
  onEnded: () => void,
): ExternalShare {
  const start = captureStart(choice, withAudio);
  const sender = helperSender(bridge, (offer) => bridge.start({ ...start, offer }), onEnded);
  return { ...sender, audio: start.audio !== undefined };
}

/**
 * One application's sound, captured by the helper, as the external audio of a browser screen
 * share (`VoiceCall.startScreenShare({ audio })`).
 */
export function applicationAudioShare(
  bridge: GameCaptureBridge,
  kind: AudioKind,
  application: AudioTarget,
  onEnded: () => void,
): ExternalAudio {
  return helperSender(
    bridge,
    (offer) =>
      bridge.startAudio({
        audio: { kind: kind.kind, settings: JSON.stringify(application.settings) },
        offer,
      }),
    onEnded,
  );
}
