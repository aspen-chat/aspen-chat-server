import {
  lazyBrowserMedia,
  ScreenShareError,
  type AspenSyncOptions,
  type ScreenCapture,
} from "@aspen/protocol";

/**
 * The call's media in the desktop app, where a screen share the shell refused says why. The
 * shell's main process answers a dismissed picker and a failure alike with no source, which
 * Electron refuses with one `AbortError` ("Invalid capture constraints"), so the refusal is
 * looked up (`aspenDesktop.displayPicker.refusal`) and thrown as the `ScreenShareError` it was:
 * `denied`, which the call shows nothing of, or `failed`. Elsewhere `{}`, the sync's own media.
 */
export function desktopShareMedia(): Pick<AspenSyncOptions, "voiceMedia"> {
  const picker = window.aspenDesktop?.displayPicker;
  if (picker === undefined) {
    return {};
  }
  const media = lazyBrowserMedia();
  return {
    voiceMedia: {
      ...media,
      getScreen: async (): Promise<ScreenCapture> => {
        try {
          return await media.getScreen();
        } catch (error) {
          if (!(error instanceof DOMException && error.name === "AbortError")) {
            throw error;
          }
          const refusal = await picker.refusal().catch((asking: unknown) => {
            console.error("the desktop app could not say why the share was refused", asking);
            return "failed" as const;
          });
          if (refusal === null) {
            throw error;
          }
          throw new ScreenShareError(refusal === "declined" ? "denied" : "failed", error);
        }
      },
    },
  };
}
