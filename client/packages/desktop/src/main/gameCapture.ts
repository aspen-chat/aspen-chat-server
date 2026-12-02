import { app, ipcMain, type WebContents } from "electron";
import { spawn, type ChildProcess } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import {
  NOTHING_OFFERED,
  audioOffered,
  offeredKinds,
  startOffered,
  type Offered,
} from "./captureKinds";
import { parseReply, type Answer, type Reply } from "./captureReplies";
import { logTime } from "./logTime";

/**
 * Game capture through libobs, for the renderer. The helper `aspen-capture` (the Rust
 * crate in `native/capture`) captures a game or window, encodes it to H.264, and sends it
 * straight to the voice server over a WebRTC connection of its own, the capture connection,
 * whose offers the renderer passes in (the first with `start` or `startAudio`, each later one
 * with `answer`) and whose answers it passes back; the shell never touches the video. On Linux
 * it captures only one application's sound (`startAudio`), since there the picture comes from
 * the browser's own screen share; on Windows and macOS it captures a game's picture with its
 * sound (`start`). The helper is a process of its own, spawned on first use and
 * spoken to over its pipes: one JSON request per line on its stdin, one JSON reply per line on
 * its stdout (the requests are described at the top of the crate's `main.rs`). The helper answers
 * every request, one it cannot read with a failure, and a line that is not a reply is logged
 * (`captureReplies.ts`). One capture runs at a time, for one renderer, and only of a kind the
 * helper listed (`captureKinds.ts`). Without the helper on disk (a build without libobs) the
 * bridge reports no capture kinds and the app shows no game option.
 */

export interface CaptureTarget {
  name: string;
  value: string;
}

/** An application playing sound, where the platform lists them (Linux, through PipeWire). */
export interface AudioTarget {
  name: string;
  pid: number | null;
  settings: Record<string, unknown>;
}

/**
 * An audio source: pointed at a captured window's application through `property`, which takes
 * the window's value, when `targets` is null; otherwise at one of the applications listed in
 * `targets`, chosen on its own.
 */
export interface AudioKind {
  kind: string;
  property: string;
  targets: AudioTarget[] | null;
}

export interface CaptureKind {
  kind: string;
  property: string;
  targets: CaptureTarget[];
  /** The audio source for the captured window's application, where this platform has one. */
  audio: AudioKind | null;
}

/**
 * What the renderer learns about capture: the game capture kinds, the applications whose sound
 * can be captured on its own (Linux, where the picture comes from the browser's screen share),
 * and in development a clip to test with.
 */
export interface CaptureCatalogue {
  kinds: CaptureKind[];
  applicationAudio: AudioKind | null;
  /** A media file to capture as a test pattern, named by `ASPEN_TEST_MEDIA`; development only. */
  testMedia: string | null;
}

/** The sound of one application, sent as Opus on the capture connection. */
export interface AudioOptions {
  kind: string;
  settings?: string;
  bitrateKbps?: number;
}

/** A capture of one application's sound alone, and the capture connection's first offer. */
export interface AudioStartOptions {
  audio: AudioOptions;
  offer: string;
}

export interface StartOptions {
  kind: string;
  settings?: string;
  width?: number;
  height?: number;
  fps?: number;
  bitrateKbps?: number;
  /** The voice server's first offer of the capture connection. */
  offer: string;
  /** The application's audio, sent on the same connection, when wanted and available. */
  audio?: AudioOptions;
}

export const CAPTURE_KINDS_CHANNEL = "voice:capture-kinds";
export const CAPTURE_START_CHANNEL = "voice:capture-start";
export const CAPTURE_START_AUDIO_CHANNEL = "voice:capture-start-audio";
export const CAPTURE_ANSWER_CHANNEL = "voice:capture-answer";
export const CAPTURE_STOP_CHANNEL = "voice:capture-stop";
/** Sent to the renderer whose capture ended without it asking: the helper died. */
export const CAPTURE_ENDED_CHANNEL = "voice:capture-ended";

/**
 * Built by `pnpm build:native` next to the crate in development. A packaged build carries it as
 * a resource, or on macOS in `Contents/MacOS` beside the app's own executable, where OBS's
 * modules find their libraries (`electron-builder.yml`).
 */
function helperPath(): string | null {
  const name = process.platform === "win32" ? "aspen-capture.exe" : "aspen-capture";
  const packaged =
    process.platform === "darwin"
      ? join(dirname(process.execPath), name)
      : join(process.resourcesPath, name);
  const candidates = [packaged, join(app.getAppPath(), "native", name)];
  return candidates.find((candidate) => existsSync(candidate)) ?? null;
}

