import {
  BrowserWindow,
  app,
  desktopCapturer,
  ipcMain,
  session,
  shell,
  webContents,
} from "electron";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { claimAppLinks, serveAppLinks } from "./appLinks";
import { keepInBackground, reveal, serveBackground, takeStartHidden } from "./background";
import { serveChromiumNotices } from "./chromiumNotices";
import { logToFile, startFileLog } from "./fileLog";
import { serveGameCapture } from "./gameCapture";
import { externalUrl, isAppPage, permitted } from "./navigation";
import { servePasskeyHandoff } from "./passkeyHandoff";
import { serveSecrets } from "./secrets";
import { serveTitleBar, titleBarOptions } from "./titleBar";
import { serveUpdates } from "./updates";
import { serveZoom, storedZoom, zoomWindow } from "./zoom";
import { guardSending } from "./sendingGuard";
import type { Level } from "./rollingLog";

/** Where `pnpm dev` serves the app; override with `ASPEN_DEV_SERVER_URL`. */
const devServerUrl = process.env.ASPEN_DEV_SERVER_URL ?? "http://localhost:5173";

/**
 * Automation switches, read by the end-to-end drives that run the shell headlessly: keep the
 * window hidden, and use Chromium's fake camera and microphone so a call can be joined without
 * hardware.
 */
const hidden = process.env.ASPEN_DESKTOP_HIDDEN === "1";
if (process.env.ASPEN_DESKTOP_USER_DATA !== undefined) {
  // A drive starts from a clean profile: no remembered server, session, or permissions. Its log
  // goes there too, where on macOS it would otherwise join the installed app's.
  app.setPath("userData", process.env.ASPEN_DESKTOP_USER_DATA);
  app.setAppLogsPath(join(process.env.ASPEN_DESKTOP_USER_DATA, "logs"));
}
if (process.env.ASPEN_DESKTOP_FAKE_MEDIA === "1") {
  app.commandLine.appendSwitch("use-fake-device-for-media-stream");
  app.commandLine.appendSwitch("use-fake-ui-for-media-stream");
  app.commandLine.appendSwitch("autoplay-policy", "no-user-gesture-required");
}

// A Flatpak's desktop entry is named for the app's id, and a window is given its entry's icon
// and grouped with its other windows only when it names that entry.
if (process.env.FLATPAK_ID !== undefined) {
  app.setDesktopName(`${process.env.FLATPAK_ID}.desktop`);
}

// A second launch that only carried a link has handed it to the running app.
const firstInstance = claimAppLinks();
if (firstInstance) {
  startFileLog();
} else {
  app.quit();
}

function isDevelopment(): boolean {
  return !app.isPackaged;
}

/**
 * The window's icon on Linux, where each window names its own; Windows and macOS take the
 * application's.
 */
function windowIcon(): string | undefined {
  if (process.platform !== "linux") {
    return undefined;
  }
  return app.isPackaged
    ? join(process.resourcesPath, "icon.png")
    : join(app.getAppPath(), "build", "icons", "512x512.png");
}

/** The app's own page, the only one the window shows (`isAppPage`). */
const indexFile = join(process.resourcesPath, "app", "index.html");
function appPage(): { devServerUrl: string } | { indexUrl: string } {
  return isDevelopment() ? { devServerUrl } : { indexUrl: pathToFileURL(indexFile).href };
}

/**
 * What the window's frames may use: the app's page what it needs, other frames almost nothing,
 * and links handed to the system only as `externalUrl` allows (`permitted`). Asking and
 * checking are answered alike, so a frame cannot learn of a grant it would be refused.
 */
function servePermissions(): void {
  const page = appPage();
  session.defaultSession.setPermissionRequestHandler((_contents, permission, callback, details) => {
    callback(
      permitted(
        permission,
        {
          requestingUrl: details.requestingUrl,
          externalURL: "externalURL" in details ? details.externalURL : undefined,
        },
        page,
      ),
    );
  });
  session.defaultSession.setPermissionCheckHandler((contents, permission, _origin, details) => {
    // A check may not name its frame's address; the main frame's is the window's.
    const requestingUrl =
      details.requestingUrl ?? (details.isMainFrame ? contents?.getURL() : undefined);
    return permitted(permission, { requestingUrl }, page);
  });
}

