import type { Messages } from "@/i18n/messages";

/**
 * What to tell the reader of a screen share that did not start: nothing when they declined to
 * choose what to share, which they know, and otherwise why. A browser refuses a declined picker
 * with `NotAllowedError`. The desktop app's main process answers a decline and a failure alike
 * with no source, which Electron refuses with one `AbortError` ("Invalid capture constraints"),
 * so the shell is asked which it was (`aspenDesktop.displayPicker.refusal`), and a failure is
 * told in the app's own words rather than Chromium's.
 */
export async function shareFailure(error: unknown, m: Messages): Promise<string | null> {
  if (error instanceof DOMException) {
    if (error.name === "NotAllowedError") {
      return null;
    }
    const picker = window.aspenDesktop?.displayPicker;
    if (error.name === "AbortError" && picker !== undefined) {
      const refusal = await picker.refusal().catch((asking: unknown) => {
        console.error("the desktop app could not say why the share was refused", asking);
        return "failed" as const;
      });
      if (refusal === "declined") {
        return null;
      }
      if (refusal === "failed") {
        return m.voice.shareFailed;
      }
    }
  }
  return error instanceof Error ? error.message : String(error);
}
