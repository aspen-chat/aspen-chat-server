//! What the app keeps between runs on this device: its saved sign-ins, encrypted by a key the
//! system's keyring holds (`sessions.enc`), and what is no secret (`storage.json`), both in the
//! app's own data directory. This build keeps its own directory and keyring entry, apart from the
//! Electron app's, so the two can be installed side by side.

use crate::Io;
use aspen_client_core::net::{Storage, VaultBackend, VaultRead};
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, AeadCore, KeyInit, OsRng};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use futures::future::LocalBoxFuture;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The keyring entry holding the key `sessions.enc` is encrypted with.
const KEYRING_SERVICE: &str = "com.aspen-chat.client.gpui";
const KEYRING_USER: &str = "sessions";

/// What `sessions.enc` starts with, before the nonce: the format and its version.
const MAGIC: &[u8; 4] = b"ASV1";
const NONCE_LEN: usize = 24;

/// What the app is called where the system names its directories.
pub const APP_NAME: &str = "Aspen GPUI";

/// The variable naming a profile directory of its own to run with, in place of the app's data
/// directory, as the Electron app's drivers give it one: its storage, saved sign-ins, and log.
pub const PROFILE_VARIABLE: &str = "ASPEN_DESKTOP_USER_DATA";

/// The app's data directory on this device, or the profile [`PROFILE_VARIABLE`] names, made if
/// it is not there.
#[cfg(not(target_os = "android"))]
pub fn data_dir() -> Result<PathBuf, String> {
    let dir = match std::env::var_os(PROFILE_VARIABLE) {
        Some(dir) => PathBuf::from(dir),
        None => directories::ProjectDirs::from("com", "aspen-chat", APP_NAME)
            .ok_or("this system names no home directory to keep the app's data in")?
            .data_dir()
            .to_owned(),
    };
    std::fs::create_dir_all(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    Ok(dir)
}

/// A [`Storage`] kept in `storage.json`, read once and written whole on each change, through a
/// file beside it so a crash leaves the old or the new, never half of either.
pub struct FileStorage {
    path: PathBuf,
    entries: RefCell<BTreeMap<String, String>>,
}

impl FileStorage {
    pub fn open(dir: &Path) -> FileStorage {
        let path = dir.join("storage.json");
        let entries = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                log::error!(
                    "{}: {error}; starting with nothing remembered",
                    path.display()
                );
                BTreeMap::new()
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => {
                log::error!(
                    "{}: {error}; starting with nothing remembered",
                    path.display()
                );
                BTreeMap::new()
            }
        };
        FileStorage {
            path,
            entries: RefCell::new(entries),
        }
    }

    fn keep(&self) {
        let json = serde_json::to_vec(&*self.entries.borrow()).expect("strings serialize");
        if let Err(error) = replace(&self.path, &json) {
            log::error!(
                "{}: {error}; this change lasts until the app closes",
                self.path.display()
            );
        }
    }
}

impl Storage for FileStorage {
    fn get(&self, key: &str) -> Option<String> {
        self.entries.borrow().get(key).cloned()
    }

    fn set(&self, key: &str, value: &str) {
        self.entries
            .borrow_mut()
            .insert(key.to_owned(), value.to_owned());
        self.keep();
    }

    fn remove(&self, key: &str) {
        if self.entries.borrow_mut().remove(key).is_some() {
            self.keep();
        }
    }
}

/// Writes `contents` to `path` through a file beside it, renamed over it once written, so a
/// crash leaves the old or the new.
pub fn replace(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let partial = path.with_extension("partial");
    std::fs::write(&partial, contents)?;
    std::fs::rename(&partial, path)
}

/// Where the key that encrypts the saved sign-ins is kept.
pub trait KeyHolder: Send + Sync {
    fn get(&self) -> Result<Option<Key>, KeyRefusal>;
    fn set(&self, key: &Key) -> Result<(), KeyRefusal>;
}

/// Why the key could not be read or kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRefusal {
    /// There is no keyring to keep it in.
    Unavailable,
    /// The keyring is there and would not give it up: left locked, or access refused.
    Refused,
}

/// The system's keyring: the Secret Service on Linux (KWallet or GNOME Keyring), the Keychain on
/// Apple's systems, the Credential Manager on Windows.
pub struct SystemKeyring {
    store: Option<Arc<keyring_core::CredentialStore>>,
}

impl SystemKeyring {
    pub fn new() -> SystemKeyring {
        let store = system_store()
            .map_err(|error| log::error!("no keyring: {error}"))
            .ok();
        SystemKeyring { store }
    }

    fn entry(&self) -> Result<keyring_core::Entry, KeyRefusal> {
        let store = self.store.as_ref().ok_or(KeyRefusal::Unavailable)?;
        keyring_core::Entry::new_in_store(store, KEYRING_SERVICE, KEYRING_USER).map_err(refusal)
    }
}

