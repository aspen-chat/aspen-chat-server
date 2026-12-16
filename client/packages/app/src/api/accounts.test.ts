import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AccountsHub } from "./accounts";

const A = "https://a.example";
const B = "https://b.example";

/** A session as kept before sessions recorded the server that issued them. */
const unrecorded = {
  userId: "0190f0a0-0000-7000-8000-000000000002",
  refreshToken: "kept-refresh",
  sessionToken: "kept-session",
  sessionTokenExpires: "2099-01-01T00:00:00Z",
};

/** Every request made, as `METHOD url authorization`. */
let sent: string[] = [];

beforeEach(() => {
  window.localStorage.clear();
  window.sessionStorage.clear();
  sent = [];
  vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) => {
    const request = new Request(input, init);
    sent.push(`${request.method} ${request.url} ${request.headers.get("authorization") ?? "-"}`);
    if (request.url === `${B}/api/v1/auth/login`) {
      return Promise.resolve(
        Response.json({
          status: "signedIn",
          userId: "0190f0a0-0000-7000-8000-000000000001",
          refreshToken: "b-refresh",
          sessionToken: "b-session",
          sessionTokenExpires: new Date(Date.now() + 3_600_000).toISOString(),
          twoFactorEnrollmentRequired: false,
        }),
      );
    }
    return Promise.resolve(new Response(null, { status: 204 }));
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("AccountsHub", () => {
  it("turned off, keeps the account in front on its own server, which becomes the chosen one", async () => {
    let chosen = A;
    const choose = (serverUrl: string) => {
      chosen = serverUrl;
    };
    const hub = new AccountsHub(A, choose);
    hub.enable();
    const added = hub.draft(B);
    await added.client.login("kate", "hunter22");
    expect(hub.commit(added)).toBe(true);
    await hub.disable();
    expect(chosen).toBe(B);
    expect(hub.chosenServer).toBe(B);
    expect(hub.view().entries.map(({ account }) => account)).toEqual([
      { id: added.account.id, serverUrl: B },
    ]);

    // As the app opens next, on the server it chose.
    const restarted = new AccountsHub(chosen, choose);
    const { front, entries } = restarted.view();
    const shown = entries.find(({ account }) => account.id === front);
    expect(shown?.account).toEqual({ id: added.account.id, serverUrl: B });
    expect(shown?.client.baseUrl).toBe(B);
    expect(shown?.client.session?.sessionToken).toBe("b-session");

    // Had it opened on the server chosen before, the account would be signed out there, and its
    // session forgotten rather than sent there.
    const elsewhere = new AccountsHub(A, choose);
    const there = elsewhere.view().entries[0];
    expect(there?.client.baseUrl).toBe(A);
    expect(there?.client.session).toBeNull();
    expect(sent.filter((request) => request.includes("b-session"))).toEqual([]);
  });

  it("takes a session kept before sessions recorded their server as the chosen server's", () => {
    window.localStorage.setItem("aspen.session", JSON.stringify(unrecorded));
    const hub = new AccountsHub(A, () => undefined);
    const client = hub.view().entries[0]?.client;
    expect(client?.session).toEqual({ ...unrecorded, server: A });
    expect(JSON.parse(window.localStorage.getItem("aspen.session") ?? "null")).toEqual({
      ...unrecorded,
      server: A,
    });
  });

  it("forgets one where a list of accounts was kept, which may have moved it", () => {
    window.localStorage.setItem(
      "aspen.accounts",
      JSON.stringify({
        version: 1,
        enabled: false,
        front: "local",
        accounts: [{ id: "local", serverUrl: B }],
      }),
    );
    window.localStorage.setItem("aspen.session.account.local", JSON.stringify(unrecorded));
    const hub = new AccountsHub(A, () => undefined);
    expect(hub.view().entries[0]?.client.session).toBeNull();
    expect(window.localStorage.getItem("aspen.session.account.local")).toBeNull();
  });
});
