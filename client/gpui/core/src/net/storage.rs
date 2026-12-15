use super::clock::ClockOffsetStore;
use super::device::DeviceCredentialStore;
use super::session::{Session, SessionStore};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// What an install keeps that is no secret, by key, as web storage keeps it for the TypeScript
/// client and under the same keys: the server last signed in to, device credentials, the list of
/// accounts. A failure to keep something is logged by the store and costs only the remembering.
pub trait Storage {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&self, key: &str, value: &str);
    fn remove(&self, key: &str);
}

/// A [`Storage`] that keeps nothing past this run.
#[derive(Default)]
pub struct MemoryStorage(RefCell<BTreeMap<String, String>>);

impl Storage for MemoryStorage {
    fn get(&self, key: &str) -> Option<String> {
        self.0.borrow().get(key).cloned()
    }

    fn set(&self, key: &str, value: &str) {
        self.0.borrow_mut().insert(key.to_owned(), value.to_owned());
    }

    fn remove(&self, key: &str) {
        self.0.borrow_mut().remove(key);
    }
}

/// The key the server an install last signed in to is remembered under. The TypeScript client's
/// `SERVER_URL_KEY`.
pub const SERVER_URL_KEY: &str = "aspen.serverUrl";

/// An account's device credential for one deployment, in a [`Storage`], under the key the
/// TypeScript client keeps it by ([`crate::accounts::device_key`]).
pub struct StorageDeviceCredentialStore {
    storage: Rc<dyn Storage>,
    key: String,
}

impl StorageDeviceCredentialStore {
    /// The first account's credential for the deployment at `base_url`.
    pub fn new(storage: Rc<dyn Storage>, base_url: &url::Url) -> Self {
        Self::of(storage, base_url, crate::accounts::PRIMARY_ACCOUNT)
    }

    /// The credential of the account this install knows as `account` for the deployment at
    /// `base_url`.
    pub fn of(storage: Rc<dyn Storage>, base_url: &url::Url, account: &str) -> Self {
        StorageDeviceCredentialStore {
            storage,
            key: crate::accounts::device_key(&host(base_url), account),
        }
    }

    /// Forgets an added account's credential once it is no longer held; the first account's is
    /// the device's own for that deployment and is kept (`forgetDeviceCredential`).
    pub fn forget(storage: &dyn Storage, base_url: &url::Url, account: &str) {
        if account != crate::accounts::PRIMARY_ACCOUNT {
            storage.remove(&crate::accounts::device_key(&host(base_url), account));
        }
    }
}

/// A deployment's host as the TypeScript client keys what it keeps per deployment by: `URL.host`,
/// the host and any port that is not the scheme's own.
fn host(base_url: &url::Url) -> String {
    match base_url.port() {
        Some(port) => format!("{}:{port}", base_url.host_str().unwrap_or_default()),
        None => base_url.host_str().unwrap_or_default().to_owned(),
    }
}

/// The clock offset of the deployment at `host`, in a [`Storage`], as a JSON number under the
/// key the TypeScript client's `clockStore` keeps it by, so no deployment's clock is judged by
/// another's offset. What is kept that is not a finite number reads as none.
pub struct StorageClockOffsetStore {
    storage: Rc<dyn Storage>,
    key: String,
}

impl StorageClockOffsetStore {
    pub fn new(storage: Rc<dyn Storage>, base_url: &url::Url) -> Self {
        StorageClockOffsetStore {
            storage,
            key: format!("aspen.clock.{}", host(base_url)),
        }
    }
}

impl ClockOffsetStore for StorageClockOffsetStore {
    fn load(&self) -> Option<i64> {
        let kept: f64 = serde_json::from_str(&self.storage.get(&self.key)?).ok()?;
        // Within `CLOCK_OFFSET_MAX_MS` it is an `i64` exactly; further, `ServerClock` refuses it.
        kept.is_finite().then(|| kept.round() as i64)
    }

    fn save(&self, offset_ms: i64) {
        self.storage.set(&self.key, &offset_ms.to_string());
    }
}

impl DeviceCredentialStore for StorageDeviceCredentialStore {
    fn load(&self) -> Option<String> {
        self.storage.get(&self.key)
    }

    fn save(&self, credential: &str) {
        self.storage.set(&self.key, credential);
    }
}

/// A session kept in a [`Storage`] as JSON under `key`, where nothing encrypts it: a browser
/// tab's, which has no key of the system's. The TypeScript client's `WebStorageSessionStore`, so
/// either reads what the other kept on the same origin. What is kept that is not a session reads
/// as none.
pub struct StorageSessionStore {
    storage: Rc<dyn Storage>,
    key: String,
}

