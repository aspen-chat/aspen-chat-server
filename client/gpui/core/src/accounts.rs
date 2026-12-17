//! The accounts an install holds (`AccountRegistry`, `packages/protocol/src/accounts.ts`): which
//! there are and on which servers, never a token, kept in the install's storage under the key and
//! in the shape the TypeScript client keeps them, so either reads what the other wrote. Their
//! sessions are in the saved sign-ins, under the keys [`account_session_key`] and
//! [`foreign_session_key`] name, each given only to the deployment it records having issued it
//! (`crate::net::Session::is_from`). `spec/accounts_vectors.json` holds both clients to the same
//! reading, keys, and deployment a kept session is given to.

use crate::net::{SESSION_KEY, Storage, UnrecordedSession};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::rc::Rc;

/// The most accounts one install may hold: each keeps a sync per deployment it uses.
pub const MAX_ACCOUNTS: usize = 5;

/// The account an install starts with, whose session keeps the key it has always had.
pub const PRIMARY_ACCOUNT: &str = "primary";

/// Where the list is kept. The TypeScript client's `STORAGE_KEY` in `accounts.ts`.
pub const ACCOUNTS_KEY: &str = "aspen.accounts";

/// The version of the kept list's shape; a list of any other is read as none kept.
const KEPT_VERSION: u64 = 1;

/// One sign-in at a home deployment. `id` is this install's own, never a server's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    /// The home's origin, as `normalize_server_url` wrote it.
    pub server_url: String,
}

