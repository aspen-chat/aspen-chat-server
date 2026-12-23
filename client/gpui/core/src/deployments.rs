//! The other deployments a user signs in to from their home (`Deployments`,
//! `packages/protocol/src/deployments.ts`): the home keeps the list, so each of their devices
//! signs in to the same ones. A session abroad comes from an assertion the home signs for that
//! deployment; when one ends (it expired, or the deployment revoked it), another is fetched the
//! same way, at most once every [`REACQUIRE_INTERVAL_MS`].

use crate::net::{Client, Error, Runtime, Spawn, Subscription};
use crate::protocol;
use aspen_client_api::ProblemCode;
use aspen_wire::federation::ASSERTION_ONLY_WHILE_USED;
use futures::FutureExt;
use indexmap::IndexMap;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// How soon after one a lost session abroad may be replaced again, so a refusal cannot loop.
pub const REACQUIRE_INTERVAL_MS: i64 = 30_000;

/// How recently the home's ways to sign in may have been read for its protocol to say whether it
/// supports [`ASSERTION_ONLY_WHILE_USED`]. An answer gone stale either way is harmless: a home
/// upgraded since is asked without it, as before, and one downgraded since ignores it, so this
/// only spares a read per deployment signed in to.
const HOME_PROTOCOL_AGE: Duration = Duration::from_secs(600);

/// The API origin of the deployment named `domain`: its domain is how the home names it, with
/// `:port` when not 443, and every deployment is reached over HTTPS.
pub fn deployment_url(domain: &str) -> String {
    format!("https://{domain}")
}

/// Where signing in at another deployment stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeploymentStatus {
    Connecting,
    Ready,
    Failed,
    /// It speaks no version of the Aspen protocol this client does (`spec/federation.md`), so
    /// it is not signed in to.
    Incompatible,
}

/// Why signing in at another deployment failed.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// The home or the deployment refused, or could not be reached.
    Refused(Error),
    /// Its session ended again within [`REACQUIRE_INTERVAL_MS`] of the last made, so no other is
    /// asked for until the user tries again.
    SignedOut,
}

/// Why [`Deployments::join`] did not sign in.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    Incompatible,
    Refused(Error),
    /// The deployment was left, or every deployment let go of, while signing in there; or the
    /// home answered that the user no longer uses it (`deploymentLeft`).
    Left,
}

/// Whether signing in at a deployment begins the user's use of it or carries on one the home
/// lists, which decides whether the home may list it anew.
enum Use {
    /// The user asked to use it from this device ([`Deployments::join`]): the home lists it.
    Begin { invite_code: Option<String> },
    /// The home lists it already (at start, following another device, or replacing a lost
    /// session): the home is asked to assert only while it still does, so a leave made meanwhile,
    /// on any device, is never undone by listing it again.
    Continue,
}

/// What a deployment's sync is to [`Deployments`], which starts it once signed in there and
/// stops it for good when the deployment is left or its session ends.
pub trait DeploymentSync: Clone + 'static {
    fn start(&self);
    fn stop(&self);
}

impl DeploymentSync for crate::sync::Sync {
    fn start(&self) {
        crate::sync::Sync::start(self);
    }

    fn stop(&self) {
        crate::sync::Sync::stop(self);
    }
}

/// Another deployment the user signs in to from their home, as it stood when read.
#[derive(Clone)]
pub struct ForeignDeployment<S> {
    /// Its domain, with `:port` when not 443: how the home names it, and where its API is.
    pub domain: String,
    pub status: DeploymentStatus,
    /// Why signing in there failed; `None` unless `status` is `Failed`.
    pub failure: Option<Failure>,
    pub client: Client,
    /// `None` until signed in there.
    pub sync: Option<S>,
}