/**
 * Which of the page's console messages the log file keeps: its warnings and errors, enough to
 * read a problem back without the page's ordinary chatter.
 */
const PAGE_LEVELS: Record<Electron.WebContentsConsoleMessageEventParams["level"], Level | null> = {
  debug: null,
  info: null,
  warning: "warn",
  error: "error",
};

/** The page's warnings and errors, and the end of its process, in the log file. */
function logPage(contents: Electron.WebContents): void {
  contents.on("console-message", ({ level, message, sourceId, lineNumber }) => {
    // A level a later Electron adds is kept rather than lost.
    const kept = level in PAGE_LEVELS ? PAGE_LEVELS[level] : "warn";
    if (kept !== null) {
      logToFile("page", kept, `${message} (${sourceId}:${String(lineNumber)})`);
    }
  });
  contents.on("render-process-gone", (_event, { reason, exitCode }) => {
    console.error(`the page's process is gone: ${reason} (${String(exitCode)})`);
  });
}

function createWindow(): void {
  const icon = windowIcon();
  const window = new BrowserWindow({
    ...(icon === undefined ? {} : { icon }),
    width: 1280,
    height: 800,
    minWidth: 480,
    minHeight: 400,
    show: false,
    autoHideMenuBar: true,
    ...titleBarOptions(storedZoom()),
    webPreferences: {
      preload: join(import.meta.dirname, "../preload/index.cjs"),
      // A hidden window must keep decoding and sending media for the drives that use it.
      backgroundThrottling: !hidden,
      // The renderer is an ordinary web page. It gets no Node access; anything it needs from
      // the host goes through the preload bridge.
      contextIsolation: true,
      sandbox: true,
      nodeIntegration: false,
      zoomFactor: storedZoom(),
    },
  });
  zoomWindow(window);
  keepInBackground(window, guardSending(window));
  logPage(window.webContents);

  const startHidden = hidden || takeStartHidden();
  window.once("ready-to-show", () => {
    if (!startHidden) {
      window.show();
    }
  });

  // The window only ever shows the app. Links to other sites open in the user's browser, and
  // only web and mail links leave the app at all (`externalUrl`).
  const page = appPage();
  const openOutside = (url: string) => {
    const external = externalUrl(url);
    if (external !== null) {
      void shell.openExternal(external);
    }
  };
  window.webContents.setWindowOpenHandler(({ url }) => {
    openOutside(url);
    return { action: "deny" };
  });
  window.webContents.on("will-navigate", (event, url) => {
    if (!isAppPage(url, page)) {
      event.preventDefault();
      openOutside(url);
    }
  });

  if (isDevelopment()) {
    void window.loadURL(devServerUrl);
  } else {
    void window.loadFile(indexFile);
  }
}

/**
 * Screen sharing. A page's `getDisplayMedia` does nothing in Electron until the main process
 * answers it with a source. Where the platform has its own picker it is used: macOS 15 and
 * later through `useSystemPicker`, and Wayland through the desktop portal, whose dialog opens
 * when the sources are asked for and offers exactly the kinds asked for, so both screens and
 * windows are requested and the one the user picked is what comes back. Everywhere else
 * Electron lists every screen and window with a thumbnail, and the renderer shows them in a
 * picker of the app's own (`SourcePickerDialog`); its choice, and whether to take the system's
 * audio along on Windows, come back over IPC.
 */
const SYSTEM_PICKER = process.platform === "linux" && process.env.XDG_SESSION_TYPE === "wayland";

interface SourceChoice {
  id: string | null;
  systemAudio: boolean;
}

/**
 * Why the last screen share each page asked for was answered with no source: the reader declined
 * (dismissed the picker, or the portal's), or it failed. Electron rejects the page's request
 * with the same `AbortError` ("Invalid capture constraints") either way, so the page asks here
 * once it has been refused (`display:refusal`), and says nothing of a decline.
 */
type Refusal = "declined" | "failed";
const refusals = new WeakMap<Electron.WebContents, Refusal>();