/**
 * The libobs the Windows build ships (`scripts/fetch-libobs.mjs`): `bin/64bit` with the
 * libraries, `obs-plugins/64bit` with the modules, and `data`. Packaged builds carry it as a
 * resource; in development it is beside the crate. Elsewhere `null`.
 */
function bundledWindowsLibobs(): string | null {
  if (process.platform !== "win32") {
    return null;
  }
  const candidates = [
    join(process.resourcesPath, "libobs"),
    join(app.getAppPath(), "native", "libobs"),
  ];
  return (
    candidates.find((candidate) => existsSync(join(candidate, "bin", "64bit", "obs.dll"))) ?? null
  );
}

/**
 * The OBS modules the macOS build ships, each a bundle holding its data too: the app's
 * `Contents/PlugIns`, or in development those `fetch-libobs.mjs` fetched for this architecture,
 * beside the crate, which the development helper's rpath also names (its `build.rs`).
 * Elsewhere `null`.
 */
function bundledMacPlugins(): string | null {
  if (process.platform !== "darwin") {
    return null;
  }
  const candidates = [
    join(dirname(process.execPath), "..", "PlugIns"),
    join(app.getAppPath(), "native", "libobs-mac", process.arch, "PlugIns"),
  ];
  return candidates.find((candidate) => existsSync(join(candidate, "mac-capture.plugin"))) ?? null;
}

/**
 * Where the bundled libobs's modules and data are, named in every request; empty without one.
 * Read for each request rather than kept from starting the helper, since the first request is
 * built before the helper starts.
 */
function libobsDirs(): { pluginDir?: string; dataDir?: string } {
  const windows = bundledWindowsLibobs();
  if (windows !== null) {
    return { pluginDir: join(windows, "obs-plugins", "64bit"), dataDir: join(windows, "data") };
  }
  const mac = bundledMacPlugins();
  return mac === null ? {} : { pluginDir: mac };
}

/** The capture connection's answer a reply carries, which a start and an `answer` must. */
function answerOf(reply: Answer): string {
  if (reply.type !== "done" || reply.answer === undefined) {
    throw new Error(`the capture helper answered an offer with "${reply.type}" and no answer`);
  }
  return reply.answer;
}

class CaptureHost {
  #child: ChildProcess | null = null;
  #owner: WebContents | null = null;
  #nextId = 1;
  /** What the last listing offered, the only kinds a capture may be started with. */
  #offered: Offered = NOTHING_OFFERED;
  readonly #pending = new Map<
    number,
    { resolve: (answer: Answer) => void; reject: (reason: Error) => void }
  >();

