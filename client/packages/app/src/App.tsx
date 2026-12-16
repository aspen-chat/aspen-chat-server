import { RouterProvider } from "@tanstack/react-router";
import { useState } from "react";
import { AspenProvider } from "@/api/AspenProvider";
import { useOpenAppLinks } from "@/api/appLinks";
import { detectShell, rememberServerUrl, startingServer } from "@/config";
import { InsecurePage } from "@/features/auth/InsecurePage";
import { SavedSignInsGate } from "@/features/auth/SavedSignInsGate";
import { ServerForm } from "@/features/auth/ServerForm";
import { ServerChoiceContext } from "@/features/auth/serverChoice";
import { Toasts } from "@/features/layout/Toasts";
import { NativeVideoBackdrop } from "@/features/voice/NativeVideoBackdrop";
import { router } from "@/router";

/** The app, once the sign-ins saved on this device can be read. */
export function App() {
  return (
    <SavedSignInsGate>
      <ChosenServer />
    </SavedSignInsGate>
  );
}

/** The deployment the app starts with (`startingServer`), or why there can be none. */
function ChosenServer() {
  const [starting] = useState(() => startingServer());
  switch (starting.kind) {
    case "known":
      return <ServerGate initial={starting.url} />;
    case "ask":
      return <ServerGate initial={null} />;
    case "insecurePage":
      return <InsecurePage origin={starting.origin} />;
    default:
      return starting satisfies never;
  }
}

/**
 * Chooses the server (`initial`, or the user's answer to `ServerForm` in a shell with none),
 * then hands the page to the router. Everything the router renders lives inside
 * `<AspenProvider>`, so the client for the chosen server is available to every route.
 */
function ServerGate({ initial }: { initial: string | null }) {
  const [serverUrl, setServerUrl] = useState(initial);
  const [choosingServer, setChoosingServer] = useState(false);
  const [offeredServer, setOfferedServer] = useState<string | null>(null);

  function choose(url: string) {
    rememberServerUrl(url);
    setServerUrl(url);
    setChoosingServer(false);
  }

  // A sign-in code opened before any server is chosen names the one to use, which the server
  // form offers rather than choosing it: a link can name any server.
  useOpenAppLinks((link) => {
    if (serverUrl === null) {
      setOfferedServer(link.server);
    }
  });

  if (serverUrl === null || choosingServer) {
    return (
      <main className="flex min-h-full items-center justify-center p-6">
        <ServerForm
          onSubmit={choose}
          offered={serverUrl === null ? offeredServer : null}
          {...(serverUrl === null
            ? {}
            : {
                onCancel: () => {
                  setChoosingServer(false);
                },
              })}
        />
      </main>
    );
  }

  return (
    <AspenProvider serverUrl={serverUrl} chooseServer={choose}>
      <ServerChoiceContext.Provider
        value={{
          serverUrl,
          changeServer:
            detectShell() === "web"
              ? null
              : () => {
                  setChoosingServer(true);
                },
          switchServer: detectShell() === "web" ? null : choose,
        }}
      >
        <RouterProvider router={router} />
        <Toasts fallback />
        <NativeVideoBackdrop />
      </ServerChoiceContext.Provider>
    </AspenProvider>
  );
}