impl Default for SystemKeyring {
    fn default() -> Self {
        SystemKeyring::new()
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn system_store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    Ok(zbus_secret_service_keyring_store::Store::new()?)
}

#[cfg(target_os = "macos")]
fn system_store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    Ok(apple_native_keyring_store::keychain::Store::new()?)
}

#[cfg(target_os = "ios")]
fn system_store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    Ok(apple_native_keyring_store::protected::Store::new()?)
}

#[cfg(target_os = "windows")]
fn system_store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    Ok(windows_native_keyring_store::Store::new()?)
}

/// Android's: entries in the app's shared preferences, encrypted by a key the Android Keystore
/// holds. It reaches the app's context through `ndk-context`, which the activity's glue sets.
#[cfg(target_os = "android")]
fn system_store() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
    Ok(android_native_keyring_store::Store::new()?)
}

/// How a keyring's error reads as a refusal. A store that cannot be reached at all is
/// unavailable; one reached that will not answer refuses.
fn refusal(error: keyring_core::Error) -> KeyRefusal {
    match error {
        keyring_core::Error::NoStorageAccess(_) => KeyRefusal::Refused,
        keyring_core::Error::PlatformFailure(_)
        | keyring_core::Error::NoDefaultStore
        | keyring_core::Error::NotSupportedByStore(_) => KeyRefusal::Unavailable,
        keyring_core::Error::NoEntry
        | keyring_core::Error::BadEncoding(_)
        | keyring_core::Error::BadDataFormat(..)
        | keyring_core::Error::BadStoreFormat(_)
        | keyring_core::Error::TooLong(..)
        | keyring_core::Error::Invalid(..)
        | keyring_core::Error::Ambiguous(_) => KeyRefusal::Refused,
        // The enum is `non_exhaustive`. An error a later release adds refuses, which leaves the
        // saved sign-ins as they are rather than replacing them.
        _ => KeyRefusal::Refused,
    }
}

impl KeyHolder for SystemKeyring {
    fn get(&self) -> Result<Option<Key>, KeyRefusal> {
        match self.entry()?.get_password() {
            Ok(encoded) => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .map_err(|_| KeyRefusal::Refused)?;
                let key: [u8; 32] = bytes.try_into().map_err(|_| KeyRefusal::Refused)?;
                Ok(Some(key.into()))
            }
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(refusal(error)),
        }
    }

    fn set(&self, key: &Key) -> Result<(), KeyRefusal> {
        let encoded = base64::engine::general_purpose::STANDARD.encode(key);
        self.entry()?.set_password(&encoded).map_err(refusal)
    }
}

/// The saved sign-ins in `sessions.enc`, encrypted with XChaCha20-Poly1305 under a key the
/// [`KeyHolder`] keeps, made when they are first written. Nothing is ever written unencrypted:
/// without a key holder the vault is unavailable, and the app offers to go on without saving.
pub struct FileVault<K> {
    io: Io,
    path: PathBuf,
    keys: Arc<K>,
}

impl<K: KeyHolder + 'static> FileVault<K> {
    pub fn new(io: Io, dir: &Path, keys: K) -> FileVault<K> {
        FileVault {
            io,
            path: dir.join("sessions.enc"),
            keys: Arc::new(keys),
        }
    }
}

impl<K: KeyHolder + 'static> VaultBackend for FileVault<K> {
    fn read(&self) -> LocalBoxFuture<'static, VaultRead> {
        let (path, keys) = (self.path.clone(), self.keys.clone());
        let read = self.io.blocking(move || read(&path, &*keys));
        Box::pin(async move { read.await.unwrap_or(VaultRead::Unavailable) })
    }

    fn write(&self, contents: String) -> LocalBoxFuture<'static, bool> {
        let (path, keys) = (self.path.clone(), self.keys.clone());
        let written = self.io.blocking(move || write(&path, &*keys, &contents));
        Box::pin(async move {
            match written.await {
                Some(Ok(())) => true,
                Some(Err(error)) => {
                    log::error!("sessions: {error}");
                    false
                }
                None => false,
            }
        })
    }
}

fn read(path: &Path, keys: &dyn KeyHolder) -> VaultRead {
    let key = match keys.get() {
        Ok(key) => key,
        Err(KeyRefusal::Unavailable) => return VaultRead::Unavailable,
        Err(KeyRefusal::Refused) => return VaultRead::Unreadable,
    };
    let sealed = match std::fs::read(path) {
        Ok(sealed) => sealed,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return VaultRead::Ok(None),
        Err(error) => {
            log::error!("{}: {error}", path.display());
            return VaultRead::Unreadable;
        }
    };
    match key.and_then(|key| open(&key, &sealed)) {
        Some(contents) => VaultRead::Ok(Some(contents)),
        None => VaultRead::Unreadable,
    }
}