  #process(): ChildProcess | null {
    if (this.#child !== null) {
      return this.#child;
    }
    const helper = helperPath();
    if (helper === null) {
      return null;
    }
    // On Windows the helper finds obs.dll through the PATH (and the rest from obs.dll's
    // directory, `run_from_libobs_directory` in its `obs/startup.rs`); on macOS it finds
    // libobs.framework through its rpath. Either way it is told where the modules and their data
    // are with every request (`libobsDirs`).
    const libobs = bundledWindowsLibobs();
    const env =
      libobs === null
        ? process.env
        : { ...process.env, PATH: `${join(libobs, "bin", "64bit")};${process.env.PATH ?? ""}` };
    // windowsHide: the shell itself has no console, and Windows would give the child one.
    const child = spawn(helper, [], {
      stdio: ["pipe", "pipe", "pipe"],
      env,
      windowsHide: true,
    });
    // The helper's own lines and libobs's, each with the time it was written, so a log taken
    // while a capture misbehaves lines up with what the reader did.
    createInterface({ input: child.stderr }).on("line", (line) => {
      process.stderr.write(`${logTime(new Date())} ${line}\n`);
    });
    // stdout is a pipe, so it is present; readline turns it into whole lines.
    createInterface({ input: child.stdout }).on("line", (line) => {
      const reply = parseReply(line);
      if (reply === null) {
        console.warn("the capture helper wrote a line that is not a reply:", line);
        return;
      }
      this.#onReply(reply);
    });
    child.on("exit", (code) => {
      if (this.#child === child) {
        this.#child = null;
        for (const { reject } of this.#pending.values()) {
          reject(new Error(`the capture helper exited (${String(code)})`));
        }
        this.#pending.clear();
        const owner = this.#owner;
        this.#owner = null;
        if (owner !== null && !owner.isDestroyed()) {
          owner.send(CAPTURE_ENDED_CHANNEL);
        }
      }
    });
    this.#child = child;
    return child;
  }

  #onReply(reply: Reply): void {
    if (reply.type === "ended") {
      // The capture ended on its own (the shared game quit); the page stops its share, as when
      // the helper exits.
      console.log("the capture helper ended the capture:", reply.reason);
      const owner = this.#owner;
      this.#owner = null;
      if (owner !== null && !owner.isDestroyed()) {
        owner.send(CAPTURE_ENDED_CHANNEL);
      }
      return;
    }
    const pending = this.#pending.get(reply.id);
    this.#pending.delete(reply.id);
    if (reply.type === "failed") {
      pending?.reject(new Error(reply.reason));
    } else {
      pending?.resolve(reply);
    }
  }

  /** Sends one request: the helper's reply to it, whole, or a rejection with its failure. */
  #request(request: Record<string, unknown>): Promise<Answer> {
    const child = this.#process();
    if (child === null) {
      return Promise.reject(new Error("game capture is not available in this build"));
    }
    const id = this.#nextId++;
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { resolve, reject });
      child.stdin?.write(`${JSON.stringify({ ...request, id })}\n`);
    });
  }

  async kinds(): Promise<CaptureCatalogue> {
    const testMedia = app.isPackaged ? null : (process.env.ASPEN_TEST_MEDIA ?? null);
    if (helperPath() === null) {
      return { kinds: [], applicationAudio: null, testMedia };
    }
    const listed = await this.#request({ type: "kinds", ...libobsDirs() });
    if (listed.type !== "kinds") {
      throw new Error(`the capture helper answered a listing with "${listed.type}"`);
    }
    // The test pattern is a picture, through libobs's media source.
    const catalogue = {
      kinds: listed.kinds,
      applicationAudio: listed.applicationAudio,
      testMedia: listed.pictures ? testMedia : null,
    };
    this.#offered = offeredKinds(catalogue);
    return catalogue;
  }

  /** Starts a capture; answers with the capture connection's answer to the first offer. */
  async start(sender: WebContents, options: StartOptions): Promise<string> {
    if (!startOffered(this.#offered, options)) {
      throw new Error(`capture of a kind not offered (${options.kind})`);
    }
    const started = await this.#request({
      type: "start",
      options: { ...options, ...libobsDirs() },
    });
    this.#own(sender);
    return answerOf(started);
  }

  /** Captures one application's sound alone, the picture coming from the browser's screen share. */
  async startAudio(sender: WebContents, options: AudioStartOptions): Promise<string> {
    if (!audioOffered(this.#offered, options.audio)) {
      throw new Error(`capture of a kind not offered (${options.audio.kind})`);
    }
    const started = await this.#request({
      type: "startAudio",
      options: { ...options, ...libobsDirs() },
    });
    this.#own(sender);
    return answerOf(started);
  }

  /** Answers a later offer of the running capture's connection, which only its owner may. */
  async answer(sender: WebContents, offer: string): Promise<string> {
    if (this.#owner !== sender) {
      throw new Error("no capture of this window is running");
    }
    return answerOf(await this.#request({ type: "answer", offer }));
  }

  /** Makes `sender` the capture's owner, stopping it when that renderer goes away. */
  #own(sender: WebContents): void {
    this.#owner = sender;
    sender.once("destroyed", () => {
      if (this.#owner === sender) {
        void this.stop(sender);
      }
    });
  }

  async stop(sender: WebContents): Promise<void> {
    if (this.#owner !== sender) {
      return;
    }
    this.#owner = null;
    if (this.#child !== null) {
      await this.#request({ type: "stop" });
    }
  }

  /** Ends the helper: it stops any capture and shuts libobs down on its way out. */
  shutdown(): void {
    const child = this.#child;
    this.#child = null;
    this.#owner = null;
    if (child !== null) {
      child.stdin?.write(`${JSON.stringify({ type: "shutdown" })}\n`);
      child.stdin?.end();
    }
  }
}

/** Answers the renderer's capture requests for the life of the app. */
export function serveGameCapture(): void {
  const host = new CaptureHost();
  ipcMain.handle(CAPTURE_KINDS_CHANNEL, async (): Promise<CaptureCatalogue> => {
    try {
      return await host.kinds();
    } catch (error) {
      console.error("libobs could not list capture kinds", error);
      return { kinds: [], applicationAudio: null, testMedia: null };
    }
  });
  ipcMain.handle(CAPTURE_START_CHANNEL, (event, options: StartOptions) =>
    host.start(event.sender, options),
  );
  ipcMain.handle(CAPTURE_START_AUDIO_CHANNEL, (event, options: AudioStartOptions) =>
    host.startAudio(event.sender, options),
  );
  ipcMain.handle(CAPTURE_ANSWER_CHANNEL, (event, offer: string) =>
    host.answer(event.sender, offer),
  );
  ipcMain.handle(CAPTURE_STOP_CHANNEL, (event) => host.stop(event.sender));
  app.on("will-quit", () => {
    host.shutdown();
  });
}