/// What [`Deployments`] is made from.
pub struct DeploymentsOptions<S> {
    /// The client of the user's home deployment, signed in.
    pub home: Client,
    /// Makes the client for another deployment, with a session store of that deployment's own.
    pub client: Box<dyn Fn(&str) -> Client>,
    /// Makes the sync for another deployment's client.
    pub sync: Box<dyn Fn(&Client) -> S>,
    /// Told of each sync `sync` made once it is stopped for good: its deployment was left, its
    /// session there ended, or every deployment was let go of. A sync is never started again.
    pub sync_stopped: Box<dyn Fn(&S)>,
    pub runtime: Rc<dyn Runtime>,
    pub spawn: Spawn,
}

struct Entry<S> {
    /// Tells this entry from one made for the same domain after it was closed.
    id: u64,
    status: DeploymentStatus,
    failure: Option<Failure>,
    client: Client,
    sync: Option<S>,
    /// Set while the deployment is being left, so a session ending then is not replaced.
    leaving: bool,
    last_acquired_at: Option<i64>,
    _session: Option<Subscription>,
}

/// Told whenever any deployment's status changes, or one is added or let go of.
type Listener = Rc<dyn Fn()>;

struct Inner<S> {
    options: DeploymentsOptions<S>,
    /// In the order they were opened.
    entries: RefCell<IndexMap<String, Entry<S>>>,
    next_entry: Cell<u64>,
    listeners: RefCell<Vec<(u64, Listener)>>,
    next_listener: Cell<u64>,
    /// Increments on every start and stop, so a stale async step can notice and bail.
    generation: Cell<u64>,
}

/// The user's other deployments; see the module's documentation. Cloning gives another handle
/// to the same deployments.
pub struct Deployments<S>(Rc<Inner<S>>);

impl<S> Clone for Deployments<S> {
    fn clone(&self) -> Self {
        Deployments(Rc::clone(&self.0))
    }
}

/// Stops a listener of [`Deployments`] being told when dropped.
#[must_use = "the listener is unregistered when this is dropped"]
pub struct DeploymentsSubscription<S> {
    inner: Weak<Inner<S>>,
    id: u64,
}

impl<S> Drop for DeploymentsSubscription<S> {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.upgrade() {
            inner
                .listeners
                .borrow_mut()
                .retain(|(id, _)| *id != self.id);
        }
    }
}

impl<S: DeploymentSync> Deployments<S> {
    pub fn new(options: DeploymentsOptions<S>) -> Deployments<S> {
        Deployments(Rc::new(Inner {
            options,
            entries: RefCell::default(),
            next_entry: Cell::new(0),
            listeners: RefCell::default(),
            next_listener: Cell::new(0),
            generation: Cell::new(0),
        }))
    }

    pub fn home(&self) -> &Client {
        &self.0.options.home
    }

    /// Every other deployment, in the order they were opened.
    pub fn list(&self) -> Vec<ForeignDeployment<S>> {
        self.0
            .entries
            .borrow()
            .iter()
            .map(|(domain, entry)| view(domain, entry))
            .collect()
    }

    pub fn get(&self, domain: &str) -> Option<ForeignDeployment<S>> {
        self.0
            .entries
            .borrow()
            .get(domain)
            .map(|entry| view(domain, entry))
    }

    /// Calls `listener` after each change to the list or to a deployment's status, until the
    /// subscription drops.
    pub fn subscribe(&self, listener: Rc<dyn Fn()>) -> DeploymentsSubscription<S> {
        let id = self.0.next_listener.get();
        self.0.next_listener.set(id + 1);
        self.0.listeners.borrow_mut().push((id, listener));
        DeploymentsSubscription {
            inner: Rc::downgrade(&self.0),
            id,
        }
    }

    /// Signs in to every deployment the home lists. A home it cannot read lists none.
    pub async fn start(&self) {
        let generation = self.0.generation.get() + 1;
        self.0.generation.set(generation);
        let listed = match self.0.options.home.foreign_deployments().await {
            Ok(listed) => listed,
            Err(error) => {
                log::warn!("reading the deployments signed in to from home failed: {error}");
                return;
            }
        };
        if generation != self.0.generation.get() {
            return;
        }
        let opening = listed
            .into_iter()
            .map(|listed| self.open(listed.domain, Use::Continue, generation));
        futures::future::join_all(opening).await;
    }

