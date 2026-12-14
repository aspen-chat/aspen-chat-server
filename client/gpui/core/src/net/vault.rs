use super::session::{Session, SessionStore};
use futures::future::LocalBoxFuture;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// The key a session is kept under when no other is given. The TypeScript client's
/// `SESSION_KEY`.
pub const SESSION_KEY: &str = "aspen.session";

/// What reading a vault's contents answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultRead {
    /// The contents, `None` when none are kept.
    Ok(Option<String>),
    /// This device has no system store to encrypt with.
    Unavailable,
    /// Contents are kept that the system's key does not open, or the system refused to open
    /// them (a keyring left locked).
    Unreadable,
}

/// A platform's encrypted place for a vault's contents, one text replaced whole.
pub trait VaultBackend {
    fn read(&self) -> LocalBoxFuture<'static, VaultRead>;
    /// Whether `contents` were kept.
    fn write(&self, contents: String) -> LocalBoxFuture<'static, bool>;
}

/// Runs a future to completion on the app's executor, detached.
pub type Spawn = Rc<dyn Fn(LocalBoxFuture<'static, ()>)>;

/// What opening a vault answered.
pub enum VaultOpening {
    Open(SessionVault),
    Unavailable,
    Unreadable,
}

/// Every session of an app, held in memory and kept encrypted by the system. A client reads its
/// session as it is made, so the vault is opened once before any client is, and each change is
/// written behind, in order, the latest replacing any not yet begun. A write that fails leaves
/// the session in memory for this run and is logged; the next change tries again. The
/// TypeScript client's `SessionVault`, which keeps the same contents: a JSON object of sessions
/// by key.
#[derive(Clone)]
pub struct SessionVault(Rc<Inner>);

struct Inner {
    sessions: RefCell<BTreeMap<String, Session>>,
    /// `None` for a vault that keeps nothing past this run.
    backend: Option<(Rc<dyn VaultBackend>, Spawn)>,
    writes: RefCell<Writes>,
}

#[derive(Default)]
struct Writes {
    /// A change not yet begun writing.
    dirty: bool,
    /// A write is under way; it writes again when it ends if `dirty`.
    writing: bool,
    last_failed: bool,
    /// Wakers of [`SessionVault::settled`].
    settled: Vec<futures::channel::oneshot::Sender<()>>,
}

impl SessionVault {
    /// Opens what `backend` keeps, writing changes through `spawn`.
    pub async fn open(backend: Rc<dyn VaultBackend>, spawn: Spawn) -> VaultOpening {
        match backend.read().await {
            VaultRead::Ok(contents) => {
                let vault = SessionVault::new(Some((backend, spawn)));
                if let Some(contents) = contents {
                    *vault.0.sessions.borrow_mut() = restore(&contents);
                }
                VaultOpening::Open(vault)
            }
            VaultRead::Unavailable => VaultOpening::Unavailable,
            VaultRead::Unreadable => VaultOpening::Unreadable,
        }
    }

    /// A vault that replaces whatever `backend` keeps with nothing, for starting over.
    pub async fn emptied(backend: Rc<dyn VaultBackend>, spawn: Spawn) -> SessionVault {
        let vault = SessionVault::new(Some((backend, spawn)));
        vault.persist();
        vault.settled().await;
        vault
    }

    /// A vault that keeps nothing past this run.
    pub fn in_memory() -> SessionVault {
        SessionVault::new(None)
    }

    fn new(backend: Option<(Rc<dyn VaultBackend>, Spawn)>) -> SessionVault {
        SessionVault(Rc::new(Inner {
            sessions: RefCell::default(),
            backend,
            writes: RefCell::default(),
        }))
    }

    /// The store of one session, under the key web storage would keep it by.
    pub fn store(&self, key: &str) -> Box<dyn SessionStore> {
        Box::new(VaultStore {
            vault: self.clone(),
            key: key.to_owned(),
        })
    }

    /// Whether the last write failed, so what is held lasts only until the app closes.
    pub fn last_write_failed(&self) -> bool {
        self.0.writes.borrow().last_failed
    }

    /// Resolves once every change so far has been written or has failed to be.
    pub async fn settled(&self) {
        let waiting = {
            let mut writes = self.0.writes.borrow_mut();
            if !writes.writing {
                return;
            }
            let (sender, receiver) = futures::channel::oneshot::channel();
            writes.settled.push(sender);
            receiver
        };
        let _ = waiting.await;
    }

    fn persist(&self) {
        let Some((_, spawn)) = &self.0.backend else {
            return;
        };
        let start = {
            let mut writes = self.0.writes.borrow_mut();
            writes.dirty = true;
            !std::mem::replace(&mut writes.writing, true)
        };
        if start {
            let vault = self.clone();
            spawn(Box::pin(async move { vault.drain().await }));
        }
    }

    async fn drain(self) {
        let backend = self
            .0
            .backend
            .as_ref()
            .expect("only a kept vault writes")
            .0
            .clone();
        loop {
            let contents = {
                let mut writes = self.0.writes.borrow_mut();
                if !writes.dirty {
                    writes.writing = false;
                    for waiter in writes.settled.drain(..) {
                        let _ = waiter.send(());
                    }
                    return;
                }
                writes.dirty = false;
                serde_json::to_string(&*self.0.sessions.borrow()).expect("sessions serialize")
            };
            let kept = backend.write(contents).await;
            self.0.writes.borrow_mut().last_failed = !kept;
            if !kept {
                log::error!("sessions: not kept; they last until the app closes");
            }
        }
    }
}

/// The sessions in `contents`, leaving out any entry that is not one.
fn restore(contents: &str) -> BTreeMap<String, Session> {
    let Ok(serde_json::Value::Object(entries)) = serde_json::from_str(contents) else {
        log::error!("sessions: what the vault keeps is not an object of sessions");
        return BTreeMap::new();
    };
    entries
        .into_iter()
        .filter_map(|(key, value)| Some((key, serde_json::from_value(value).ok()?)))
        .collect()
}

struct VaultStore {
    vault: SessionVault,
    key: String,
}

impl SessionStore for VaultStore {
    fn load(&self) -> Option<Session> {
        self.vault.0.sessions.borrow().get(&self.key).cloned()
    }

    fn save(&self, session: &Session) {
        self.vault
            .0
            .sessions
            .borrow_mut()
            .insert(self.key.clone(), session.clone());
        self.vault.persist();
    }

    fn clear(&self) {
        let removed = self
            .vault
            .0
            .sessions
            .borrow_mut()
            .remove(&self.key)
            .is_some();
        if removed {
            self.vault.persist();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::channel::oneshot;
    use futures::executor::LocalPool;
    use futures::task::LocalSpawnExt;

    fn session(token: &str) -> Session {
        serde_json::from_value(serde_json::json!({
            "userId": "0190f0a0-0000-7000-8000-000000000001",
            "refreshToken": "r",
            "sessionToken": token,
            "sessionTokenExpires": "2030-01-01T00:00:00Z",
        }))
        .unwrap()
    }

    /// A backend whose writes finish only when the test lets them.
    #[derive(Default)]
    struct Held {
        read: RefCell<Option<VaultRead>>,
        written: RefCell<Vec<String>>,
        pending: RefCell<Vec<oneshot::Sender<bool>>>,
    }

    impl VaultBackend for Rc<Held> {
        fn read(&self) -> LocalBoxFuture<'static, VaultRead> {
            let read = self.read.borrow().clone().unwrap_or(VaultRead::Ok(None));
            Box::pin(async move { read })
        }

        fn write(&self, contents: String) -> LocalBoxFuture<'static, bool> {
            self.written.borrow_mut().push(contents);
            let (sender, receiver) = oneshot::channel();
            self.pending.borrow_mut().push(sender);
            Box::pin(async move { receiver.await.unwrap_or(false) })
        }
    }

    impl Held {
        fn finish(&self, kept: bool) {
            for sender in self.pending.borrow_mut().drain(..) {
                sender.send(kept).unwrap();
            }
        }
    }

    fn opened(pool: &mut LocalPool, held: &Rc<Held>) -> VaultOpening {
        let spawner = pool.spawner();
        let spawn: Spawn = Rc::new(move |future| spawner.spawn_local(future).unwrap());
        pool.run_until(SessionVault::open(Rc::new(held.clone()), spawn))
    }

    fn open(pool: &mut LocalPool, held: &Rc<Held>) -> SessionVault {
        match opened(pool, held) {
            VaultOpening::Open(vault) => vault,
            _ => panic!("the vault opens"),
        }
    }

    #[test]
    fn changes_made_while_one_is_written_are_written_once_after_it_in_their_latest_form() {
        let mut pool = LocalPool::new();
        let held = Rc::new(Held::default());
        let vault = open(&mut pool, &held);
        let store = vault.store(SESSION_KEY);
        store.save(&session("a"));
        pool.run_until_stalled();
        store.save(&session("b"));
        store.save(&session("c"));
        pool.run_until_stalled();
        assert_eq!(
            held.written.borrow().len(),
            1,
            "the second waits for the first"
        );
        held.finish(true);
        pool.run_until_stalled();
        assert_eq!(held.written.borrow().len(), 2);
        assert!(held.written.borrow()[1].contains("\"sessionToken\":\"c\""));
        held.finish(true);
        pool.run_until(vault.settled());
        assert!(!vault.last_write_failed());
    }

    #[test]
    fn what_was_written_is_what_the_next_run_reads() {
        let mut pool = LocalPool::new();
        let held = Rc::new(Held::default());
        let vault = open(&mut pool, &held);
        vault.store(SESSION_KEY).save(&session("a"));
        vault.store("aspen.session.other").save(&session("b"));
        pool.run_until_stalled();
        held.finish(true);
        pool.run_until_stalled();
        held.finish(true);
        pool.run_until(vault.settled());

        let contents = held.written.borrow().last().cloned();
        let next = Rc::new(Held::default());
        *next.read.borrow_mut() = Some(VaultRead::Ok(contents));
        let reopened = open(&mut pool, &next);
        assert_eq!(reopened.store(SESSION_KEY).load(), Some(session("a")));
        assert_eq!(
            reopened.store("aspen.session.other").load(),
            Some(session("b"))
        );
        assert_eq!(reopened.store("aspen.session.none").load(), None);
    }

    #[test]
    fn an_entry_that_is_not_a_session_is_left_out_and_the_rest_kept() {
        let mut pool = LocalPool::new();
        let held = Rc::new(Held::default());
        let kept = serde_json::to_string(&session("a")).unwrap();
        *held.read.borrow_mut() = Some(VaultRead::Ok(Some(format!(
            r#"{{"aspen.session":{kept},"x":{{"userId":"u"}}}}"#
        ))));
        let vault = open(&mut pool, &held);
        assert_eq!(vault.store(SESSION_KEY).load(), Some(session("a")));
        assert_eq!(vault.store("x").load(), None);
    }

    #[test]
    fn a_failed_write_is_reported_and_the_session_stays_for_this_run() {
        let mut pool = LocalPool::new();
        let held = Rc::new(Held::default());
        let vault = open(&mut pool, &held);
        vault.store(SESSION_KEY).save(&session("a"));
        pool.run_until_stalled();
        held.finish(false);
        pool.run_until(vault.settled());
        assert!(vault.last_write_failed());
        assert_eq!(vault.store(SESSION_KEY).load(), Some(session("a")));
    }

    #[test]
    fn clearing_what_is_not_held_writes_nothing() {
        let mut pool = LocalPool::new();
        let held = Rc::new(Held::default());
        let vault = open(&mut pool, &held);
        vault.store(SESSION_KEY).clear();
        pool.run_until_stalled();
        assert!(held.written.borrow().is_empty());
    }

    #[test]
    fn a_store_the_system_cannot_open_is_not_opened() {
        let mut pool = LocalPool::new();
        for read in [VaultRead::Unavailable, VaultRead::Unreadable] {
            let held = Rc::new(Held::default());
            *held.read.borrow_mut() = Some(read.clone());
            let opening = opened(&mut pool, &held);
            assert!(match read {
                VaultRead::Unavailable => matches!(opening, VaultOpening::Unavailable),
                _ => matches!(opening, VaultOpening::Unreadable),
            });
        }
    }

    #[test]
    fn a_vault_kept_in_memory_writes_nowhere() {
        let vault = SessionVault::in_memory();
        vault.store(SESSION_KEY).save(&session("a"));
        assert_eq!(vault.store(SESSION_KEY).load(), Some(session("a")));
        futures::executor::block_on(vault.settled());
    }
}
