import { useState, useSyncExternalStore, type ReactNode } from "react";
import { AccountsContext, AccountsHub } from "./accounts";
import { AspenClientContext, HomeClientContext } from "./context";

/**
 * Owns this install's accounts on the chosen server (`AccountsHub`). A server chosen on the
 * signed-out screens means a new hub, with clients of that server; the server the hub chose itself
 * (`chooseServer`, as turning multiple accounts off does) keeps it, and the account it kept stays
 * connected. Until an account's own scope says otherwise, the client in reach is the front one's.
 */
export function AspenProvider({
  serverUrl,
  chooseServer,
  children,
}: {
  serverUrl: string;
  chooseServer: (serverUrl: string) => void;
  children: ReactNode;
}) {
  const [hub, setHub] = useState(() => new AccountsHub(serverUrl, chooseServer));
  if (hub.chosenServer !== serverUrl) {
    setHub(new AccountsHub(serverUrl, chooseServer));
  }
  const view = useSyncExternalStore(hub.subscribe, hub.view);
  const client = (view.entries.find((e) => e.account.id === view.front) ?? view.entries[0])?.client;
  if (client === undefined) {
    throw new Error("an install always holds an account");
  }
  return (
    <AccountsContext.Provider value={hub}>
      <HomeClientContext.Provider value={client}>
        <AspenClientContext.Provider value={client}>{children}</AspenClientContext.Provider>
      </HomeClientContext.Provider>
    </AccountsContext.Provider>
  );
}
