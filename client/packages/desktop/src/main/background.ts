import {
  BrowserWindow,
  Menu,
  Notification,
  Tray,
  app,
  ipcMain,
  nativeImage,
  powerMonitor,
  type MenuItemConstructorOptions,
} from "electron";
import { existsSync, readFileSync } from "node:fs";
import { mkdir, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { BACKGROUND_ARG, autostartEntry } from "./autostartEntry";

/**
 * Keeping the app running without its window, so messages, notifications, and calls go on.
 *
 * On Windows and Linux the app has an icon in the system tray (Windows's notification area, or
 * a StatusNotifierItem host on Linux; stock GNOME has none, so the icon is not shown there, and
 * opening the app again brings its window back). Closing the window hides it there unless the
 * reader turned that off; the tray's menu shows or hides the window, mutes the microphone during
 * a call, and quits. The first hide says so in a system notification. On macOS the app stays in
 * the Dock instead, as a Mac app does, and has no tray icon.
 *
 * The app can also open when the reader signs in to the computer, hidden, so it is only in the
 * tray (or the Dock). The system keeps that choice on Windows and macOS (login items); on Linux
 * it is an XDG autostart entry (`autostartEntry.ts`). It is offered only by an installed app,
 * since a development build would register the bare Electron, and not by the Flatpak, whose
 * autostart the Background portal keeps.
 *
 * The main process holds no catalogue, so the page sends the menu's and notification's words in
 * the reader's language (`background:labels`) and the tray appears once they arrive; it also
 * sends the call's state (`background:call`) and hears the menu's mute (`background:toggle-mute`;
 * `packages/app/src/features/desktop/useDesktopBackground.ts`). What is kept is
 * `background.json` in the profile: whether closing hides the window, and whether the reader has
 * been told it does.
 */

/** Whether this platform keeps the app in a tray; macOS keeps it in the Dock. */
const HAS_TRAY = process.platform === "win32" || process.platform === "linux";

interface Kept {
  hideOnClose: boolean;
  told: boolean;
}

interface Labels {
  show: string;
  hide: string;
  mute: string;
  quit: string;
  tooltip: string;
  hiddenTitle: string;
  hiddenBody: string;
}

interface CallState {
  inCall: boolean;
  muted: boolean;
  canMute: boolean;
}

function keptFile(): string {
  return join(app.getPath("userData"), "background.json");
}

function readKept(): Kept {
  try {
    const raw: unknown = JSON.parse(readFileSync(keptFile(), "utf8"));
    if (typeof raw === "object" && raw !== null) {
      return {
        hideOnClose: !("hideOnClose" in raw) || raw.hideOnClose !== false,
        told: "told" in raw && raw.told === true,
      };
    }
  } catch {
    // None kept yet, or unreadable: closing hides the window, and the reader is yet to be told.
  }
  return { hideOnClose: true, told: false };
}

let kept: Kept | null = null;

function current(): Kept {
  kept ??= readKept();
  return kept;
}

let keeping = Promise.resolve();

/** Writes what is kept, one write at a time and in order, so the last change is what stays. */
function keep(next: Kept): Promise<void> {
  kept = next;
  keeping = keeping.then(async () => {
    try {
      await writeFile(keptFile(), JSON.stringify(next));
    } catch (error) {
      console.error("the background settings could not be kept", error);
    }
  });
  return keeping;
}

function labelsOf(raw: unknown): Labels | null {
  if (typeof raw !== "object" || raw === null) {
    return null;
  }
  const { show, hide, mute, quit, tooltip, hiddenTitle, hiddenBody } = raw as Record<
    string,
    unknown
  >;
  return typeof show === "string" &&
    typeof hide === "string" &&
    typeof mute === "string" &&
    typeof quit === "string" &&
    typeof tooltip === "string" &&
    typeof hiddenTitle === "string" &&
    typeof hiddenBody === "string"
    ? { show, hide, mute, quit, tooltip, hiddenTitle, hiddenBody }
    : null;
}

function callOf(raw: unknown): CallState | null {
  if (typeof raw !== "object" || raw === null) {
    return null;
  }
  const { inCall, muted, canMute } = raw as Record<string, unknown>;
  return typeof inCall === "boolean" && typeof muted === "boolean" && typeof canMute === "boolean"
    ? { inCall, muted, canMute }
    : null;
}

let tray: Tray | null = null;
let labels: Labels | null = null;
let call: CallState = { inCall: false, muted: false, canMute: false };
/** Set once the app is on its way out, after which closing the window closes it. */
let quitting = false;
let startHidden: boolean | null = null;

/** The one window the app shows. */
function appWindow(): BrowserWindow | undefined {
  return BrowserWindow.getAllWindows()[0];
}

/** Brings `window` to the front, from the tray, minimized, or behind others. */
export function reveal(window: BrowserWindow): void {
  if (window.isMinimized()) {
    window.restore();
  }
  window.show();
  window.focus();
}

/**
 * Whether the first window stays hidden: the launch at sign-in carries `--background` on Windows
 * and Linux, and macOS says it opened the app at login. Answered once; a window made later (the
 * Dock's, on macOS) shows.
 */
export function takeStartHidden(): boolean {
  if (startHidden !== null) {
    return false;
  }
  startHidden =
    process.argv.includes(BACKGROUND_ARG) ||
    (process.platform === "darwin" &&
      app.isPackaged &&
      app.getLoginItemSettings().wasOpenedAtLogin);
  return startHidden;
}

function trayIcon(): Electron.NativeImage {
  // Windows takes the `.ico`'s small sizes, drawn in the small level of detail; Linux the 32
  // pixel PNG, drawn the same way.
  if (process.platform === "win32") {
    return nativeImage.createFromPath(
      app.isPackaged
        ? join(process.resourcesPath, "tray.ico")
        : join(app.getAppPath(), "build", "icon.ico"),
    );
  }
  return nativeImage.createFromPath(
    app.isPackaged
      ? join(process.resourcesPath, "tray.png")
      : join(app.getAppPath(), "build", "icons", "32x32.png"),
  );
}

/** Builds the tray's menu again for the window's visibility and the call as they are now. */
function refresh(): void {
  if (tray === null || labels === null) {
    return;
  }
  const window = appWindow();
  const shown = window?.isVisible() === true;
  const items: MenuItemConstructorOptions[] = [
    {
      label: shown ? labels.hide : labels.show,
      click: () => {
        const target = appWindow();
        if (target === undefined) {
          return;
        }
        if (target.isVisible()) {
          target.hide();
        } else {
          reveal(target);
        }
      },
    },
  ];
  if (call.inCall) {
    items.push(
      { type: "separator" },
      {
        label: labels.mute,
        type: "checkbox",
        checked: call.muted,
        enabled: call.canMute,
        click: () => {
          appWindow()?.webContents.send("background:toggle-mute");
        },
      },
    );
  }
  items.push(
    { type: "separator" },
    {
      label: labels.quit,
      click: () => {
        app.quit();
      },
    },
  );
  tray.setContextMenu(Menu.buildFromTemplate(items));
  tray.setToolTip(labels.tooltip);
}

function hidesOnClose(): boolean {
  return !quitting && tray !== null && current().hideOnClose;
}

/** Says, the first time the window hides instead of closing, where the app went. */
function tellHidden(): void {
  if (current().told || labels === null || !Notification.isSupported()) {
    return;
  }
  new Notification({ title: labels.hiddenTitle, body: labels.hiddenBody }).show();
  void keep({ ...current(), told: true });
}

/**
 * Closing `window` hides it in the tray while the reader keeps that on, and otherwise closes it
 * once `mayClose` (the sending guard's question) allows. A close it refuses also ends a quit the
 * close was part of, so the next close hides again.
 */
export function keepInBackground(window: BrowserWindow, mayClose: () => boolean): void {
  window.on("close", (event) => {
    if (hidesOnClose()) {
      event.preventDefault();
      window.hide();
      tellHidden();
      return;
    }
    if (!mayClose()) {
      event.preventDefault();
      quitting = false;
    }
  });
  window.on("show", refresh);
  window.on("hide", refresh);
  // Windows ends the session without a quit; the window must close rather than hide then.
  window.on("session-end", () => {
    quitting = true;
  });
}

/** Where open-at-login can be chosen: an installed app, outside the Flatpak. */
function loginChoosable(): boolean {
  return app.isPackaged && process.env.FLATPAK_ID === undefined;
}

function autostartFile(): string {
  const config = process.env.XDG_CONFIG_HOME ?? join(homedir(), ".config");
  return join(config, "autostart", "aspen.desktop");
}

function opensAtLogin(): boolean | null {
  if (!loginChoosable()) {
    return null;
  }
  if (process.platform === "linux") {
    return existsSync(autostartFile());
  }
  return app.getLoginItemSettings(
    process.platform === "win32" ? { args: [BACKGROUND_ARG] } : undefined,
  ).openAtLogin;
}

async function setOpensAtLogin(open: boolean): Promise<void> {
  if (!loginChoosable()) {
    return;
  }
  if (process.platform === "linux") {
    const file = autostartFile();
    if (open) {
      await mkdir(dirname(file), { recursive: true });
      // An AppImage runs from a mount that changes each launch; the entry names the image.
      await writeFile(file, autostartEntry(process.env.APPIMAGE ?? process.execPath, "Aspen"));
    } else {
      await rm(file, { force: true });
    }
    return;
  }
  app.setLoginItemSettings(
    process.platform === "win32"
      ? { openAtLogin: open, args: [BACKGROUND_ARG] }
      : { openAtLogin: open },
  );
}

/**
 * The choices Settings shows, each `null` where it is not offered: whether closing hides the
 * window in the tray, and whether the app opens at sign-in, as the system has it.
 */
function choices(): { hideOnClose: boolean | null; openAtLogin: boolean | null } {
  return { hideOnClose: HAS_TRAY ? current().hideOnClose : null, openAtLogin: opensAtLogin() };
}

export function serveBackground(): void {
  app.on("before-quit", () => {
    quitting = true;
  });
  // Linux and macOS shut down without a quit too.
  powerMonitor.on("shutdown", () => {
    quitting = true;
  });
  ipcMain.on("background:labels", (_event, raw: unknown) => {
    const next = labelsOf(raw);
    if (next === null) {
      return;
    }
    labels = next;
    if (HAS_TRAY && tray === null) {
      tray = new Tray(trayIcon());
      tray.on("click", () => {
        const window = appWindow();
        if (window !== undefined) {
          reveal(window);
        }
      });
    }
    refresh();
  });
  ipcMain.on("background:call", (_event, raw: unknown) => {
    const next = callOf(raw);
    if (next !== null) {
      call = next;
      refresh();
    }
  });
  ipcMain.handle("background:choices", () => choices());
  ipcMain.handle("background:choose", async (_event, raw: unknown) => {
    if (typeof raw === "object" && raw !== null) {
      if ("hideOnClose" in raw && typeof raw.hideOnClose === "boolean" && HAS_TRAY) {
        await keep({ ...current(), hideOnClose: raw.hideOnClose });
      }
      if ("openAtLogin" in raw && typeof raw.openAtLogin === "boolean") {
        await setOpensAtLogin(raw.openAtLogin);
      }
    }
    return choices();
  });
}
