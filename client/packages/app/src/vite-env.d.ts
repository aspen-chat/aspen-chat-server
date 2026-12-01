/// <reference types="vite/client" />

/** Every package Aspen ships, with its licenses (`attributions/plugin.ts`). */
declare module "virtual:attributions" {
  import type { Attributions } from "@/features/about/attributionTypes";
  const attributions: Attributions;
  export default attributions;
}

/** This build of the app: its version and commit (`attributions/plugin.ts`). */
declare module "virtual:build-info" {
  import type { BuildInfo } from "@/features/about/attributionTypes";
  const build: BuildInfo;
  export default build;
}

interface ImportMetaEnv {
  /**
   * `1` builds the message list with its scroll diagnostics
   * (`features/messages/scrollDiagnostics.ts`), for finding where a view jumps on a device.
   */
  readonly VITE_SCROLL_DEBUG?: string;
  /**
   * `1` makes a development build of the desktop or mobile shell, which may reach this machine's
   * own addresses over plain HTTP, as the dev server's build always may (`allowLoopbackPlainText`).
   * A release build never sets it.
   */
  readonly VITE_ALLOW_LOOPBACK_HTTP?: string;
}

/** An audio source and the applications it can be pointed at, as the capture helper lists them. */
interface AudioKindShape {
  kind: string;
  property: string;
  targets: { name: string; pid: number | null; settings: Record<string, unknown> }[] | null;
}

/** One application's sound for the capture helper to send as Opus. */
interface AudioOptionsShape {
  kind: string;
  settings?: string;
  bitrateKbps?: number;
}

/** What the desktop app offers for running without its window, `null` where not offered. */
interface BackgroundChoices {
  hideOnClose: boolean | null;
  openAtLogin: boolean | null;
}

/** The track the desktop app follows for updates, or none. */
type DesktopUpdateChoice = "stable" | "beta" | "off";

/** Where the desktop app's updating stands (`UpdateState` in `packages/desktop/src/main/updates.ts`). */
interface DesktopUpdateState {
  choice: DesktopUpdateChoice;
  /** Who turned updating off from outside the app: an administrator's policy, or the installer. */
  locked: "administrator" | "installer" | null;
  status: "idle" | "checking" | "downloading" | "ready" | "failed";
  /** The version waiting to be installed while `ready`. */
  version: string | null;
}

