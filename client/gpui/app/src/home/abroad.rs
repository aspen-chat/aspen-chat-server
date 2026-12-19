//! Showing another deployment the account uses in place of its home (`ForeignScope`,
//! `HomeScope` in `deployments.tsx`): its sync becomes the one the channels, the conversation,
//! and the header read, until the home or a community of another deployment is chosen. Links
//! and the account's own pages (its DMs, the activity feed, the saved messages) show the home
//! first; a DM of another deployment, pressed among the DMs, shows its deployment.

use super::Home;
use super::channels::ListState;
use aspen_client_core::deployments::{DeploymentStatus, Deployments};
use aspen_client_core::sync::Sync;
use aspen_wire::{ChannelId, CommunityId};
use gpui_kit::*;
use std::rc::Rc;

/// One deployment the account is signed in to (`Source` in `everywhere.ts`).
#[derive(Clone)]
pub(crate) struct Source {
    /// Its domain; `None` for the home.
    pub domain: Option<String>,
    pub sync: Sync,
}

/// Every deployment the account is signed in to, the home first, as they are when called
/// (`useSources`).
pub(crate) type Sources = Rc<dyn Fn() -> Vec<Source>>;

impl Home {
    /// Signs in at `domain` if this device has not yet, and reads the DM `channel` there, which
    /// the home says the user is now in (`foreignDmJoined`), so it shows among the DMs at once.
    /// A sign-in there under way already reads it with its first page of DMs, where the newest
    /// is, and one that cannot be is left alone.
    pub(super) fn read_foreign_dm(
        &mut self,
        domain: String,
        channel: ChannelId,
        cx: &mut Context<Self>,
    ) {
        match self.deployments.get(&domain).map(|known| known.status) {
            Some(DeploymentStatus::Connecting | DeploymentStatus::Incompatible) => return,
            None | Some(DeploymentStatus::Ready | DeploymentStatus::Failed) => {}
        }
        let deployments = self.deployments.clone();
        cx.spawn(async move |_, _| {
            let sync = match deployments.join(&domain, None).await {
                Ok(joined) => joined.sync,
                Err(refused) => {
                    return log::warn!("signing in at {domain} for a DM there failed: {refused:?}");
                }
            };
            if let Some(sync) = sync
                && let Err(error) = sync.read_channel(channel).await
            {
                log::warn!("reading a DM at {domain} failed: {error}");
            }
        })
        .detach();
    }
}

/// [`Sources`] of the account whose home is `home`.
pub(super) fn sources_of(home: &Sync, deployments: &Deployments<Sync>) -> Sources {
    let (home, deployments) = (home.clone(), deployments.clone());
    Rc::new(move || {
        let abroad = deployments.list().into_iter().filter_map(|deployment| {
            let sync = deployment
                .sync
                .filter(|_| deployment.status == DeploymentStatus::Ready)?;
            Some(Source {
                domain: Some(deployment.domain),
                sync,
            })
        });
        std::iter::once(Source {
            domain: None,
            sync: home.clone(),
        })
        .chain(abroad)
        .collect()
    })
}

/// Every deployment the account is signed in to, the home first: what counts as using the app
/// is told to each (`activity`).
pub(super) fn everywhere(sources: &Sources) -> crate::activity::Syncs {
    let sources = sources.clone();
    Rc::new(move || sources().into_iter().map(|source| source.sync).collect())
}

impl Home {
    /// The sync of the deployment named `domain` (`None` for the home), while it is signed in
    /// there.
    pub(super) fn sync_at(&self, domain: Option<&str>) -> Option<Sync> {
        let Some(domain) = domain else {
            return Some(self.home_sync.clone());
        };
        let deployment = self.deployments.get(domain)?;
        deployment
            .sync
            .filter(|_| deployment.status == DeploymentStatus::Ready)
    }

