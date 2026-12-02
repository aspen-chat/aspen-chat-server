import { createContext, useContext } from "react";
import type { SettingDialog } from "./settingEntries";

export type Openers = Map<SettingDialog, () => void>;

/** The openers of a surface's dialogs (`SettingDialogsProvider`). */
export const OpenersContext = createContext<Openers | null>(null);

/** The dialogs' openers, for the search; `null` outside a `SettingDialogsProvider`. */
export function useSettingDialogs(): ReadonlyMap<SettingDialog, () => void> | null {
  return useContext(OpenersContext);
}
