// The shared vectors in `spec/accounts_vectors.json`, which the GPUI client's `core::accounts` and
// `Session::is_from` run too, so either client reads the list of accounts the other kept, finds each
// account's sessions under the same keys, and gives a kept session to the same deployment.

import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  AccountRegistry,
  accountSessionKey,
  foreignSessionKey,
  sessionIsFrom,
  type Account,
  type AccountsState,
  type UnrecordedSession,
} from "../src";

interface ReadingCase {
  name: string;
  kept: string | null;
  chosen: string;
  state: AccountsState;
}

interface KeysCase {
  account: Account;
  session: string;
  foreign: { homeUser: string; domain: string; key: string }[];
}

interface PresentingCase {
  name: string;
  client: string;
  server: string | null;
  unrecorded: UnrecordedSession;
  presented: boolean;
}

interface UnrecordedCase {
  name: string;
  kept: string | null;
  unrecorded: UnrecordedSession;
}

interface DisablingCase {
  name: string;
  kept: string | null;
  chosen: string;
  keep: string;
  keeps: Account;
  state: AccountsState;
}

const vectors = JSON.parse(
  readFileSync(new URL("../../../../spec/accounts_vectors.json", import.meta.url), "utf8"),
) as {
  reading: ReadingCase[];
  keys: KeysCase[];
  presenting: PresentingCase[];
  unrecorded: UnrecordedCase[];
  disabling: DisablingCase[];
};

const session = {
  userId: "0190f0a0-0000-7000-8000-000000000001",
  refreshToken: "refresh",
  sessionToken: "session",
  sessionTokenExpires: "2099-01-01T00:00:00Z",
};

function storageHolding(kept: string | null): Storage {
  const map = new Map<string, string>();
  if (kept !== null) {
    map.set("aspen.accounts", kept);
  }
  return {
    get length() {
      return map.size;
    },
    clear: () => {
      map.clear();
    },
    getItem: (key) => map.get(key) ?? null,
    key: (index) => [...map.keys()][index] ?? null,
    removeItem: (key) => {
      map.delete(key);
    },
    setItem: (key, value) => {
      map.set(key, value);
    },
  };
}

describe("accounts vectors", () => {
  it.each(vectors.reading)("$name", ({ kept, chosen, state }) => {
    expect(new AccountRegistry(storageHolding(kept)).state(chosen)).toEqual(state);
  });

  it.each(vectors.keys)("keys the sessions of $account.id", ({ account, session, foreign }) => {
    expect(accountSessionKey(account)).toBe(session);
    for (const { homeUser, domain, key } of foreign) {
      expect(foreignSessionKey(account, homeUser, domain)).toBe(key);
    }
  });

  it.each(vectors.presenting)("$name", ({ client, server, unrecorded, presented }) => {
    const kept = server === null ? session : { ...session, server };
    expect(sessionIsFrom(kept, client, unrecorded)).toBe(presented);
  });

  it.each(vectors.unrecorded)("$name", ({ kept, unrecorded }) => {
    expect(new AccountRegistry(storageHolding(kept)).unrecordedSession()).toBe(unrecorded);
  });

  it.each(vectors.disabling)("$name", ({ kept, chosen, keep, keeps, state }) => {
    const registry = new AccountRegistry(storageHolding(kept));
    expect(registry.disable(chosen, keep)).toEqual(keeps);
    expect(registry.state(keeps.serverUrl)).toEqual(state);
  });
});
