import {
  AspenClient,
  AspenSync,
  Deployments,
  deploymentUrl,
  foreignSessionKey,
} from "@aspen/protocol";
import { ArrowClockwiseIcon, GlobeIcon } from "@phosphor-icons/react";
import {
  useContext,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import { Button } from "react-aria-components";
import { useAccount } from "./accounts";
import { reportActivity } from "./activity";
import type { Source } from "./everywhere";
import { AspenClientContext, HomeClientContext, useHomeClient } from "./context";
import { clockStore, deviceStore, solveInWorkers } from "./devices";
import {
  DeploymentsContext,
  ScopeDomainContext,
  useDeploymentsHub,
  useForeignDeployments,
} from "./deploymentsContext";
import { guardSending } from "./sendingGuard";
import { sessionStore } from "./sessions";
import { tellUploadFailures } from "./uploadFailures";
import { desktopShareMedia } from "./desktopShareMedia";
import { nativeCallFactory } from "./nativeCallFactory";
import { nativeSendsUploads, nativeUploadTransport } from "./uploadsBridge";
import { AspenSyncContext, HomeSyncContext } from "./syncContext";
import { primaryButtonClass } from "@/features/auth/styles";
import { useMessages } from "@/i18n/context";
import { format } from "@/i18n/messages";

/**
 * Owns the user's other deployments for as long as they are signed in at home: signs in to each
 * the home lists, gives each a sync sharing the home's preferences, reports the user's activity
 * to each while the account is `attended`, so they show as present there too, and disconnects on
 * unmount.
 */
export function DeploymentsProvider({
  homeSync,
  attended,
  children,
}: {
  homeSync: AspenSync;
  attended: boolean;
  children: ReactNode;
}) {
  const home = useHomeClient();
  const account = useAccount();
  // Each deployment's uploads are watched while its sync runs (`guardSending`,
  // `tellUploadFailures`), by the sync.
  const [guards] = useState(() => new Map<AspenSync, () => void>());
  const hub = useMemo(
    () =>
      new Deployments({
        home,
        client: (domain) =>
          new AspenClient({
            baseUrl: deploymentUrl(domain),
            sessionStore: sessionStore(
              foreignSessionKey(account, home.session?.userId ?? "", domain),
            ),
            deviceStore: deviceStore(deploymentUrl(domain), account.id),
            clockStore: clockStore(deploymentUrl(domain)),
            solvePuzzle: solveInWorkers,
          }),
        sync: (client) => {
          const made: { sync: AspenSync | null } = { sync: null };
          const sync = new AspenSync({
            client,
            ...(nativeSendsUploads() ? { uploadTransport: nativeUploadTransport(client) } : {}),
            ...nativeCallFactory(() => made.sync),
            ...desktopShareMedia(),
            preferences: homeSync.preferences,
            validateEvents: import.meta.env.DEV,
            onInvalidEvent: (raw, errors) => {
              console.warn("dropped a server event that does not match the schema", errors, raw);
            },
          });
          made.sync = sync;
          const stopGuard = guardSending(sync);
          const stopTelling = tellUploadFailures(sync);
          guards.set(sync, () => {
            stopGuard();
            stopTelling();
          });
          return sync;
        },
        syncStopped: (sync) => {
          guards.get(sync)?.();
          guards.delete(sync);
        },
      }),
    [home, homeSync, guards, account],
  );
  useEffect(() => {
    void hub.start();
    return () => {
      hub.stop();
    };
  }, [hub, guards]);
  // The home says the user is in a DM on another deployment: sign in there if this device is
  // not, and read the DM, so it shows in the one DM list at once.
  useEffect(
    () =>
      homeSync.onForeignDm(({ domain, channel }) => {
        void hub
          .join(domain)
          .then((entry) => entry.sync?.loadChannel(channel))
          .catch(() => undefined);
      }),
    [hub, homeSync],
  );
  // The home says another device signed in to a deployment, or left one: this one follows.
  useEffect(
    () =>
      homeSync.onForeignDeployments(({ domain, used }) => {
        hub.follow(domain, used);
      }),
    [hub, homeSync],
  );
  const list = useSyncExternalStore(hub.subscribe, () => hub.list);
  useEffect(() => {
    const stops = attended
      ? list.flatMap((entry) => (entry.sync === null ? [] : [reportActivity(entry.sync)]))
      : [];
    return () => {
      for (const stop of stops) {
        stop();
      }
    };
  }, [list, attended]);
  return <DeploymentsContext.Provider value={hub}>{children}</DeploymentsContext.Provider>;
}

/** Runs `children` against another deployment, signing in there first when needed. */
export function ForeignScope({ domain, children }: { domain: string; children: ReactNode }) {
  const m = useMessages();
  const hub = useDeploymentsHub();
  const entry = useForeignDeployments().find((d) => d.domain === domain);
  const [joining, setJoining] = useState(false);
  if (entry?.status === "ready" && entry.sync !== null) {
    return (
      <ScopeDomainContext.Provider value={domain}>
        <AspenClientContext.Provider value={entry.client}>
          <AspenSyncContext.Provider value={entry.sync}>{children}</AspenSyncContext.Provider>
        </AspenClientContext.Provider>
      </ScopeDomainContext.Provider>
    );
  }
  const join = () => {
    setJoining(true);
    hub
      .join(domain)
      .catch(() => undefined)
      .finally(() => {
        setJoining(false);
      });
  };
  return (
    <main className="flex min-w-0 flex-1 items-center justify-center bg-surface p-6">
      <section
        aria-labelledby="foreign-heading"
        className="flex max-w-md flex-col items-center gap-3 text-center"
      >
        <GlobeIcon size={32} aria-hidden="true" className="text-ink-muted" />
        <h1 id="foreign-heading" className="text-lg font-semibold break-words">
          {domain}
        </h1>
        {entry === undefined && !joining ? (
          <>
            <p className="text-sm text-ink-muted">
              {format(m.deployments.notSignedIn, { domain })}
            </p>
            <Button onPress={join} className={primaryButtonClass}>
              {m.deployments.signIn}
            </Button>
          </>
        ) : entry?.status === "incompatible" ? (
          <p role="alert" className="text-sm text-danger">
            {format(m.deployments.incompatible, { domain })}
          </p>
        ) : entry?.status === "failed" && !joining ? (
          <>
            <p role="alert" className="text-sm text-danger">
              {format(m.deployments.failed, { domain, detail: entry.problem ?? "" })}
            </p>
            <Button onPress={join} className={primaryButtonClass}>
              <ArrowClockwiseIcon size={16} aria-hidden="true" />
              {m.deployments.retry}
            </Button>
          </>
        ) : (
          <p role="status" className="text-sm text-ink-muted">
            {format(m.deployments.signingIn, { domain })}
          </p>
        )}
      </section>
    </main>
  );
}

/**
 * Runs `children` against the user's home deployment wherever they are shown: their account,
 * settings, and security are home's even while another deployment's routes are open.
 */
export function HomeScope({ children }: { children: ReactNode }) {
  const client = useHomeClient();
  const sync = useContext(HomeSyncContext);
  return (
    <ScopeDomainContext.Provider value={null}>
      <AspenClientContext.Provider value={client}>
        <AspenSyncContext.Provider value={sync}>{children}</AspenSyncContext.Provider>
      </AspenClientContext.Provider>
    </ScopeDomainContext.Provider>
  );
}

/**
 * Runs `children` against one deployment, as a list that mixes deployments does for each of
 * its entries, so what an entry shows and does is that deployment's, under its own account.
 */
export function SourceScope({ source, children }: { source: Source; children: ReactNode }) {
  return (
    <ScopeDomainContext.Provider value={source.domain}>
      <HomeClientContext.Provider value={source.homeClient}>
        <HomeSyncContext.Provider value={source.homeSync}>
          <AspenClientContext.Provider value={source.client}>
            <AspenSyncContext.Provider value={source.sync}>{children}</AspenSyncContext.Provider>
          </AspenClientContext.Provider>
        </HomeSyncContext.Provider>
      </HomeClientContext.Provider>
    </ScopeDomainContext.Provider>
  );
}
