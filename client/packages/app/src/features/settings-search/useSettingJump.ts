import { useCallback, useEffect, useRef } from "react";
import { useMotion } from "@/features/layout/motion";
import { revealSetting, waitForSetting } from "./reveal";
import { useSettingDialogs } from "./settingDialogsContext";
import type { SettingEntry } from "./settingEntries";

/**
 * Takes the reader to a setting the search picked: opens its tab with `selectTab` and the
 * dialog it lives in, waits for it to be drawn, then scrolls to it, focuses it, and outlines it
 * (`revealSetting`). A newer pick, or the surface closing, gives up on the one before.
 */
export function useSettingJump<Context, Tab extends string>(
  selectTab?: (tab: Tab) => void,
): (entry: SettingEntry<Context, Tab>) => void {
  const dialogs = useSettingDialogs();
  const motion = useMotion();
  const current = useRef<AbortController | null>(null);
  useEffect(
    () => () => {
      current.current?.abort();
    },
    [],
  );
  return useCallback(
    (entry) => {
      current.current?.abort();
      const controller = new AbortController();
      current.current = controller;
      if (entry.tab !== undefined) {
        selectTab?.(entry.tab);
      }
      if (entry.dialog !== undefined) {
        dialogs?.get(entry.dialog)?.();
      }
      // A frame first, so the list has closed and given focus back before focus moves on.
      requestAnimationFrame(() => {
        void waitForSetting(entry.id, controller.signal).then((element) => {
          if (element !== null && !controller.signal.aborted) {
            revealSetting(element, motion, controller.signal);
          }
        });
      });
    },
    [dialogs, motion, selectTab],
  );
}
