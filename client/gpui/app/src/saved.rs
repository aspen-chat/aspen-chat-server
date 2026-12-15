//! What the app keeps between runs, and the clients made over it.

use aspen_client_api::DeploymentProfile;
use aspen_client_core::accounts::{Account, PRIMARY_ACCOUNT, foreign_session_key};
use aspen_client_core::deployments::deployment_url;
use aspen_client_core::net::{
    Client, ClientOptions, SERVER_URL_KEY, SESSION_KEY, SessionStore, SessionVault, Storage,
    StorageClockOffsetStore, StorageDeviceCredentialStore, StorageSessionStore,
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

/// The install's storage and saved sign-ins, once they are open.
#[derive(Clone)]
pub struct Saved {
    pub io: Io,
    storage: Rc<dyn Storage>,
    /// `None` in a browser tab, whose sessions are kept in `storage`.
    vault: Option<SessionVault>,
    page_origin: Option<String>,
    /// The profile last read from each server chosen this run, by origin, which its welcome shows
    /// while it reads the profile afresh.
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
            storage,
            vault,
            page_origin,
            profiles: Rc::default(),
        }
    }

    /// The install's storage, where device preferences and what is kept per deployment are.
    pub fn storage(&self) -> &Rc<dyn Storage> {
        &self.storage
    }

    /// The deployment the app starts on: the page's own in a browser tab, otherwise the one
    /// last chosen, unless it is no longer one this build may reach.
    pub fn starting_server(&self) -> StartingServer {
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

    pub fn remember_server(&self, origin: &str) {
        self.storage.set(SERVER_URL_KEY, origin);
    }

    fn sessions(&self, key: &str) -> Box<dyn SessionStore> {
        match &self.vault {
            Some(vault) => vault.store(key),
            None => Box::new(StorageSessionStore::new(self.storage.clone(), key)),
        }
    }

    /// Whether a session is kept for the account signed in last.
    pub fn has_session(&self) -> bool {
        self.sessions(SESSION_KEY).load().is_some()
    }

    /// A client of the deployment at `origin`, as `normalize_server_url` wrote it, keeping its
    /// session and device credential here.
    pub fn client(&self, origin: String) -> Client {
        self.client_with(origin, PRIMARY_ACCOUNT, SESSION_KEY)
    }

    /// The clients `account`, signed in at home as `home_user`, uses at other deployments, each
    /// keeping its session and device credential apart from every other account's and
    /// deployment's.
    pub fn abroad(&self, account: &Account, home_user: UserId) -> Abroad {
        let (saved, account) = (self.clone(), account.clone());
        let home_user = home_user.to_string();
        Rc::new(move |domain| {
            let key = foreign_session_key(&account, &home_user, domain);
            saved.client_with(deployment_url(domain), &account.id, &key)
        })
    }

    /// A client of the deployment at `origin` for the account this install knows as `account`,
    /// keeping its session under `session_key`.
    fn client_with(&self, origin: String, account: &str, session_key: &str) -> Client {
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
    use aspen_client_core::net::{MemoryStorage, Storage};
    use aspen_client_io::Io;
    use std::rc::Rc;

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
