import { useMemo } from "react";
import { useForeignDeployments } from "@/api/deploymentsContext";
import { useMe, useSync } from "@/api/hooks";
import { usePushStatus } from "@/api/pushChoice";
import { detectShell } from "@/config";
import { useEmailPolicy } from "@/features/email/policy";
import type { UserSettingsContext } from "@/features/settings-search/userSettings";

/**
 * Which of Settings' controls this device, deployment, and account offer, by the conditions the
 * controls are shown under, for its search to mark the rest.
 */
export function useUserSettingsContext(): UserSettingsContext {
  const sync = useSync();
  const me = useMe();
  const policy = useEmailPolicy();
  const push = usePushStatus();
  const otherServers = useForeignDeployments().length > 0;
  const mobile = detectShell() === "mobile";
  const home = me?.homeDomain == null;
  const email = policy?.available === true && me != null && !me.bot && home;
  return useMemo(
    () => ({
      audioDeviceChoice: sync.voice.hasAudioDeviceChoice,
      inputVolume: sync.voice.hasInputVolume,
      systemNotifications: !mobile,
      push: mobile && push.available,
      background: window.aspenDesktop?.background !== undefined,
      titleBar: window.aspenDesktop?.titleBar !== undefined,
      updates: window.aspenDesktop?.updates !== undefined,
      otherServers,
      email,
      home,
    }),
    [sync, mobile, push.available, otherServers, email, home],
  );
}
