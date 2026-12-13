import { useCallback, useEffect, useState } from "react";
import { useAspenClient } from "@/api/context";
import * as api from "./api";

/**
 * The caller's security settings, loaded on mount, again after every change made here (`reload`),
 * and again whenever `changes` does: a count of changes announced from elsewhere.
 */
export function useSecuritySettings(changes = 0) {
  const client = useAspenClient();
  const [settings, setSettings] = useState<api.SecuritySettings | null>(null);
  const [failed, setFailed] = useState(false);
  const reload = useCallback(async () => {
    try {
      setSettings(await api.fetchSecurity(client));
      setFailed(false);
    } catch {
      setFailed(true);
    }
  }, [client]);
  useEffect(() => {
    let live = true;
    api
      .fetchSecurity(client)
      .then((loaded) => {
        if (live) {
          setSettings(loaded);
        }
      })
      .catch(() => {
        if (live) {
          setFailed(true);
        }
      });
    return () => {
      live = false;
    };
  }, [client, changes]);
  return { settings, failed, reload };
}