impl Account {
    pub fn is_primary(&self) -> bool {
        self.id == PRIMARY_ACCOUNT
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountsState {
    /// Whether Settings' several accounts are on.
    pub enabled: bool,
    /// The account last in front, which a window with none of its own opens on.
    pub front: String,
    pub accounts: Vec<Account>,
}

/// Where a window keeps the account it shows, in storage of its own (a browser tab's
/// `sessionStorage`), so two tabs may show two. The TypeScript client's `FRONT_KEY`.
pub const WINDOW_FRONT_KEY: &str = "aspen.accounts.front";

/// The account a window shows (`AccountsHub`'s front): the one it kept in `window`, its own
/// storage, while that is still held, and else the one last in front anywhere.
pub fn window_front(state: &AccountsState, window: Option<&dyn Storage>) -> String {
    window
        .and_then(|window| window.get(WINDOW_FRONT_KEY))
        .filter(|kept| state.accounts.iter().any(|account| &account.id == kept))
        .unwrap_or_else(|| state.front.clone())
}

/// Keeps `id` as the account the window whose storage is `window` shows.
pub fn keep_window_front(window: Option<&dyn Storage>, id: &str) {
    if let Some(window) = window {
        window.set(WINDOW_FRONT_KEY, id);
    }
}

/// Where `account`'s session at its home is kept.
pub fn account_session_key(account: &Account) -> String {
    if account.is_primary() {
        SESSION_KEY.to_owned()
    } else {
        format!("{SESSION_KEY}.account.{}", account.id)
    }
}

/// Where `account`'s session at another deployment, `domain`, is kept. An added account's keys
/// are made of this install's own id: a home chooses the user ids it reports, and must not be able
/// to name another account's sessions with one. The first account's keep the key an install with
/// one account has always used, which names the user its home reports, `home_user`.
pub fn foreign_session_key(account: &Account, home_user: &str, domain: &str) -> String {
    if account.is_primary() {
        format!("{SESSION_KEY}.{home_user}@{domain}")
    } else {
        format!("{}@{domain}", account_session_key(account))
    }
}

/// Where `account`'s device credential for the deployment at `host` (its address's host and any
/// port not the scheme's own) is kept: one key per deployment, so changing the server never
/// presents one server's credential to another, and per account, so that signing in does not tell
/// a deployment two accounts share this device. The TypeScript client's `deviceKey`
/// (`src/api/devices.ts`).
pub fn device_key(host: &str, account: &str) -> String {
    if account == PRIMARY_ACCOUNT {
        format!("aspen.device.{host}")
    } else {
        format!("aspen.device.{host}.{account}")
    }
}

/// The list as kept, before the chosen server is laid over it.
struct Kept {
    enabled: bool,
    front: Option<String>,
    accounts: Vec<Account>,
}

/// The accounts this install holds, kept in `storage`. An install that has not turned several
/// accounts on holds one account, on the server it chose.
pub struct AccountRegistry {
    storage: Rc<dyn Storage>,
    new_id: Box<dyn Fn() -> String>,
}

impl AccountRegistry {
    /// Ids of accounts added are random UUIDs, as `crypto.randomUUID` makes them.
    pub fn new(storage: Rc<dyn Storage>) -> AccountRegistry {
        AccountRegistry::with_ids(storage, Box::new(random_id))
    }

    pub fn with_ids(storage: Rc<dyn Storage>, new_id: Box<dyn Fn() -> String>) -> AccountRegistry {
        AccountRegistry { storage, new_id }
    }

    fn kept(&self) -> Kept {
        let none = Kept {
            enabled: false,
            front: None,
            accounts: Vec::new(),
        };
        let Some(raw) = self.storage.get(ACCOUNTS_KEY) else {
            return none;
        };
        let Ok(Value::Object(kept)) = serde_json::from_str::<Value>(&raw) else {
            return none;
        };
        let (Some(KEPT_VERSION), Some(Value::Array(accounts))) = (
            kept.get("version").and_then(Value::as_u64),
            kept.get("accounts"),
        ) else {
            return none;
        };
        let mut seen = HashSet::new();
        let accounts: Vec<Account> = accounts
            .iter()
            .filter_map(parse_account)
            .filter(|account| seen.insert(account.id.clone()))
            .take(MAX_ACCOUNTS)
            .collect();
        Kept {
            enabled: kept.get("enabled") == Some(&Value::Bool(true)),
            front: kept.get("front").and_then(Value::as_str).map(str::to_owned),
            accounts,
        }
    }

    fn keep(&self, state: &AccountsState) {
        let mut kept = serde_json::json!({ "version": KEPT_VERSION });
        if let (Value::Object(kept), Ok(Value::Object(state))) =
            (&mut kept, serde_json::to_value(state))
        {
            kept.extend(state);
        }
        self.storage.set(ACCOUNTS_KEY, &kept.to_string());
    }

    /// What becomes of a session kept at an account's home before sessions recorded their
    /// server. Its key names the account and not the server. Until a list is kept, as it is once
    /// several accounts have been turned on, the install's one session at home is the chosen
    /// server's, which changes only while signed out, so it is adopted. Once one is, an account
    /// may have moved between servers since, so which issued it cannot be told, and it is
    /// forgotten.
    pub fn unrecorded_session(&self) -> UnrecordedSession {
        if self.storage.get(ACCOUNTS_KEY).is_some() {
            UnrecordedSession::Forget
        } else {
            UnrecordedSession::Adopt
        }
    }

    /// Whether several accounts are on, which needs no chosen server to tell.
    pub fn enabled(&self) -> bool {
        self.kept().enabled
    }

    /// The state as it stands, for an install whose chosen server is `chosen_server`. With
    /// several accounts off there is one account, on that server.
    pub fn state(&self, chosen_server: &str) -> AccountsState {
        let kept = self.kept();
        let first = kept.accounts.first().cloned().unwrap_or_else(|| Account {
            id: PRIMARY_ACCOUNT.to_owned(),
            server_url: chosen_server.to_owned(),
        });
        let accounts = if !kept.enabled {
            vec![Account {
                id: first.id.clone(),
                server_url: chosen_server.to_owned(),
            }]
        } else if kept.accounts.is_empty() {
            vec![first.clone()]
        } else {
            kept.accounts
        };
        let front = kept
            .front
            .filter(|front| accounts.iter().any(|account| &account.id == front))
            .unwrap_or_else(|| accounts.first().map_or(first.id, |a| a.id.clone()));
        AccountsState {
            enabled: kept.enabled,
            front,
            accounts,
        }
    }

    pub fn enable(&self, chosen_server: &str) {
        let state = self.state(chosen_server);
        self.keep(&AccountsState {
            enabled: true,
            ..state
        });
    }

    /// Turns several accounts off, keeping `keep` alone, or the first when `keep` is not held,
    /// and answers the account kept, on its own server. With several accounts off the one account
    /// is on the chosen server, so the caller makes that server the chosen one: else the account
    /// kept would open signed out on another server, whose client refuses the session it holds.
    pub fn disable(&self, chosen_server: &str, keep: &str) -> Account {
        let state = self.state(chosen_server);
        let kept = state
            .accounts
            .iter()
            .find(|account| account.id == keep)
            .or(state.accounts.first())
            .cloned()
            .unwrap_or_else(|| Account {
                id: PRIMARY_ACCOUNT.to_owned(),
                server_url: chosen_server.to_owned(),
            });
        self.keep(&AccountsState {
            enabled: false,
            front: kept.id.clone(),
            accounts: vec![kept.clone()],
        });
        kept
    }

    /// An account not yet held, for signing in to.
    pub fn draft(&self, server_url: &str) -> Account {
        Account {
            id: (self.new_id)(),
            server_url: server_url.to_owned(),
        }
    }

    /// Holds `account`, unless the install already holds as many as it may.
    pub fn add(&self, chosen_server: &str, account: Account) -> bool {
        let mut state = self.state(chosen_server);
        if state.accounts.len() >= MAX_ACCOUNTS {
            return false;
        }
        state.accounts.push(account);
        self.keep(&state);
        true
    }

    /// Stops holding `id`. The last account stays, for signing in to again.
    pub fn remove(&self, chosen_server: &str, id: &str) {
        let mut state = self.state(chosen_server);
        state.accounts.retain(|account| account.id != id);
        if state.accounts.is_empty() {
            return;
        }
        self.keep(&state);
    }

    /// Notes that `id` signed in at `server_url`, which an account signed in to again may
    /// change. With several accounts off, the one account's server is the chosen one.
    pub fn set_server(&self, chosen_server: &str, id: &str, server_url: &str) {
        let mut state = self.state(chosen_server);
        if !state.enabled {
            return;
        }
        for account in &mut state.accounts {
            if account.id == id {
                account.server_url = server_url.to_owned();
            }
        }
        self.keep(&state);
    }

    pub fn set_front(&self, chosen_server: &str, id: &str) {
        let state = self.state(chosen_server);
        self.keep(&AccountsState {
            front: id.to_owned(),
            ..state
        });
    }
}

/// A random (version 4) UUID, from the system's random bytes.
fn random_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the system gives random bytes");
    uuid::Builder::from_random_bytes(bytes)
        .into_uuid()
        .to_string()
}

fn parse_account(raw: &Value) -> Option<Account> {
    let id = raw.get("id")?.as_str()?;
    let server_url = raw.get("serverUrl")?.as_str()?;
    (!id.is_empty()).then(|| Account {
        id: id.to_owned(),
        server_url: server_url.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::MemoryStorage;
    use std::cell::Cell;

    const HOME: &str = "https://home.example";

    fn registry(storage: Rc<dyn Storage>) -> AccountRegistry {
        let next = Cell::new(0);
        AccountRegistry::with_ids(
            storage,
            Box::new(move || {
                next.set(next.get() + 1);
                format!("added-{}", next.get())
            }),
        )
    }

    fn storage() -> Rc<dyn Storage> {
        Rc::new(MemoryStorage::default())
    }

    #[test]
    fn a_window_shows_the_account_it_kept_and_else_the_one_last_in_front() {
        let install = storage();
        let accounts = registry(install.clone());
        accounts.enable(HOME);
        let added = accounts.draft("https://b.example");
        assert!(accounts.add(HOME, added.clone()));
        let (tab, other_tab) = (storage(), storage());
        // A window that kept none opens on the one last in front.
        assert_eq!(
            window_front(&accounts.state(HOME), Some(&*tab)),
            PRIMARY_ACCOUNT
        );
        keep_window_front(Some(&*tab), &added.id);
        accounts.set_front(HOME, &added.id);
        // Another window brings the first account forward; this one keeps its own.
        keep_window_front(Some(&*other_tab), PRIMARY_ACCOUNT);
        accounts.set_front(HOME, PRIMARY_ACCOUNT);
        assert_eq!(window_front(&accounts.state(HOME), Some(&*tab)), added.id);
        assert_eq!(
            window_front(&accounts.state(HOME), Some(&*other_tab)),
            PRIMARY_ACCOUNT
        );
        // Without storage of its own, a window shows the install's.
        assert_eq!(window_front(&accounts.state(HOME), None), PRIMARY_ACCOUNT);
        // One it kept that is no longer held gives way to the one last in front.
        accounts.remove(HOME, &added.id);
        assert_eq!(
            window_front(&accounts.state(HOME), Some(&*tab)),
            PRIMARY_ACCOUNT
        );
    }

    #[test]
    fn keeps_added_accounts_and_the_one_in_front_across_instances() {
        let kept = storage();
        let first = registry(kept.clone());
        first.enable(HOME);
        let added = first.draft("https://b.example");
        assert!(first.add(HOME, added.clone()));
        first.set_front(HOME, &added.id);
        let state = registry(kept).state(HOME);
        assert!(state.enabled);
        assert_eq!(state.front, added.id);
        let servers: Vec<&str> = state.accounts.iter().map(|a| &*a.server_url).collect();
        assert_eq!(servers, [HOME, "https://b.example"]);
    }

    #[test]
    fn follows_an_account_signed_in_again_elsewhere_only_while_several_are_on() {
        let accounts = registry(storage());
        accounts.set_server(HOME, PRIMARY_ACCOUNT, "https://c.example");
        assert_eq!(accounts.state(HOME).accounts[0].server_url, HOME);
        accounts.enable(HOME);
        let added = accounts.draft("https://b.example");
        assert!(accounts.add(HOME, added.clone()));
        accounts.set_server(HOME, &added.id, "https://c.example");
        let servers: Vec<String> = accounts
            .state(HOME)
            .accounts
            .into_iter()
            .map(|account| account.server_url)
            .collect();
        assert_eq!(servers, [HOME, "https://c.example"]);
    }

    #[test]
    fn refuses_an_account_past_the_limit() {
        let accounts = registry(storage());
        accounts.enable(HOME);
        for _ in 1..MAX_ACCOUNTS {
            assert!(accounts.add(HOME, accounts.draft(HOME)));
        }
        assert!(!accounts.add(HOME, accounts.draft(HOME)));
        assert_eq!(accounts.state(HOME).accounts.len(), MAX_ACCOUNTS);
    }

    #[test]
    fn moves_the_front_off_a_removed_account_and_keeps_the_last_one() {
        let accounts = registry(storage());
        accounts.enable(HOME);
        let added = accounts.draft(HOME);
        accounts.add(HOME, added.clone());
        accounts.set_front(HOME, &added.id);
        accounts.remove(HOME, &added.id);
        assert_eq!(accounts.state(HOME).front, PRIMARY_ACCOUNT);
        accounts.remove(HOME, PRIMARY_ACCOUNT);
        let ids: Vec<String> = accounts
            .state(HOME)
            .accounts
            .into_iter()
            .map(|a| a.id)
            .collect();
        assert_eq!(ids, [PRIMARY_ACCOUNT]);
    }

    #[test]
    fn keeps_the_account_in_front_on_its_own_server_when_turned_off() {
        let accounts = registry(storage());
        accounts.enable(HOME);
        let added = accounts.draft("https://b.example");
        accounts.add(HOME, added.clone());
        assert_eq!(accounts.disable(HOME, &added.id), added);
        assert!(!accounts.enabled());
        assert_eq!(
            accounts.state("https://b.example"),
            AccountsState {
                enabled: false,
                front: added.id.clone(),
                accounts: vec![added],
            }
        );
    }

    #[test]
    fn device_keys_name_an_added_account_and_leave_the_first_accounts_as_they_were() {
        assert_eq!(
            device_key("home.example", PRIMARY_ACCOUNT),
            "aspen.device.home.example"
        );
        assert_eq!(
            device_key("home.example:8443", "local"),
            "aspen.device.home.example:8443.local"
        );
    }

    /// `spec/accounts_vectors.json`, which the TypeScript client's `accountsVectors.test.ts`
    /// runs too. Its `presenting` cases are [`crate::net::Session::is_from`]'s.
    #[test]
    fn reads_and_keys_as_the_vectors_say() {
        let vectors: Value =
            serde_json::from_str(include_str!("../../../../spec/accounts_vectors.json")).unwrap();
        for case in vectors["reading"].as_array().unwrap() {
            let kept = storage();
            if let Some(raw) = case["kept"].as_str() {
                kept.set(ACCOUNTS_KEY, raw);
            }
            let state = registry(kept).state(case["chosen"].as_str().unwrap());
            let expected: AccountsState = serde_json::from_value(case["state"].clone()).unwrap();
            assert_eq!(state, expected, "{}", case["name"]);
        }
        for case in vectors["keys"].as_array().unwrap() {
            let account: Account = serde_json::from_value(case["account"].clone()).unwrap();
            assert_eq!(
                account_session_key(&account),
                case["session"],
                "{account:?}"
            );
            for foreign in case["foreign"].as_array().unwrap() {
                assert_eq!(
                    foreign_session_key(
                        &account,
                        foreign["homeUser"].as_str().unwrap(),
                        foreign["domain"].as_str().unwrap()
                    ),
                    foreign["key"],
                    "{account:?} {foreign}"
                );
            }
        }
        for case in vectors["presenting"].as_array().unwrap() {
            let session = crate::net::Session {
                server: case["server"].as_str().map(str::to_owned),
                ..serde_json::from_value(serde_json::json!({
                    "userId": "0190f0a0-0000-7000-8000-000000000001",
                    "refreshToken": "refresh",
                    "sessionToken": "session",
                    "sessionTokenExpires": "2099-01-01T00:00:00Z",
                }))
                .unwrap()
            };
            let unrecorded: UnrecordedSession =
                serde_json::from_value(case["unrecorded"].clone()).unwrap();
            assert_eq!(
                session.is_from(case["client"].as_str().unwrap(), unrecorded),
                case["presented"].as_bool().unwrap(),
                "{}",
                case["name"]
            );
        }
        for case in vectors["unrecorded"].as_array().unwrap() {
            let kept = storage();
            if let Some(raw) = case["kept"].as_str() {
                kept.set(ACCOUNTS_KEY, raw);
            }
            let expected: UnrecordedSession =
                serde_json::from_value(case["unrecorded"].clone()).unwrap();
            assert_eq!(
                registry(kept).unrecorded_session(),
                expected,
                "{}",
                case["name"]
            );
        }
        for case in vectors["disabling"].as_array().unwrap() {
            let kept = storage();
            if let Some(raw) = case["kept"].as_str() {
                kept.set(ACCOUNTS_KEY, raw);
            }
            let accounts = registry(kept);
            let keeps: Account = serde_json::from_value(case["keeps"].clone()).unwrap();
            assert_eq!(
                accounts.disable(
                    case["chosen"].as_str().unwrap(),
                    case["keep"].as_str().unwrap()
                ),
                keeps,
                "{}",
                case["name"]
            );
            let expected: AccountsState = serde_json::from_value(case["state"].clone()).unwrap();
            assert_eq!(
                accounts.state(&keeps.server_url),
                expected,
                "{}",
                case["name"]
            );
        }
    }
}