fn write(path: &Path, keys: &dyn KeyHolder, contents: &str) -> Result<(), String> {
    let key = match keys.get() {
        Ok(Some(key)) => key,
        Ok(None) => {
            let key = XChaCha20Poly1305::generate_key(&mut OsRng);
            keys.set(&key)
                .map_err(|refusal| format!("the keyring would not keep a key: {refusal:?}"))?;
            key
        }
        Err(refusal) => return Err(format!("the keyring would not give the key: {refusal:?}")),
    };
    replace(path, &seal(&key, contents)).map_err(|error| format!("{}: {error}", path.display()))
}

fn seal(key: &Key, contents: &str) -> Vec<u8> {
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    let sealed = XChaCha20Poly1305::new(key)
        .encrypt(&nonce, contents.as_bytes())
        .expect("encrypting in memory does not fail");
    [MAGIC.as_slice(), nonce.as_slice(), &sealed].concat()
}

/// The contents `sealed` holds, if it is this format sealed with `key`.
fn open(key: &Key, sealed: &[u8]) -> Option<String> {
    let rest = sealed.strip_prefix(MAGIC.as_slice())?;
    if rest.len() < NONCE_LEN {
        return None;
    }
    let (nonce, ciphertext) = rest.split_at(NONCE_LEN);
    let plain = XChaCha20Poly1305::new(key)
        .decrypt(XNonce::from_slice(nonce), ciphertext)
        .ok()?;
    String::from_utf8(plain).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A key holder in memory, or one standing for a keyring that is absent or refuses.
    struct Keys(Mutex<Result<Option<Key>, KeyRefusal>>);

    impl Keys {
        fn new() -> Keys {
            Keys(Mutex::new(Ok(None)))
        }
    }

    impl KeyHolder for Keys {
        fn get(&self) -> Result<Option<Key>, KeyRefusal> {
            *self.0.lock().unwrap()
        }

        fn set(&self, key: &Key) -> Result<(), KeyRefusal> {
            let mut held = self.0.lock().unwrap();
            held.as_ref().map_err(|refusal| *refusal)?;
            *held = Ok(Some(*key));
            Ok(())
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aspen-io-{name}-{}", fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn what_is_written_is_read_back_and_never_kept_in_the_clear() {
        let dir = scratch("vault");
        let keys = Keys::new();
        let path = dir.join("sessions.enc");
        assert_eq!(read(&path, &keys), VaultRead::Ok(None));
        write(&path, &keys, r#"{"aspen.session":"secret-token"}"#).unwrap();
        assert!(keys.get().unwrap().is_some(), "the first write makes a key");
        let sealed = std::fs::read(&path).unwrap();
        assert!(!sealed.windows(12).any(|window| window == b"secret-token"));
        assert_eq!(
            read(&path, &keys),
            VaultRead::Ok(Some(r#"{"aspen.session":"secret-token"}"#.into()))
        );
        write(&path, &keys, "{}").unwrap();
        assert_eq!(read(&path, &keys), VaultRead::Ok(Some("{}".into())));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sign_ins_the_key_does_not_open_are_unreadable_and_left_as_they_are() {
        let dir = scratch("vault");
        let path = dir.join("sessions.enc");
        write(&path, &Keys::new(), "{}").unwrap();
        let sealed = std::fs::read(&path).unwrap();
        let lost = Keys::new();
        assert_eq!(read(&path, &lost), VaultRead::Unreadable, "the key is gone");
        let other = Keys(Mutex::new(Ok(Some(XChaCha20Poly1305::generate_key(
            &mut OsRng,
        )))));
        assert_eq!(read(&path, &other), VaultRead::Unreadable, "another key");
        std::fs::write(&path, b"ASV1short").unwrap();
        assert_eq!(read(&path, &other), VaultRead::Unreadable, "cut short");
        std::fs::write(&path, &sealed).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_keyring_absent_or_refusing_keeps_nothing() {
        let dir = scratch("vault");
        let path = dir.join("sessions.enc");
        for (refusal, read_as) in [
            (KeyRefusal::Unavailable, VaultRead::Unavailable),
            (KeyRefusal::Refused, VaultRead::Unreadable),
        ] {
            let keys = Keys(Mutex::new(Err(refusal)));
            assert_eq!(read(&path, &keys), read_as);
            assert!(write(&path, &keys, "{}").is_err());
            assert!(!path.exists(), "nothing is written without a key");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn storage_is_read_back_by_the_next_run() {
        let dir = scratch("storage");
        let storage = FileStorage::open(&dir);
        storage.set("aspen.serverUrl", "https://chat.example.org");
        storage.set("aspen.device.chat.example.org", "credential");
        storage.remove("aspen.device.chat.example.org");
        let next = FileStorage::open(&dir);
        assert_eq!(
            next.get("aspen.serverUrl").as_deref(),
            Some("https://chat.example.org")
        );
        assert_eq!(next.get("aspen.device.chat.example.org"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