    /// Signs in at `domain` for the first time from this device, or answers it when already
    /// signed in there.
    pub async fn join(
        &self,
        domain: &str,
        invite_code: Option<String>,
    ) -> Result<ForeignDeployment<S>, Refusal> {
        if let Some(known) = self.get(domain)
            && known.status == DeploymentStatus::Ready
        {
            return Ok(known);
        }
        self.open(
            domain.to_owned(),
            Use::Begin { invite_code },
            self.0.generation.get(),
        )
        .await
    }

    /// Stops using `domain`: signs out there and asks the home to forget it, so the user's other
    /// devices stop too.
    pub async fn leave(&self, domain: &str) -> Result<(), Error> {
        if let Some(client) = self.close(domain) {
            client.logout().await;
        }
        self.0.options.home.forget_foreign_deployment(domain).await
    }

    /// Follows the home's word (`foreignDeploymentsChanged`) that the user now signs in to
    /// `domain` from another device, or stopped: signs in there as at start, or signs out there
    /// and drops its session and store, as [`Deployments::leave`] does but for the home's list,
    /// which already changed. A deployment this device is signing in to, or already uses, is
    /// left as it is.
    pub fn follow(&self, domain: &str, used: bool) {
        let status = self
            .0
            .entries
            .borrow()
            .get(domain)
            .map(|entry| entry.status);
        if used {
            if matches!(status, None | Some(DeploymentStatus::Failed)) {
                self.open_later(domain);
            }
            return;
        }
        if let Some(client) = self.close(domain) {
            self.spawn(async move { client.logout().await });
        }
    }

