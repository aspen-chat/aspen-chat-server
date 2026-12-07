import { isLoopbackHost } from "@aspen/protocol";
import { useMessages } from "@/i18n/context";
import { format } from "@/i18n/messages";
import { AspenIcon } from "./AspenIcon";

/**
 * Shown in place of the app when the web client's page was opened at an origin it may not reach
 * (`securelyReached`): plain HTTP, outside a development build at this machine. The page's origin
 * is the only deployment the web client can use, so asking for another would offer a choice with
 * no answer. Opened at this machine, the reader is whoever built and serves it, who is told how
 * to make a build that reaches it.
 */
export function InsecurePage({ origin }: { origin: string }) {
  const m = useMessages();
  const { host, hostname } = new URL(origin);
  return (
    <main className="flex min-h-full items-center justify-center p-6">
      <div className="flex w-full max-w-md flex-col items-center gap-4 text-center">
        <AspenIcon />
        <h1 className="text-xl font-semibold">{m.insecurePage.heading}</h1>
        <p>{format(m.insecurePage.body, { host })}</p>
        {isLoopbackHost(hostname) && (
          <p className="text-sm text-ink-muted">{m.insecurePage.developmentBuild}</p>
        )}
      </div>
    </main>
  );
}