    /// Shows the deployment named `domain`, or the home for `None`, with nothing of it open yet;
    /// `false`, changing nothing, when it is not signed in there.
    pub(super) fn show_deployment(
        &mut self,
        domain: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.shown.as_deref() == domain {
            return true;
        }
        let Some(sync) = self.sync_at(domain) else {
            return false;
        };
        // What is open is of the deployment shown, so it closes with that deployment's sync.
        self.open(None, window, cx);
        self.sync = sync;
        self.shown = domain.map(str::to_owned);
        self.community = None;
        self.dms = false;
        self.join = None;
        self.older_dms = None;
        self.older_dms_failed = false;
        self.list = ListState::default();
        let (sync, io, navigate) = (self.sync.clone(), self.io.clone(), self.navigate.clone());
        self.pins = cx.new(|cx| crate::pins::Pins::new(sync, io, navigate, cx));
        #[cfg(calls)]
        {
            self.calls = self.calls_at(domain.map(str::to_owned), window, cx);
        }
        cx.notify();
        true
    }

    /// Shows `community` of the deployment named `domain` (`None` for the home), as choosing it
    /// on the rail does.
    pub(super) fn choose_place(
        &mut self,
        domain: Option<&str>,
        community: CommunityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.show_deployment(domain, window, cx) {
            self.choose_community(community, window, cx);
        }
    }

    /// Shows the deployment that holds `channel`, the one shown when it does; `false` when none
    /// the account is signed in to does.
    pub(super) fn show_holder(
        &mut self,
        channel: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.sync.store().channel(channel).is_some() {
            return true;
        }
        let holder = std::iter::once(None)
            .chain(
                self.deployments
                    .list()
                    .into_iter()
                    .map(|deployment| Some(deployment.domain)),
            )
            .find(|domain| {
                self.sync_at(domain.as_deref())
                    .is_some_and(|sync| sync.store().channel(channel).is_some())
            });
        match holder {
            Some(domain) => self.show_deployment(domain.as_deref(), window, cx),
            None => false,
        }
    }

    /// Tells every deployment's store who the account blocked on all of them
    /// (`identity::share_blocks`), as a block, a blocked person's record, the deployments, or the
    /// home's name among them changes.
    pub(super) fn share_blocks(&self) {
        let home = self.home_sync.federation_domain();
        let abroad = self
            .deployments
            .list()
            .into_iter()
            .filter_map(|deployment| deployment.sync.map(|sync| (deployment.domain, sync)));
        let sources: Vec<(String, Sync)> =
            std::iter::once((home.clone().unwrap_or_default(), self.home_sync.clone()))
                .chain(abroad)
                .collect();
        aspen_client_core::identity::share_blocks(&sources, home.as_deref());
    }

    /// Tells the home's sync and every other deployment's which other deployments the account
    /// uses, whose links their messages open in the app (`Sync::known_hosts`): the home's by
    /// every name a link may give it, to another deployment's.
    pub(super) fn share_deployments(&self) {
        let listed = self.deployments.list();
        let domains: Vec<String> = listed
            .iter()
            .map(|deployment| deployment.domain.clone())
            .collect();
        self.home_sync.set_other_deployments(domains.clone());
        let home_names = self.home_sync.home_names();
        for deployment in listed {
            if let Some(sync) = deployment.sync {
                sync.set_other_deployments(
                    domains
                        .iter()
                        .filter(|domain| **domain != deployment.domain)
                        .chain(home_names.iter())
                        .cloned()
                        .collect(),
                );
            }
        }
    }

    /// What signing in at another server needs, while the home takes part in federation.
    pub(super) fn servers(&self, cx: &mut Context<Self>) -> Option<crate::servers::Servers> {
        self.home_sync.federation_domain()?;
        let home = cx.entity().downgrade();
        Some(crate::servers::Servers {
            deployments: self.deployments.clone(),
            show: Rc::new(move |domain, invite, window, cx| {
                let _ = home.update(cx, |home, cx| home.arrive_at(&domain, invite, window, cx));
            }),
            home_names: self.home_sync.home_names(),
        })
    }

