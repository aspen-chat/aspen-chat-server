import { contextBridge, ipcRenderer } from "electron";

/**
 * The only surface the renderer sees from the host. Keep it small and data-only; every entry
 * here is reachable by any script running in the page. The shape is declared for the app in
 * `packages/app/src/vite-env.d.ts` as `AspenDesktopBridge`.
 */
contextBridge.exposeInMainWorld("aspenDesktop", {
  platform: process.platform,
  versions: {
    electron: process.versions.electron,
    chrome: process.versions.chrome,
  },
  // Screen sharing's picker: the main process lists the sources, the page shows them and
  // answers with the one chosen.
  displayPicker: {
    onPick: (listener: (request: unknown) => void) => {
      const handler = (_event: unknown, request: unknown) => {
        listener(request);
      };
      ipcRenderer.on("display:pick-source", handler);
      return () => {
        ipcRenderer.off("display:pick-source", handler);
      };
    },
    choose: (choice: unknown) => {
      ipcRenderer.send("display:source-chosen", choice);
    },
    refusal: () => ipcRenderer.invoke("display:refusal"),
  },
  // Passkey ceremonies in the system browser; the main process listens for the browser's return.
  passkeyHandoff: {
    prepare: () => ipcRenderer.invoke("passkey:prepare"),
    open: (id: unknown, url: unknown) => ipcRenderer.invoke("passkey:open", id, url),
    openProvider: (id: unknown, authorizeUrl: unknown, server: unknown) =>
      ipcRenderer.invoke("passkey:open-provider", id, authorizeUrl, server),
    dispose: (id: unknown) => {
      ipcRenderer.send("passkey:dispose", id);
    },
  },
  // `aspen://app/…` links the system handed the app: those that waited, then each as it comes.
  appLinks: {
    ready: () => ipcRenderer.invoke("app-link:ready"),
    onOpen: (listener: (url: string) => void) => {
      const handler = (_event: unknown, url: unknown) => {
        if (typeof url === "string") {
          listener(url);
        }
      };
      ipcRenderer.on("app-link:open", handler);
      return () => {
        ipcRenderer.off("app-link:open", handler);
      };
    },
  },
  // The app's saved sign-ins, encrypted by the main process with the system's key.
  secrets: {
    read: () => ipcRenderer.invoke("secrets:read"),
    write: (contents: unknown) => ipcRenderer.invoke("secrets:write", contents),
  },
  // The window's zoom: the factor the main process keeps, and the steps the zoom keys ask for.
  zoom: {
    get: () => ipcRenderer.invoke("zoom:get"),
    set: (factor: unknown) => ipcRenderer.invoke("zoom:set", factor),
    onStep: (listener: (step: number) => void) => {
      const handler = (_event: unknown, step: unknown) => {
        if (step === 1 || step === -1 || step === 0) {
          listener(step);
        }
      };
      ipcRenderer.on("zoom:step", handler);
      return () => {
        ipcRenderer.off("zoom:step", handler);
      };
    },
  },
  // Whether a message the reader sent is still uploading its files, with the question to ask
  // before the window closes on them.
  sending: {
    set: (question: unknown) => {
      ipcRenderer.send("sending:set", question);
    },
  },
  // Running without the window: the tray's words and the call it shows, the menu's mute, and
  // the choices Settings offers.
  background: {
    label: (labels: unknown) => {
      ipcRenderer.send("background:labels", labels);
    },
    call: (state: unknown) => {
      ipcRenderer.send("background:call", state);
    },
    onToggleMute: (listener: () => void) => {
      const handler = () => {
        listener();
      };
      ipcRenderer.on("background:toggle-mute", handler);
      return () => {
        ipcRenderer.off("background:toggle-mute", handler);
      };
    },
    choices: () => ipcRenderer.invoke("background:choices"),
    choose: (choice: unknown) => ipcRenderer.invoke("background:choose", choice),
  },
  // The title bar the page draws: the window buttons' colours, and on Linux whether to draw it.
  titleBar: {
    paint: (colors: unknown) => {
      ipcRenderer.send("title-bar:paint", colors);
    },
    choice: () => ipcRenderer.invoke("title-bar:choice"),
    choose: (drawn: unknown) => ipcRenderer.invoke("title-bar:choose", drawn),
    relaunch: () => {
      ipcRenderer.send("title-bar:relaunch");
    },
  },
  // The app updating itself: what it follows and how far it has got, and restarting into an
  // update that is waiting.
  updates: {
    state: () => ipcRenderer.invoke("updates:state"),
    choose: (choice: unknown) => ipcRenderer.invoke("updates:choose", choice),
    restart: () => {
      ipcRenderer.send("updates:restart");
    },
    onChange: (listener: (state: unknown) => void) => {
      const handler = (_event: unknown, state: unknown) => {
        listener(state);
      };
      ipcRenderer.on("updates:state", handler);
      return () => {
        ipcRenderer.off("updates:state", handler);
      };
    },
  },
  // Chromium's notices, opened in the system's browser; answers whether they could be.
  chromiumNotices: {
    open: () => ipcRenderer.invoke("chromium-notices:open"),
  },
  // Game capture through libobs; the main process owns the helper that captures and sends it.
  gameCapture: {
    kinds: () => ipcRenderer.invoke("voice:capture-kinds"),
    start: (options: unknown) => ipcRenderer.invoke("voice:capture-start", options),
    startAudio: (options: unknown) => ipcRenderer.invoke("voice:capture-start-audio", options),
    answer: (offer: unknown) => ipcRenderer.invoke("voice:capture-answer", offer),
    stop: () => ipcRenderer.invoke("voice:capture-stop"),
    onEnded: (listener: () => void) => {
      const handler = () => {
        listener();
      };
      ipcRenderer.on("voice:capture-ended", handler);
      return () => {
        ipcRenderer.off("voice:capture-ended", handler);
      };
    },
  },
});
