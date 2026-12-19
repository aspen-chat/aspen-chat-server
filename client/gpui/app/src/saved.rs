//! What the app keeps between runs, and the clients made over it.

use aspen_client_api::DeploymentProfile;
use aspen_client_core::accounts::{
    Account, AccountRegistry, PRIMARY_ACCOUNT, account_session_key, foreign_session_key,
};
use aspen_client_core::deployments::deployment_url;
use aspen_client_core::net::{
    Client, ClientOptions, SERVER_URL_KEY, SessionStore, SessionVault, Storage,
    StorageClockOffsetStore, StorageDeviceCredentialStore, StorageSessionStore, UnrecordedSession,
};
use aspen_client_core::signed_out::{StartingServer, starting_server};
use aspen_client_io::Io;
use aspen_wire::UserId;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Whether plain `http:` may reach this machine's own addresses: in a development build, whose
/// server runs there, and in a build with the `loopback-http` feature.
pub const LOOPBACK_PLAIN_TEXT: bool = cfg!(any(debug_assertions, feature = "loopback-http"));

/// Makes the client of another deployment, named by its domain, for one account signed in at its
/// home ([`Saved::abroad`]).
pub type Abroad = Rc<dyn Fn(&str) -> Client>;

/// The install's storage and saved sign-ins, once they are open, as one account of the install
/// keeps them ([`Saved::for_account`]).
#[derive(Clone)]
pub struct Saved {
    pub io: Io,
    /// The account whose sessions and device credentials this keeps.
    account: Account,
    storage: Rc<dyn Storage>,
    /// `None` in a browser tab, whose sessions are kept in `storage`.
    vault: Option<SessionVault>,
    page_origin: Option<String>,
    /// The profile last read from each server chosen this run, by origin, or the one the page was
    /// served with, which its welcome shows while it reads the profile afresh.
    profiles: Rc<RefCell<HashMap<String, DeploymentProfile>>>,
}

impl Saved {
    pub fn new(
        io: Io,
        storage: Rc<dyn Storage>,
        vault: Option<SessionVault>,
        page_origin: Option<String>,
    ) -> Saved {
        Saved {
            io,
            account: Account {
                id: PRIMARY_ACCOUNT.to_owned(),
                server_url: String::new(),
            },
            storage,
            vault,
            page_origin,
            profiles: Rc::default(),
        }
    }

    /// What `account` keeps: its sessions and device credentials, apart from every other
    /// account's, on the same storage and saved sign-ins.
    pub fn for_account(&self, account: &Account) -> Saved {
        Saved {
            account: account.clone(),
            ..self.clone()
        }
    }

    pub fn account(&self) -> &Account {
        &self.account
    }

    /// The install's storage, where device preferences and what is kept per deployment are.
    pub fn storage(&self) -> &Rc<dyn Storage> {
        &self.storage
    }

    /// The deployment the app starts on: the page's own in a browser tab, an added account's
    /// own once it has one, otherwise the one last chosen, unless it is no longer one this build
    /// may reach.
    pub fn starting_server(&self) -> StartingServer {
        if !self.account.is_primary() && !self.account.server_url.is_empty() {
            return StartingServer::Known(self.account.server_url.clone());
        }
        starting_server(
            self.page_origin.as_deref(),
            self.storage.get(SERVER_URL_KEY).as_deref(),
            LOOPBACK_PLAIN_TEXT,
        )
    }

    /// Whether the server is the page's, so there is none to choose.
    pub fn server_is_fixed(&self) -> bool {
        self.page_origin.is_some()
    }

    /// The profile last read from the deployment at `origin` this run.
    pub fn last_profile(&self, origin: &str) -> Option<DeploymentProfile> {
        self.profiles.borrow().get(origin).cloned()
    }

    pub fn note_profile(&self, origin: &str, profile: DeploymentProfile) {
        self.profiles
            .borrow_mut()
            .insert(origin.to_owned(), profile);
    }

    /// Remembers `origin` as the server the app starts on, as the first account's, and while
    /// several accounts are off the one account's, server; an added account while several are on
    /// keeps its own with the list of accounts instead (`AccountRegistry::set_server`).
    pub fn remember_server(&self, origin: &str) {
        if self.account.is_primary() || !AccountRegistry::new(self.storage.clone()).enabled() {
            self.storage.set(SERVER_URL_KEY, origin);
        }
    }

    /// Turns several accounts off, keeping `keep` alone (`AccountRegistry::disable`), and makes
    /// its server the one the app starts on, where its session is: with several off, the one
    /// account is on that server.
    pub fn keep_alone(&self, registry: &AccountRegistry, chosen: &str, keep: &str) -> Account {
        let kept = registry.disable(chosen, keep);
        if !kept.server_url.is_empty() {
            self.storage.set(SERVER_URL_KEY, &kept.server_url);
        }
        kept
    }

    fn sessions(&self, key: &str) -> Box<dyn SessionStore> {
        match &self.vault {
            Some(vault) => vault.store(key),
            None => Box::new(StorageSessionStore::new(self.storage.clone(), key)),
        }
    }

    /// A client of the account's home at `origin`, while it is signed in there: a session is
    /// kept for it that the deployment at `origin` issued.
    pub fn signed_in_client(&self, origin: String) -> Option<Client> {
        let client = self.client(origin);
        client.session().is_some().then_some(client)
    }

