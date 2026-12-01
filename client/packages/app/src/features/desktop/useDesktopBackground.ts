import { useEffect } from "react";
import { useCallSource } from "@/api/calls";
import { useMessages } from "@/i18n/context";

/**
 * Gives the desktop app's tray (`packages/desktop/src/main/background.ts`) what it shows: its
 * menu's words and its first notice's, in the reader's language, and the call under any
 * account, whose microphone its menu mutes. Does nothing outside the desktop app.
 */
export function useDesktopBackground(): void {
  const m = useMessages();
  const bridge = window.aspenDesktop?.background;
  const words = m.desktopBackground;
  useEffect(() => {
    bridge?.label({
      show: words.show,
      hide: words.hide,
      mute: words.mute,
      quit: words.quit,
      tooltip: words.tooltip,
      hiddenTitle: words.hiddenTitle,
      hiddenBody: words.hiddenBody,
    });
  }, [bridge, words]);

  const source = useCallSource();
  const state = source?.sync.voice.state;
  const inCall = state !== undefined && state.status !== "idle";
  const muted = state?.muted ?? false;
  // As the call bar's button: a moderator's mute stands, and a listener has no microphone.
  const canMute =
    state !== undefined && !state.serverMuted && (state.canSpeak || state.status !== "connected");
  useEffect(() => {
    bridge?.call({ inCall, muted, canMute });
  }, [bridge, inCall, muted, canMute]);

  useEffect(
    () =>
      bridge?.onToggleMute(() => {
        const voice = source?.sync.voice;
        if (voice !== undefined && voice.state.status !== "idle") {
          voice.setMuted(!voice.state.muted);
        }
      }),
    [bridge, source],
  );
}