impl StorageSessionStore {
    pub fn new(storage: Rc<dyn Storage>, key: &str) -> Self {
        StorageSessionStore {
            storage,
            key: key.to_owned(),
        }
    }
}

impl SessionStore for StorageSessionStore {
    fn load(&self) -> Option<Session> {
        serde_json::from_str(&self.storage.get(&self.key)?).ok()
    }

    fn save(&self, session: &Session) {
        let json = serde_json::to_string(session).expect("a session serializes");
        self.storage.set(&self.key, &json);
    }

    fn clear(&self) {
        self.storage.remove(&self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_round_trips_and_what_is_not_one_reads_as_none() {
        let storage: Rc<dyn Storage> = Rc::new(MemoryStorage::default());
        let store = StorageSessionStore::new(storage.clone(), "aspen.session");
        assert_eq!(store.load(), None);
        let session: Session = serde_json::from_value(serde_json::json!({
            "userId": "0190f0a0-0000-7000-8000-000000000001",
            "refreshToken": "r",
            "sessionToken": "s",
            "sessionTokenExpires": "2030-01-01T00:00:00Z",
        }))
        .unwrap();
        store.save(&session);
        assert_eq!(store.load(), Some(session));
        storage.set("aspen.session", "{not json");
        assert_eq!(store.load(), None);
        storage.set("aspen.session", r#"{"userId":"u"}"#);
        assert_eq!(store.load(), None);
        store.clear();
        assert_eq!(storage.get("aspen.session"), None);
    }

    #[test]
    fn a_clock_offset_is_kept_by_host_as_a_json_number_and_what_is_not_one_reads_as_none() {
        let storage: Rc<dyn Storage> = Rc::new(MemoryStorage::default());
        let url: url::Url = "http://127.0.0.1:18640/".parse().unwrap();
        let store = StorageClockOffsetStore::new(storage.clone(), &url);
        assert_eq!(store.load(), None);
        store.save(-90_000);
        assert_eq!(
            storage.get("aspen.clock.127.0.0.1:18640").as_deref(),
            Some("-90000")
        );
        assert_eq!(store.load(), Some(-90_000));
        // The TypeScript client writes `JSON.stringify` of a number, which may carry a fraction.
        storage.set("aspen.clock.127.0.0.1:18640", "1500.4");
        assert_eq!(store.load(), Some(1500));
        for unreadable in ["\"1500\"", "null", "{not json", "1e400"] {
            storage.set("aspen.clock.127.0.0.1:18640", unreadable);
            assert_eq!(store.load(), None, "{unreadable}");
        }
        let other =
            StorageClockOffsetStore::new(storage, &"https://chat.example.org/".parse().unwrap());
        assert_eq!(other.load(), None);
    }

    #[test]
    fn a_device_credential_is_kept_by_host_and_port_as_the_typescript_client_keeps_it() {
        let storage: Rc<dyn Storage> = Rc::new(MemoryStorage::default());
        for (url, key) in [
            ("https://chat.example.org/", "aspen.device.chat.example.org"),
            (
                "https://chat.example.org:443/",
                "aspen.device.chat.example.org",
            ),
            ("http://127.0.0.1:18640/", "aspen.device.127.0.0.1:18640"),
            ("http://[::1]:8000/", "aspen.device.[::1]:8000"),
        ] {
            let store = StorageDeviceCredentialStore::new(storage.clone(), &url.parse().unwrap());
            store.save("credential");
            assert_eq!(storage.get(key).as_deref(), Some("credential"), "{url}");
        }
    }

    #[test]
    fn an_added_accounts_credential_is_forgotten_and_the_first_accounts_kept() {
        let storage: Rc<dyn Storage> = Rc::new(MemoryStorage::default());
        let url: url::Url = "https://chat.example.org/".parse().unwrap();
        for account in [crate::accounts::PRIMARY_ACCOUNT, "added"] {
            StorageDeviceCredentialStore::of(storage.clone(), &url, account).save("credential");
        }
        for account in [crate::accounts::PRIMARY_ACCOUNT, "added"] {
            StorageDeviceCredentialStore::forget(&*storage, &url, account);
        }
        assert_eq!(
            storage.get("aspen.device.chat.example.org").as_deref(),
            Some("credential")
        );
        assert_eq!(storage.get("aspen.device.chat.example.org.added"), None);
    }
}