    /// A client of the deployment at `origin`, as `normalize_server_url` wrote it, keeping the
    /// account's session and device credential there. The session's key names the account and
    /// not the server, so one kept before sessions recorded their server is the registry's to
    /// decide (`AccountRegistry::unrecorded_session`).
    pub fn client(&self, origin: String) -> Client {
        let key = account_session_key(&self.account);
        let unrecorded = AccountRegistry::new(self.storage.clone()).unrecorded_session();
        self.client_with(origin, &self.account.id, &key, unrecorded)
    }

    /// The clients the account, signed in at home as `home_user`, uses at other deployments,
    /// each keeping its session and device credential apart from every other account's and
    /// deployment's. A session's key names its deployment, so one kept before sessions recorded
    /// their server is that deployment's.
    pub fn abroad(&self, home_user: UserId) -> Abroad {
        let (saved, account) = (self.clone(), self.account.clone());
        let home_user = home_user.to_string();
        Rc::new(move |domain| {
            let key = foreign_session_key(&account, &home_user, domain);
            saved.client_with(
                deployment_url(domain),
                &account.id,
                &key,
                UnrecordedSession::Adopt,
            )
        })
    }

    /// A client of the deployment at `origin` for the account this install knows as `account`,
    /// keeping its session under `session_key`.
    fn client_with(
        &self,
        origin: String,
        account: &str,
        session_key: &str,
        unrecorded_session: UnrecordedSession,
    ) -> Client {
        let url = url::Url::parse(&origin).expect("a normalized address parses");
        Client::new(ClientOptions {
            devices: Box::new(StorageDeviceCredentialStore::of(
                self.storage.clone(),
                &url,
                account,
            )),
            base_url: origin,
            loopback_plain_text: LOOPBACK_PLAIN_TEXT,
            transport: Rc::new(self.io.clone()),
            runtime: Rc::new(self.io.clone()),
            sessions: self.sessions(session_key),
            unrecorded_session,
            clock: Some(Box::new(StorageClockOffsetStore::new(
                self.storage.clone(),
                &url,
            ))),
            solver: self.io.solver(),
        })
        .expect("a normalized address is one the client takes")
    }
}

#[cfg(test)]
mod tests {
    use super::Saved;
    use aspen_client_core::accounts::{Account, AccountRegistry};
    use aspen_client_core::net::{MemoryStorage, Session, Storage};
    use aspen_client_core::signed_out::StartingServer;
    use aspen_client_io::Io;
    use std::rc::Rc;

    const A: &str = "https://a.example";
    const B: &str = "https://b.example";

    fn session(token: &str) -> Session {
        serde_json::from_value(serde_json::json!({
            "userId": "0190f0a0-0000-7000-8000-000000000001",
            "refreshToken": "refresh",
            "sessionToken": token,
            "sessionTokenExpires": "2099-01-01T00:00:00Z",
        }))
        .unwrap()
    }

    /// An install whose chosen server is A, with several accounts on and an account of B added
    /// and signed in there.
    fn with_an_account_of_b() -> (Saved, AccountRegistry, Account) {
        let storage: Rc<dyn Storage> = Rc::new(MemoryStorage::default());
        let saved = Saved::new(Io::new().unwrap(), storage.clone(), None, None);
        saved.remember_server(A);
        let registry = AccountRegistry::new(storage);
        registry.enable(A);
        let added = Account {
            id: "added".into(),
            server_url: B.into(),
        };
        assert!(registry.add(A, added.clone()));
        saved
            .for_account(&added)
            .client(B.into())
            .adopt(session("b-session"));
        (saved, registry, added)
    }

    #[test]
    fn turned_off_the_account_kept_opens_signed_in_on_its_own_server() {
        let (saved, registry, added) = with_an_account_of_b();
        assert_eq!(saved.keep_alone(&registry, A, &added.id), added);
        let StartingServer::Known(chosen) = saved.starting_server() else {
            panic!("a server is chosen");
        };
        assert_eq!(chosen, B);
        assert_eq!(
            registry.state(&chosen).accounts,
            std::slice::from_ref(&added)
        );
        let client = saved
            .for_account(&added)
            .signed_in_client(chosen)
            .expect("signed in on its own server");
        assert_eq!(client.session().unwrap().session_token, "b-session");
    }

    #[test]
    fn a_session_is_never_given_to_a_server_that_did_not_issue_it() {
        let (saved, _, added) = with_an_account_of_b();
        let elsewhere = Account {
            server_url: A.into(),
            ..added.clone()
        };
        assert!(
            saved
                .for_account(&elsewhere)
                .signed_in_client(A.into())
                .is_none()
        );
        // Forgotten, not kept for later.
        assert!(
            saved
                .for_account(&added)
                .signed_in_client(B.into())
                .is_none()
        );
    }

    #[test]
    fn a_client_starts_from_the_clock_offset_its_deployment_last_saved() {
        let storage: Rc<dyn Storage> = Rc::new(MemoryStorage::default());
        storage.set("aspen.clock.127.0.0.1:19420", "-90000");
        let saved = Saved::new(Io::new().unwrap(), storage.clone(), None, None);
        let client = saved.client("http://127.0.0.1:19420".into());
        assert!(client.clock().restored());
        assert_eq!(client.clock().offset_ms(), -90_000);
        client
            .clock()
            .note(Some("2027-01-15T08:00:00Z"), 1_800_000_060_000);
        assert_eq!(
            storage.get("aspen.clock.127.0.0.1:19420").as_deref(),
            Some("-60000")
        );
        let other = saved.client("http://127.0.0.1:19421".into());
        assert!(!other.clock().restored());
    }
}