    /// Signs out of every other deployment on this device, as signing out at home does. Each
    /// is let go of at once, so a [`Deployments::stop`] before the answered future is polled
    /// (the home's screen dropped as its session ends) cannot keep their sessions; the future
    /// asks each deployment to end its session, and forgets it.
    pub fn sign_out_all(&self) -> impl Future<Output = ()> + 'static {
        self.0.generation.set(self.0.generation.get() + 1);
        let domains: Vec<String> = self.0.entries.borrow().keys().cloned().collect();
        let clients: Vec<Client> = domains
            .iter()
            .filter_map(|domain| self.close(domain))
            .collect();
        async move {
            futures::future::join_all(clients.iter().map(Client::logout)).await;
        }
    }

    /// Disconnects from every other deployment, keeping their sessions for next time.
    pub fn stop(&self) {
        self.0.generation.set(self.0.generation.get() + 1);
        let domains: Vec<String> = self.0.entries.borrow().keys().cloned().collect();
        for domain in domains {
            self.close(&domain);
        }
    }

    fn spawn(&self, work: impl Future<Output = ()> + 'static) {
        (self.0.options.spawn)(work.boxed_local());
    }

    async fn open(
        &self,
        domain: String,
        reason: Use,
        generation: u64,
    ) -> Result<ForeignDeployment<S>, Refusal> {
        let (id, client) = self.connecting(&domain);
        self.publish();
        self.opening(domain, id, client, reason, generation).await
    }

    /// Opens `domain`, which the home lists, its entry made now: a word that it was left, heard
    /// before the work begins, finds the entry to close.
    fn open_later(&self, domain: &str) {
        let (id, client) = self.connecting(domain);
        self.publish();
        let deployments = self.clone();
        let (domain, generation) = (domain.to_owned(), self.0.generation.get());
        self.spawn(async move {
            let _ = deployments
                .opening(domain, id, client, Use::Continue, generation)
                .await;
        });
    }

    /// Signs in at `domain` with the entry `id`, made by [`Self::connecting`], and starts its
    /// sync. Answered [`Refusal::Left`] when the user stopped using it meanwhile, whose entry is
    /// gone then, as one left from here or followed is.
    async fn opening(
        &self,
        domain: String,
        id: u64,
        client: Client,
        reason: Use,
        generation: u64,
    ) -> Result<ForeignDeployment<S>, Refusal> {
        // With a session held there, the sync starts beside the read of the ways to sign in,
        // which its bootstrap shares and which keeps it from installing anything from a
        // deployment sharing no protocol version (`Sync::read_bootstrap`).
        let early = client.session().is_some() && self.begin_sync(&domain, id);
        let opened: Result<(), Refusal> = async {
            let methods = client.auth_methods().await.map_err(Refusal::Refused)?;
            if !protocol::compatible(&methods.protocol) {
                return Err(Refusal::Incompatible);
            }
            if client.session().is_none() {
                self.acquire(&domain, id, &client, reason).await?;
            }
            Ok(())
        }
        .await;
        let current = generation == self.0.generation.get();
        let (start, stopped, left) = {
            let mut entries = self.0.entries.borrow_mut();
            let Some(entry) = entries.get_mut(&domain).filter(|entry| entry.id == id) else {
                return Err(Refusal::Left);
            };
            let left = matches!(opened, Err(Refusal::Left));
            let (start, stopped) = match &opened {
                Err(Refusal::Incompatible) => {
                    entry.status = DeploymentStatus::Incompatible;
                    (false, early.then(|| entry.sync.take()).flatten())
                }
                Err(Refusal::Refused(error)) => {
                    entry.status = DeploymentStatus::Failed;
                    entry.failure = Some(Failure::Refused(error.clone()));
                    (false, early.then(|| entry.sync.take()).flatten())
                }
                Err(Refusal::Left) => (false, None),
                Ok(()) if !current || entry.leaving => (false, None),
                Ok(()) => {
                    entry.status = DeploymentStatus::Ready;
                    (true, None)
                }
            };
            (start, stopped, left)
        };
        // The home answered that the user no longer uses it: closed here as following that word
        // would, with no session there to end.
        if left {
            self.close(&domain);
        }
        if let Some(sync) = stopped {
            sync.stop();
            (self.0.options.sync_stopped)(&sync);
        }
        if start {
            self.begin_sync(&domain, id);
        }
        self.publish();
        opened?;
        self.get(&domain).ok_or(Refusal::Left)
    }

    /// Starts the sync of the entry `id` for `domain`, made now unless it has one; one already
    /// running goes on as it is. Whether there was such an entry, not being left, to start it in.
    fn begin_sync(&self, domain: &str, id: u64) -> bool {
        let sync = {
            let mut entries = self.0.entries.borrow_mut();
            let Some(entry) = entries
                .get_mut(domain)
                .filter(|entry| entry.id == id && !entry.leaving)
            else {
                return false;
            };
            entry
                .sync
                .get_or_insert_with(|| (self.0.options.sync)(&entry.client))
                .clone()
        };
        sync.start();
        true
    }

    /// Whether the entry `id` is `domain`'s still, not being left.
    fn is_open(&self, domain: &str, id: u64) -> bool {
        self.0
            .entries
            .borrow()
            .get(domain)
            .is_some_and(|entry| entry.id == id && !entry.leaving)
    }

    /// The entry for `domain`, made now or marked connecting again, and its client.
    fn connecting(&self, domain: &str) -> (u64, Client) {
        let mut entries = self.0.entries.borrow_mut();
        if let Some(entry) = entries.get_mut(domain) {
            entry.status = DeploymentStatus::Connecting;
            entry.failure = None;
            return (entry.id, entry.client.clone());
        }
        let id = self.0.next_entry.get();
        self.0.next_entry.set(id + 1);
        let client = (self.0.options.client)(domain);
        let weak = Rc::downgrade(&self.0);
        let lost = domain.to_owned();
        let session = client.subscribe(Rc::new(move |session| {
            if session.is_none()
                && let Some(inner) = weak.upgrade()
            {
                Deployments(inner).session_lost(&lost, id);
            }
        }));
        entries.insert(
            domain.to_owned(),
            Entry {
                id,
                status: DeploymentStatus::Connecting,
                failure: None,
                client: client.clone(),
                sync: None,
                leaving: false,
                last_acquired_at: None,
                _session: Some(session),
            },
        );
        (id, client)
    }

    /// Signs in at `domain` with an assertion from the home, unless the entry `id` is no longer
    /// open when the assertion would be asked for.
    async fn acquire(
        &self,
        domain: &str,
        id: u64,
        client: &Client,
        reason: Use,
    ) -> Result<(), Refusal> {
        let home = &self.0.options.home;
        let only_while_used = match reason {
            Use::Begin { .. } => false,
            Use::Continue => {
                let methods = home
                    .recent_auth_methods(HOME_PROTOCOL_AGE)
                    .await
                    .map_err(Refusal::Refused)?;
                protocol::supports(&methods.protocol, ASSERTION_ONLY_WHILE_USED)
            }
        };
        // A home without `onlyWhileUsed` lists each deployment it asserts the user to, so asked
        // once the deployment was left, from here or from another device, it would list it again;
        // one with it refuses an assertion asked for after the leave it heard.
        if !self.is_open(domain, id) {
            return Err(Refusal::Left);
        }
        let now = self.0.options.runtime.now_ms();
        if let Some(entry) = self
            .0
            .entries
            .borrow_mut()
            .get_mut(domain)
            .filter(|entry| entry.id == id)
        {
            entry.last_acquired_at = Some(now);
        }
        let issued = match home.issue_assertion(domain, only_while_used).await {
            Ok(issued) => issued,
            Err(error) if error.is(ProblemCode::DeploymentLeft) => return Err(Refusal::Left),
            Err(error) => return Err(Refusal::Refused(error)),
        };
        let invite_code = match reason {
            Use::Begin { invite_code } => invite_code,
            Use::Continue => None,
        };
        client
            .sign_in_with_assertion(issued.assertion, invite_code)
            .await
            .map_err(Refusal::Refused)?;
        Ok(())
    }

    /// A session abroad ended on its own: fetch another through the home, unless one just was.
    /// Told by the client while it writes its session, so nothing here waits.
    fn session_lost(&self, domain: &str, id: u64) {
        let now = self.0.options.runtime.now_ms();
        let (stopped, again) = {
            let mut entries = self.0.entries.borrow_mut();
            let Some(entry) = entries
                .get_mut(domain)
                .filter(|entry| entry.id == id && !entry.leaving)
            else {
                return;
            };
            let stopped = entry.sync.take();
            let recent = entry
                .last_acquired_at
                .is_some_and(|at| now - at < REACQUIRE_INTERVAL_MS);
            if recent {
                entry.status = DeploymentStatus::Failed;
                entry.failure.get_or_insert(Failure::SignedOut);
            }
            (stopped, !recent)
        };
        if let Some(sync) = stopped {
            sync.stop();
            (self.0.options.sync_stopped)(&sync);
        }
        if again {
            self.open_later(domain);
        } else {
            self.publish();
        }
    }

    /// Takes `domain` out of the list, stopping its sync, and answers its client, whose session
    /// is the caller's to end or keep.
    fn close(&self, domain: &str) -> Option<Client> {
        let entry = {
            let mut entries = self.0.entries.borrow_mut();
            let entry = entries.get_mut(domain)?;
            entry.leaving = true;
            entries.shift_remove(domain)?
        };
        if let Some(sync) = &entry.sync {
            sync.stop();
            (self.0.options.sync_stopped)(sync);
        }
        self.publish();
        Some(entry.client)
    }

    fn publish(&self) {
        let listeners: Vec<Rc<dyn Fn()>> = self
            .0
            .listeners
            .borrow()
            .iter()
            .map(|(_, listener)| Rc::clone(listener))
            .collect();
        for listener in listeners {
            listener();
        }
    }
}

fn view<S: Clone>(domain: &str, entry: &Entry<S>) -> ForeignDeployment<S> {
    ForeignDeployment {
        domain: domain.to_owned(),
        status: entry.status,
        failure: entry.failure.clone(),
        client: entry.client.clone(),
        sync: entry.sync.clone(),
    }
}

#[cfg(test)]
mod tests;
