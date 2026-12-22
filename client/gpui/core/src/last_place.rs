//! The place the account in front last showed, kept in the install's storage so that a native
//! app opens there when it starts again; the web build's page address does this in a browser. One
//! place is kept, the front account's, as a native app opens on the account last in front.

use crate::net::Storage;
use serde::{Deserialize, Serialize};

/// Where the place is kept.
pub const LAST_PLACE_KEY: &str = "aspen.lastPlace";

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct LastPlace {
    /// The install's own id of the account that showed it.
    account: String,
    /// Its page address, as `route::page_path` writes it.
    path: String,
}

fn read(storage: &dyn Storage) -> Option<LastPlace> {
    let kept = storage.get(LAST_PLACE_KEY)?;
    match serde_json::from_str(&kept) {
        Ok(place) => Some(place),
        Err(error) => {
            log::warn!("{LAST_PLACE_KEY} is not a place: {error}; opening without it");
            None
        }
    }
}

/// Keeps `path` as where `account` was last, written only when it differs from what is kept.
pub fn keep_last_place(storage: &dyn Storage, account: &str, path: &str) {
    let place = LastPlace {
        account: account.to_owned(),
        path: path.to_owned(),
    };
    if read(storage).as_ref() == Some(&place) {
        return;
    }
    storage.set(
        LAST_PLACE_KEY,
        &serde_json::to_string(&place).expect("a place serializes"),
    );
}

/// The page address `account` was last at; `None` when another account's place is kept, or
/// none.
pub fn last_place(storage: &dyn Storage, account: &str) -> Option<String> {
    read(storage)
        .filter(|place| place.account == account)
        .map(|place| place.path)
}

/// Forgets the place kept when it is `account`'s, as it signs out, or is not a place.
pub fn forget_last_place(storage: &dyn Storage, account: &str) {
    if read(storage).is_none_or(|place| place.account == account) {
        storage.remove(LAST_PLACE_KEY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::MemoryStorage;

    const CHANNEL: &str = "/communities/01900000-0000-7000-8000-000000000001/channels/01900000-0000-7000-8000-000000000002";

    #[test]
    fn a_place_kept_is_the_accounts_alone() {
        let storage = MemoryStorage::default();
        assert_eq!(last_place(&storage, "primary"), None);
        keep_last_place(&storage, "primary", CHANNEL);
        assert_eq!(last_place(&storage, "primary").as_deref(), Some(CHANNEL));
        assert_eq!(last_place(&storage, "a1"), None);
        keep_last_place(&storage, "a1", "/dms");
        assert_eq!(last_place(&storage, "primary"), None);
        assert_eq!(last_place(&storage, "a1").as_deref(), Some("/dms"));
    }

    #[test]
    fn signing_out_forgets_the_accounts_place_and_leaves_anothers() {
        let storage = MemoryStorage::default();
        keep_last_place(&storage, "primary", CHANNEL);
        forget_last_place(&storage, "a1");
        assert_eq!(last_place(&storage, "primary").as_deref(), Some(CHANNEL));
        forget_last_place(&storage, "primary");
        assert_eq!(storage.get(LAST_PLACE_KEY), None);
    }

    #[test]
    fn what_is_not_a_place_opens_at_none_and_goes_at_a_sign_out() {
        let storage = MemoryStorage::default();
        storage.set(LAST_PLACE_KEY, "{\"path\": 3}");
        assert_eq!(last_place(&storage, "primary"), None);
        forget_last_place(&storage, "a1");
        assert_eq!(storage.get(LAST_PLACE_KEY), None);
    }
}
