// The shared vectors in `spec/accounts_vectors.json`, which the GPUI client's `core::accounts` runs
// too, so either client reads the list of accounts the other kept and finds each account's sessions
// under the same keys.

import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  AccountRegistry,
  accountSessionKey,
  foreignSessionKey,
  type Account,
  type AccountsState,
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

const vectors = JSON.parse(
  readFileSync(new URL("../../../../spec/accounts_vectors.json", import.meta.url), "utf8"),
) as { reading: ReadingCase[]; keys: KeysCase[] };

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
});