/** Injected by the Electron preload script; absent in browsers and Capacitor. */
interface AspenDesktopBridge {
  readonly platform: NodeJS.Platform;
  readonly versions: { electron: string; chrome: string };
  /**
   * Screen sharing's picker: the sources the main process lists, and the page's answer.
   * `refusal` says, once, why the last share was refused with no source, which the refusal
   * itself cannot: `declined` by the reader, `failed`, or `null` when it was not refused
   * (`packages/desktop/src/main/index.ts`).
   */
  readonly displayPicker: {
    onPick(listener: (request: unknown) => void): () => void;
    choose(choice: { id: string | null; systemAudio: boolean }): void;
    refusal(): Promise<"declined" | "failed" | null>;
  };
  /** Passkey ceremonies in the system browser (`packages/desktop/src/main/passkeyHandoff.ts`). */
  readonly passkeyHandoff: {
    prepare(): Promise<{ id: string; returnTo: string }>;
    open(
      id: string,
      url: string,
    ): Promise<{ ceremony: string; outcome: "done" | "cancelled"; code: string | null }>;
    /**
     * Opens an identity provider's sign-in instead of the passkey page; the browser's return,
     * read as a finished ceremony named by the flow, sends the tab to `server`'s passkey page.
     */
    openProvider(
      id: string,
      authorizeUrl: string,
      server: string,
    ): Promise<{ ceremony: string; outcome: "done" | "cancelled"; code: string | null }>;
    dispose(id: string): void;
  };
  /**
   * `aspen://app/…` links the system handed the app (`packages/desktop/src/main/appLinks.ts`):
   * `ready` returns those that waited, and `onOpen` hears each later one.
   */
  readonly appLinks: {
    ready(): Promise<string[]>;
    onOpen(listener: (url: string) => void): () => void;
  };
  /**
   * The window's zoom (`packages/desktop/src/main/zoom.ts`): the factor it keeps, setting it,
   * and Ctrl + and Ctrl − (with Ctrl 0 and Ctrl with the wheel), which the main process takes
   * from the page and hands back as steps for `theme/zoom.ts` to make.
   */
  readonly zoom: {
    get(): Promise<number>;
    set(factor: number): Promise<void>;
    onStep(listener: (step: 1 | -1 | 0) => void): () => void;
  };
  /**
   * Whether a message the reader sent is still uploading its files
   * (`packages/desktop/src/main/sendingGuard.ts`): the question the window asks before it
   * closes on them, or `null` once nothing is on its way.
   */
  readonly sending: {
    set(question: { message: string; detail: string; stay: string; quit: string } | null): void;
  };
  /**
   * Running without the window (`packages/desktop/src/main/background.ts`): `label` gives the
   * tray's menu and its first notice their words, and `call` the call it shows; `onToggleMute`
   * hears the menu's mute. In `choices` and what `choose` answers, a choice not offered here is
   * `null`: hiding in the tray on closing (Windows and Linux), and opening at sign-in (an
   * installed app, outside the Flatpak).
   */
  readonly background: {
    label(labels: {
      show: string;
      hide: string;
      mute: string;
      quit: string;
      tooltip: string;
      hiddenTitle: string;
      hiddenBody: string;
    }): void;
    call(state: { inCall: boolean; muted: boolean; canMute: boolean }): void;
    onToggleMute(listener: () => void): () => void;
    choices(): Promise<BackgroundChoices>;
    choose(choice: { hideOnClose?: boolean; openAtLogin?: boolean }): Promise<BackgroundChoices>;
  };
  /**
   * The title bar the page draws (`packages/desktop/src/main/titleBar.ts`): `paint` gives the
   * window buttons their colours, as `#rrggbb`. `choice` is `null` where the system's title bar
   * cannot be chosen instead; on Linux it says whether this launch's window draws its own
   * (`drawn`) and whether the next launch's will (`next`), which `choose` sets.
   */
  readonly titleBar: {
    paint(colors: { color: string; symbolColor: string }): void;
    choice(): Promise<{ drawn: boolean; next: boolean } | null>;
    choose(drawn: boolean): Promise<void>;
    relaunch(): void;
  };
  /**
   * The app updating itself (`packages/desktop/src/main/updates.ts`): `state` is `null` from a
   * build that never does (every one but the signed Windows build), and `onChange` hears each
   * state after it.
   */
  readonly updates: {
    state(): Promise<DesktopUpdateState | null>;
    choose(choice: DesktopUpdateChoice): Promise<void>;
    restart(): void;
    onChange(listener: (state: DesktopUpdateState) => void): () => void;
  };
  /** The saved sign-ins, kept encrypted (`packages/desktop/src/main/secrets.ts`). */
  readonly secrets: {
    read(): Promise<
      | { status: "ok"; contents: string | null }
      | { status: "unavailable" }
      | { status: "unreadable" }
    >;
    write(contents: string): Promise<boolean>;
  };
  /** Chromium's notices (`packages/desktop/src/main/chromiumNotices.ts`); whether they opened. */
  readonly chromiumNotices: {
    open(): Promise<boolean>;
  };
  /** Game capture through libobs; the shape is `GameCaptureBridge` in `features/voice/gameCapture.ts`. */
  readonly gameCapture: {
    kinds(): Promise<{
      kinds: {
        kind: string;
        property: string;
        targets: { name: string; value: string }[];
        audio: AudioKindShape | null;
      }[];
      applicationAudio: AudioKindShape | null;
      testMedia: string | null;
    }>;
    /** Starts a capture on the capture connection `offer` offers; resolves to its answer. */
    start(options: {
      kind: string;
      settings?: string;
      width?: number;
      height?: number;
      fps?: number;
      bitrateKbps?: number;
      offer: string;
      audio?: AudioOptionsShape;
    }): Promise<string>;
    /** Captures one application's sound alone, the picture coming from the browser's screen share. */
    startAudio(options: { audio: AudioOptionsShape; offer: string }): Promise<string>;
    /** Answers a later offer of the running capture's connection. */
    answer(offer: string): Promise<string>;
    stop(): Promise<void>;
    /** The capture ended without being asked to: the program it showed exited, or the helper died. */
    onEnded(listener: () => void): () => void;
  };
}

interface Window {
  readonly aspenDesktop?: AspenDesktopBridge;
}

/**
 * Chromium's Window Controls Overlay, which TypeScript's DOM types lack: whether the page is laid
 * out under a window's buttons, as the desktop app's is when it draws its own title bar.
 */
interface WindowControlsOverlay extends EventTarget {
  readonly visible: boolean;
}

interface Navigator {
  readonly windowControlsOverlay?: WindowControlsOverlay;
}

/** This build's name (`webClientBuild` in `vite.config.ts`); `null` from the development server. */
declare const __ASPEN_WEB_CLIENT_BUILD__: string | null;