    /// Shows the deployment named `domain`, just signed in to, at the invite `invite` names
    /// when one was given, and else at its first community.
    fn arrive_at(
        &mut self,
        domain: &str,
        invite: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.show_deployment(Some(domain), window, cx) {
            return;
        }
        match invite {
            Some(code) => self.go(
                aspen_client_core::route::Destination::Invite(code),
                window,
                cx,
            ),
            None => self.settle(window, cx),
        }
    }

    /// Follows a change among the other deployments: the one shown, once it is no longer
    /// signed in there (it was left, or its session ended and was not replaced), gives way to
    /// the home.
    pub(super) fn follow_deployments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gone = self
            .shown
            .as_deref()
            .is_some_and(|domain| !self.sync_at(Some(domain)).is_some_and(|s| s.is(&self.sync)));
        if gone {
            self.show_deployment(None, window, cx);
        }
        // A deployment's calls go with its sync, ending any call there.
        #[cfg(calls)]
        {
            let current: Vec<bool> = self
                .every_call
                .iter()
                .map(|(domain, calls, ..)| {
                    self.sync_at(domain.as_deref())
                        .is_some_and(|sync| sync.is(calls.read(cx).sync()))
                })
                .collect();
            let mut kept = current.into_iter();
            self.every_call.retain(|_| kept.next().unwrap_or(true));
        }
        cx.notify();
    }

    /// The calls of the deployment named `domain`, made the first time it is asked for.
    #[cfg(calls)]
    pub(super) fn calls_at(
        &mut self,
        domain: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<crate::calls::live::Calls> {
        if let Some((_, calls, ..)) = self.every_call.iter().find(|(at, ..)| *at == domain) {
            return calls.clone();
        }
        let sync = self
            .sync_at(domain.as_deref())
            .unwrap_or_else(|| self.home_sync.clone());
        let (calls, changed) = Self::make_calls(&sync, &self.io, window, cx);
        self.every_call.push((domain, calls.clone(), changed));
        calls
    }

    /// A deployment's calls, and the redraw each change asks for. That the user is in one
    /// call at a time, wherever it is and whichever account's, is the calls' own rule
    /// (`calls::live::Held`).
    #[cfg(calls)]
    pub(super) fn make_calls(
        sync: &Sync,
        io: &aspen_client_io::Io,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<crate::calls::live::Calls>, Subscription) {
        let calls = cx.new(|cx| crate::calls::live::Calls::new(sync.clone(), io.clone(), cx));
        let changed = cx.observe_in(&calls, window, |home, calls, window, cx| {
            crate::background::refresh(cx);
            crate::calls::ended::show(&calls, window, cx);
            home.full_screen.follow(&calls, window, cx);
            // The dial tone plays only while connected.
            home.follow_rings(window, cx);
            cx.notify();
        });
        let resized = cx.observe_window_bounds(window, {
            let calls = calls.clone();
            move |home, window, cx| home.full_screen.window_changed(&calls, window, cx)
        });
        (calls, Subscription::join(changed, resized))
    }

    /// The calls the user is in, joining, or failed to join or start, wherever it is, with the
    /// domain of its deployment.
    #[cfg(calls)]
    pub(super) fn call_in_progress(
        &self,
        cx: &App,
    ) -> Option<(Option<String>, Entity<crate::calls::live::Calls>)> {
        self.every_call
            .iter()
            .find(|(_, calls, ..)| {
                let calls = calls.read(cx);
                calls.channel().is_some() || calls.unavailable().is_some()
            })
            .map(|(domain, calls, ..)| (domain.clone(), calls.clone()))
    }
}

impl Drop for Home {
    /// The other deployments' syncs stop with the screen that shows them.
    fn drop(&mut self) {
        self.deployments.stop();
    }
}
