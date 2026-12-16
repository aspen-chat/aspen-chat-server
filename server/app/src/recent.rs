//! Values worked out at most once per `FRESH_FOR` per key on each server: anything asked for
//! often whose answer may be a few seconds old, such as who is online. Requests that arrive while
//! a value is being worked out wait for that one answer.

use lru::LruCache;
use std::hash::Hash;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::OnceCell;

/// How long one value is reused before it is worked out again.
const FRESH_FOR: Duration = Duration::from_secs(10);
/// How many keys' values one server keeps.
const REMEMBERED: NonZeroUsize = NonZeroUsize::new(10_000).unwrap();

/// One key's value: when it was started, and the value once worked out.
type Entry<V> = (Instant, Arc<OnceCell<V>>);

/// Each key's latest value, shared by every request on this server.
pub struct Recent<K: Hash + Eq, V> {
    values: Mutex<LruCache<K, Entry<V>>>,
}

impl<K: Hash + Eq, V> Default for Recent<K, V> {
    fn default() -> Self {
        Self {
            values: Mutex::new(LruCache::new(REMEMBERED)),
        }
    }
}

impl<K: Hash + Eq, V: Clone> Recent<K, V> {
    /// The value for `key`: one started within `FRESH_FOR`, or else a new one from `work`. A
    /// value whose work fails is not kept, so the next request tries again.
    pub async fn get_or_work<F, Fut>(&self, key: K, work: F) -> crate::Result<V>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = crate::Result<V>>,
    {
        self.cell(key).get_or_try_init(work).await.cloned()
    }

    /// As [`get_or_work`](Self::get_or_work), for a value that may not exist yet: one `find`
    /// finds is kept, and `None` is not, so the next request looks again. A record not yet
    /// committed is then not taken for one that never will be.
    pub async fn get_or_find<F, Fut>(&self, key: K, find: F) -> crate::Result<Option<V>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = crate::Result<Option<V>>>,
    {
        /// Why a look-up kept nothing.
        enum Unkept {
            Absent,
            Failed(crate::Error),
        }
        let cell = self.cell(key);
        let found = cell
            .get_or_try_init(|| async {
                match find().await {
                    Ok(Some(value)) => Ok(value),
                    Ok(None) => Err(Unkept::Absent),
                    Err(e) => Err(Unkept::Failed(e)),
                }
            })
            .await;
        match found {
            Ok(value) => Ok(Some(value.clone())),
            Err(Unkept::Absent) => Ok(None),
            Err(Unkept::Failed(e)) => Err(e),
        }
    }

    /// The cell `key`'s value is kept in: one started within `FRESH_FOR`, or else a new one. A
    /// cell whose work failed is empty, and the next request to find it works again.
    fn cell(&self, key: K) -> Arc<OnceCell<V>> {
        let mut values = self.values.lock().unwrap_or_else(|e| e.into_inner());
        match values.get(&key) {
            Some((started, cell)) if started.elapsed() < FRESH_FOR => cell.clone(),
            _ => {
                let cell = Arc::new(OnceCell::new());
                values.put(key, (Instant::now(), cell.clone()));
                cell
            }
        }
    }

    /// A new value for `key` from `work`, whatever is kept: for one known to have changed. It
    /// replaces what was kept as it starts, so requests from then on wait for it.
    pub async fn renew<F, Fut>(&self, key: K, work: F) -> crate::Result<V>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = crate::Result<V>>,
    {
        let cell = Arc::new(OnceCell::new());
        self.values
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .put(key, (Instant::now(), cell.clone()));
        cell.get_or_try_init(work).await.cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A look-up that finds nothing is asked again at once, and one that finds is kept.
    #[tokio::test]
    async fn only_what_is_found_is_kept() {
        let recent: Recent<u8, &'static str> = Recent::default();
        let looked = AtomicUsize::new(0);
        let find = |found: Option<&'static str>| {
            looked.fetch_add(1, Ordering::Relaxed);
            async move { Ok(found) }
        };
        assert_eq!(recent.get_or_find(1, || find(None)).await.unwrap(), None);
        assert_eq!(
            recent.get_or_find(1, || find(Some("here"))).await.unwrap(),
            Some("here")
        );
        assert_eq!(
            recent.get_or_find(1, || find(Some("moved"))).await.unwrap(),
            Some("here")
        );
        assert_eq!(looked.load(Ordering::Relaxed), 2);
    }
}
