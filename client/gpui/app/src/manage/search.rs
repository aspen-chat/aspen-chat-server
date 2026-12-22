//! Finding members of a community by name (`memberSearch.ts`), for the member picker and the
//! Members tab: the member sample until something is typed, then, for those who may search
//! ([`may_search_members`]), a search of every member once typing pauses; everyone else narrows
//! the sample, which in a small community is everyone. Its owner observes it and draws
//! [`MemberSearch::offered`].

use crate::failure::failure_text;
use aspen_client_core::community_settings::may_search_members;
use aspen_client_core::identity::shown_name;
use aspen_client_core::sync::{MemberSampleShown, Sync};
use aspen_wire::{CommunityId, UserId};
use gpui_kit::*;
use std::time::Duration;

/// How long typing pauses before a search is sent.
const SEARCH_DELAY: Duration = Duration::from_millis(300);

/// Whom a search offers for the text typed.
pub struct Offered {
    pub users: Vec<UserId>,
    /// Whether a search for the text is still on its way.
    pub searching: bool,
    /// Why the search for the text failed.
    pub error: Option<String>,
}

pub struct MemberSearch {
    sync: Sync,
    community: CommunityId,
    /// What the server found, and for which text.
    found: Option<(String, Vec<UserId>)>,
    /// Why the search failed, and for which text.
    error: Option<(String, String)>,
    searching: Option<Task<()>>,
    _sample: Task<()>,
    _shown: MemberSampleShown,
}

impl MemberSearch {
    /// Reads the member sample when the store holds no more than the caller's own membership.
    pub fn new(sync: Sync, community: CommunityId, cx: &mut Context<Self>) -> Self {
        let loader = sync.clone();
        let sample = cx.spawn(async move |search, cx| {
            if loader.store().member_ids(community).len() <= 1 {
                // What the store holds is listed; a failure leaves the search to the server.
                let _ = loader.load_member_sample(community).await;
                let _ = search.update(cx, |_, cx| cx.notify());
            }
        });
        MemberSearch {
            _shown: sync.show_member_sample(community),
            sync,
            community,
            found: None,
            error: None,
            searching: None,
            _sample: sample,
        }
    }

    pub fn may_search(&self) -> bool {
        may_search_members(self.sync.store().access(self.community).as_ref())
    }

    /// Asks the server for `text`, trimmed, once typing pauses, where the caller may search.
    pub fn typed(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.trim().to_owned();
        self.searching = None;
        if !text.is_empty() && self.may_search() {
            let (sync, community) = (self.sync.clone(), self.community);
            self.searching = Some(cx.spawn(async move |search, cx| {
                cx.background_executor().timer(SEARCH_DELAY).await;
                let found = sync.search_members(community, &text).await;
                let _ = search.update(cx, |search, cx| {
                    match found {
                        Ok(users) => {
                            search.found = Some((text, users.into_iter().map(|u| u.id).collect()));
                            search.error = None;
                        }
                        Err(error) => {
                            let message = failure_text(&error, search.sync.client().base_url());
                            search.error = Some((text, message));
                        }
                    }
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    /// Whom `text`, trimmed, finds: from the sample while nothing is typed or the caller may not
    /// search, and otherwise what the server found for it, while they are still members.
    pub fn offered(&self, text: &str) -> Offered {
        let text = text.trim();
        let store = self.sync.store();
        if text.is_empty() || !self.may_search() {
            let lower = text.to_lowercase();
            let users = store
                .members(self.community)
                .into_iter()
                .filter(|user| {
                    lower.is_empty()
                        || shown_name(user).to_lowercase().contains(&lower)
                        || aspen_client_core::identity::username(user)
                            .to_lowercase()
                            .contains(&lower)
                })
                .map(|user| user.id)
                .collect();
            return Offered {
                users,
                searching: false,
                error: None,
            };
        }
        match &self.found {
            // Someone found who has since left drops out with their membership's event.
            Some((found, users)) if found == text => Offered {
                users: users
                    .iter()
                    .copied()
                    .filter(|user| store.member_roles(self.community, *user).is_some())
                    .collect(),
                searching: false,
                error: None,
            },
            _ => {
                let error = self
                    .error
                    .as_ref()
                    .filter(|(at, _)| at == text)
                    .map(|(_, message)| message.clone());
                Offered {
                    users: Vec::new(),
                    searching: error.is_none(),
                    error,
                }
            }
        }
    }
}