function serveDisplayMedia(): void {
  ipcMain.handle("display:refusal", (event) => {
    const refusal = refusals.get(event.sender) ?? null;
    refusals.delete(event.sender);
    return refusal;
  });
  session.defaultSession.setDisplayMediaRequestHandler(
    (request, callback) => {
      const asker = request.frame === null ? undefined : webContents.fromFrame(request.frame);
      // Every path answers through these two, and nothing they throw escapes: a throw from the
      // handler would be an unhandled rejection.
      const answer = (streams: Electron.Streams) => {
        if (asker !== undefined) {
          refusals.delete(asker);
        }
        try {
          callback(streams);
        } catch (error) {
          console.error("display media request could not be answered", error);
        }
      };
      const refuse = (refusal: Refusal) => {
        if (asker !== undefined) {
          refusals.set(asker, refusal);
        }
        try {
          callback({});
        } catch {
          // Electron throws "Video was requested, but no video stream was provided" after
          // refusing the page, which is what an empty answer is for.
        }
      };
      desktopCapturer
        .getSources({
          types: ["screen", "window"],
          thumbnailSize: { width: 320, height: 180 },
          fetchWindowIcons: true,
        })
        .then(async (sources) => {
          // A dismissed portal lists nothing.
          const chosen = SYSTEM_PICKER
            ? { id: sources[0]?.id ?? null, systemAudio: false }
            : await askRenderer(request.frame, sources);
          if (chosen.id === null) {
            refuse("declined");
            return;
          }
          const source = sources.find((candidate) => candidate.id === chosen.id);
          if (source === undefined) {
            console.error("the chosen display media source was not among those listed");
            refuse("failed");
            return;
          }
          answer(
            process.platform === "win32" && chosen.systemAudio && source.id.startsWith("screen:")
              ? { video: source, audio: "loopback" }
              : { video: source },
          );
        })
        .catch((error: unknown) => {
          console.error("display media sources could not be listed", error);
          refuse("failed");
        });
    },
    { useSystemPicker: true },
  );
}

/**
 * Shows the sources in the window whose frame asked for them (the first window when the frame is
 * gone) and waits for its choice, or for it to dismiss the picker.
 */
function askRenderer(
  frame: Electron.WebFrameMain | null,
  sources: Electron.DesktopCapturerSource[],
): Promise<SourceChoice> {
  const target =
    (frame === null ? undefined : webContents.fromFrame(frame)) ??
    BrowserWindow.getAllWindows()[0]?.webContents;
  if (target === undefined) {
    return Promise.resolve({ id: null, systemAudio: false });
  }
  const listed = sources.map((source) => {
    // A screen, and a window whose application has no icon, come with none: `null`, though
    // Electron's types say otherwise.
    const appIcon = source.appIcon as Electron.NativeImage | null;
    return {
      id: source.id,
      name: source.name,
      kind: source.id.startsWith("screen:") ? "screen" : "window",
      thumbnail: source.thumbnail.toDataURL(),
      icon: appIcon === null || appIcon.isEmpty() ? null : appIcon.toDataURL(),
    };
  });
  return new Promise((resolve) => {
    const onChoice = (event: Electron.IpcMainEvent, choice: SourceChoice) => {
      if (event.sender === target) {
        ipcMain.off("display:source-chosen", onChoice);
        resolve(choice);
      }
    };
    ipcMain.on("display:source-chosen", onChoice);
    target.send("display:pick-source", {
      sources: listed,
      systemAudio: process.platform === "win32",
    });
  });
}

app
  .whenReady()
  .then(() => {
    if (!firstInstance) {
      return;
    }
    app.on("child-process-gone", (_event, { type, reason, exitCode, name }) => {
      console.error(
        `a ${type} process${name === undefined ? "" : ` (${name})`} is gone: ${reason} (${String(exitCode)})`,
      );
    });
    serveAppLinks();
    serveBackground();
    serveChromiumNotices();
    serveDisplayMedia();
    servePermissions();
    serveGameCapture();
    servePasskeyHandoff();
    serveSecrets(appPage());
    serveTitleBar();
    serveUpdates(appPage());
    serveZoom();
    createWindow();
    // macOS's Dock: the window again, whether it was closed or opened hidden at login.
    app.on("activate", () => {
      const window = BrowserWindow.getAllWindows()[0];
      if (window === undefined) {
        createWindow();
      } else {
        reveal(window);
      }
    });
  })
  .catch((error: unknown) => {
    console.error(error);
    app.quit();
  });

app.on("window-all-closed", () => {
  if (process.platform !== "darwin") {
    app.quit();
  }
});
