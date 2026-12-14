//! What the app keeps between runs, and the clients made over it.

use aspen_client_core::net::{
    Client, ClientOptions, SERVER_URL_KEY, SESSION_KEY, SessionStore, SessionVault, Storage,
    StorageDeviceCredentialStore, StorageSessionStore, normalize_server_url,
};
use aspen_client_io::Io;
use std::rc::Rc;

/// Whether plain `http:` may reach this machine's own addresses: in a development build alone,
/// whose server runs there.
pub const LOOPBACK_PLAIN_TEXT: bool = cfg!(debug_assertions);

/// The install's storage and saved sign-ins, once they are open.
#[derive(Clone)]
pub struct Saved {
    pub io: Io,
    storage: Rc<dyn Storage>,
    /// `None` in a browser tab, whose sessions are kept in `storage`.
    vault: Option<SessionVault>,
    page_origin: Option<String>,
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
        }
    }

    /// The deployment the app starts on: the page's own in a browser tab, otherwise the one
    /// last signed in to, unless it is no longer one this build may reach. `None`: ask.
    pub fn starting_server(&self) -> Option<String> {
        let url = self
            .page_origin
            .clone()
            .or_else(|| self.storage.get(SERVER_URL_KEY))?;
        normalize_server_url(&url, LOOPBACK_PLAIN_TEXT).ok()
    }

    /// Whether the server is the page's, so there is none to choose.
    pub fn server_is_fixed(&self) -> bool {
        self.page_origin.is_some()
    }

    pub fn remember_server(&self, origin: &str) {
        self.storage.set(SERVER_URL_KEY, origin);
    }

    fn sessions(&self) -> Box<dyn SessionStore> {
        match &self.vault {
            Some(vault) => vault.store(SESSION_KEY),
            None => Box::new(StorageSessionStore::new(self.storage.clone(), SESSION_KEY)),
        }
    }

    /// Whether a session is kept for the account signed in last.
    pub fn has_session(&self) -> bool {
        self.sessions().load().is_some()
    }

    /// A client of the deployment at `origin`, as [`normalize_server_url`] wrote it, keeping its
    /// session and device credential here.
    pub fn client(&self, origin: String) -> Client {
        let url = url::Url::parse(&origin).expect("a normalized address parses");
        Client::new(ClientOptions {
            devices: Box::new(StorageDeviceCredentialStore::new(
                self.storage.clone(),
                &url,
            )),
            base_url: origin,
            loopback_plain_text: LOOPBACK_PLAIN_TEXT,
            transport: Rc::new(self.io.clone()),
            runtime: Rc::new(self.io.clone()),
            sessions: self.sessions(),
            clock: None,
            solver: self.io.solver(),
        })
        .expect("a normalized address is one the client takes")
    }
}
