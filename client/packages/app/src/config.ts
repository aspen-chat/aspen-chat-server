import { securelyReached } from "@aspen/protocol";
import { Capacitor } from "@capacitor/core";

const SERVER_URL_KEY = "aspen.serverUrl";

/**
 * Which shell is rendering the app. Drives platform-specific behaviour such as where the
 * session is stored and whether a server address must be asked for.
 */
export type Shell = "web" | "desktop" | "mobile";

export function detectShell(): Shell {
  if (typeof window === "undefined") {
    return "web";
  }
  if (window.aspenDesktop !== undefined) {
    return "desktop";
  }
  // Capacitor serves the bundle from `capacitor://localhost` on iOS and `https://localhost` on
  // Android, which only its own bridge tells apart from a browser tab at `localhost`.
  if (Capacitor.isNativePlatform()) {
    return "mobile";
  }
  return "web";
}

/**
 * The deployment the app starts with, before anyone chooses one:
 *
 * - `known`: the one to use.
 * - `ask`: none yet, so the person is asked (`ServerForm`).
 * - `insecurePage`: the web client's page was opened at an origin the app may not reach
 *   (`securelyReached`), which it says rather than asking (`InsecurePage`).
 */
export type StartingServer =
  { kind: "known"; url: string } | { kind: "ask" } | { kind: "insecurePage"; origin: string };

/**
 * The web client is served by the deployment it signs in to, at the deployment's one origin, so
 * it uses the page's own origin and never asks: no other deployment could be the answer. Electron
 * and Capacitor have no server of their own and bake none in: they use the one the user entered,
 * and ask until there is one. A remembered origin the app may not reach, such as one remembered
 * over plain HTTP, is none.
 */
export function startingServer(shell: Shell = detectShell()): StartingServer {
  if (shell === "web") {
    const origin = window.location.origin;
    return securelyReached(origin)
      ? { kind: "known", url: origin }
      : { kind: "insecurePage", origin };
  }
  const remembered = rememberedServerUrl();
  return remembered !== null && securelyReached(remembered)
    ? { kind: "known", url: remembered }
    : { kind: "ask" };
}

function rememberedServerUrl(): string | null {
  try {
    return window.localStorage.getItem(SERVER_URL_KEY);
  } catch {
    // Storage may be unavailable (private mode, blocked); the user is asked.
    return null;
  }
}

export function rememberServerUrl(serverUrl: string): void {
  try {
    window.localStorage.setItem(SERVER_URL_KEY, serverUrl);
  } catch {
    // Not fatal; the user will be asked again next launch.
  }
}
