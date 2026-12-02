import { useContext, useEffect, useState, type ReactNode } from "react";
import { OpenersContext, type Openers } from "./settingDialogsContext";
import type { SettingDialog } from "./settingEntries";

/**
 * Where the dialogs a surface's settings live in say how to open them, for its search
 * (`useSettingJump`) to open the one a picked setting is in.
 */
export function SettingDialogsProvider({ children }: { children: ReactNode }) {
  const [openers] = useState<Openers>(() => new Map());
  return <OpenersContext.Provider value={openers}>{children}</OpenersContext.Provider>;
}

/** Opens `dialog` when the settings search picks a setting inside it, while this is mounted. */
export function OpensForSetting({ dialog, open }: { dialog: SettingDialog; open: () => void }) {
  const openers = useContext(OpenersContext);
  useEffect(() => {
    if (openers === null) {
      return;
    }
    openers.set(dialog, open);
    return () => {
      if (openers.get(dialog) === open) {
        openers.delete(dialog);
      }
    };
  }, [openers, dialog, open]);
  return null;
}
