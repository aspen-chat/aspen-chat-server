//! What moderating a community asks of the deployment: its standing bans, a page at a time,
//! banning and lifting bans, banning by join time (from the deployment too, for holders of Ban
//! users), reading the member sample again, reporting to the deployment's moderators, and the
//! messages warnings are about.

use super::reads::ANNOUNCED_READ_ATTEMPTS;
use super::{LIST_PAGE, Sync};
use crate::community_settings::{BanTerms, BulkBanFrom, BulkBanPreview, BulkBanSpan};
use crate::net::Error;
use crate::store::{Missing, PagedList};
use aspen_client_api::operations::{
    self as ops, GetMessageQuery, ListCommunityMembersQuery, ReadCommunityBansQuery,
    ReadCommunityBulkBanCandidatesQuery, ReadDeploymentBulkBanCandidatesQuery,
};
use aspen_client_api::{
    BulkBanCandidatePage, BulkBanInclude, CommunityBanRequest, CommunityBanRequestReason,
    CommunityBulkBanRequest, CommunityBulkBanRequestReason, DeploymentBulkBanRequest,
    DeploymentBulkBanRequestReason, Included, MessageInclude, MessageReportRequest,
    MessageReportRequestExplanation, NicknameReportRequest, NicknameReportRequestExplanation,
    ProblemCode, ProfileReportRequest, ProfileReportRequestExplanation,
};
use aspen_wire::bulk_ban::{BulkBan, BulkBanStatus};
use aspen_wire::message_enum::server_event::{
    CommunityBanEvent, RoleEvent, ServerEvent, UserCommunityEvent,
};
use aspen_wire::message_enum::{CommunityBan, ReportCategory};
use aspen_wire::report::ProfileAspect;
use aspen_wire::{BulkBanId, CommunityId, MessageId, ReportCategoryId, UserId};
use chrono::{DateTime, Utc};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// Across how long the reads of a community's member sample, asked for by a change to a role
/// shown apart that every member hears of at once, are spread (`MEMBER_RESAMPLE_SPREAD_MS`).
pub const MEMBER_RESAMPLE_SPREAD: Duration = Duration::from_secs(10);

/// Keeps a community's member sample current while held; see [`Sync::show_member_sample`].
#[must_use = "the sample is read again only while this is held"]
pub struct MemberSampleShown {
    sync: Weak<super::Inner>,
    community: CommunityId,
}

impl Drop for MemberSampleShown {
    fn drop(&mut self) {
        if let Some(inner) = self.sync.upgrade() {
            let mut state = inner.state.borrow_mut();
            let left = state
                .member_samples_shown
                .get(&self.community)
                .map_or(0, |views| views.saturating_sub(1));
            if left > 0 {
                state.member_samples_shown.insert(self.community, left);
            } else {
                state.member_samples_shown.remove(&self.community);
            }
        }
    }
}

impl Sync {
    /// Reads the first page of a community's standing bans into the store, for a holder of Ban
    /// members, or, with `more`, the page after those held, by the cursor the last page gave;
    /// nothing when it gave none.
    pub async fn load_bans(&self, community: CommunityId, more: bool) -> Result<(), Error> {
        let cursor = if more {
            match self.store().list_cursor(PagedList::Bans(community)) {
                Some(cursor) => Some(cursor.to_owned()),
                None => return Ok(()),
            }
        } else {
            None
        };
        let query = ReadCommunityBansQuery {
            cursor,
            limit: Some(LIST_PAGE),
        };
        let page = self
            .0
            .client
            .call(ops::read_community_bans(&community, &query))
            .await?;
        self.write(|store| {
            if more {
                store.append_bans(community, page.data, page.next_cursor);
            } else {
                store.replace_bans(community, page.data, page.next_cursor);
            }
        });
        Ok(())
    }

    /// Bans someone from a community on `terms`; the answer is applied where its event has not
    /// come first. Answers how many messages the ban deleted.
    pub async fn ban_member(
        &self,
        community: CommunityId,
        user: UserId,
        terms: BanTerms<CommunityBanRequestReason>,
    ) -> Result<i32, Error> {
        let request = CommunityBanRequest {
            reason: terms.reason,
            duration_seconds: terms.duration_seconds,
            delete_messages_seconds: terms.delete_messages_seconds,
        };
        let outcome = self
            .0
            .client
            .call(ops::ban_community_member(&community, &user, &request))
            .await?;
        self.write(|store| {
            store.apply_event(ServerEvent::CommunityBan(CommunityBanEvent::Create(
                outcome.ban,
            )))
        });
        Ok(outcome.deleted_messages)
    }

    /// The ban standing on `user` in a community, for a ban form to show what banning again
    /// replaces; `None` when none stands.
    pub async fn standing_ban(
        &self,
        community: CommunityId,
        user: UserId,
    ) -> Result<Option<CommunityBan>, Error> {
        match self
            .0
            .client
            .call(ops::read_community_ban(&community, &user))
            .await
        {
            Ok(ban) => Ok(Some(ban)),
            Err(error) if error.is(ProblemCode::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Lifts a ban; its deletion is applied at once.
    pub async fn lift_ban(&self, community: CommunityId, user: UserId) -> Result<(), Error> {
        self.0
            .client
            .call(ops::lift_community_ban(&community, &user))
            .await?;
        self.write(|store| {
            store.apply_event(ServerEvent::CommunityBan(CommunityBanEvent::Delete {
                community,
                user,
            }))
        });
        Ok(())
    }

    /// A page of whom a bulk ban's window picks from a community (Ban members) or the
    /// deployment (Ban users), earliest first: the page `cursor` asks for (the `nextCursor` of
    /// the page before, read with the same window), or the first. Each row says why a ban by the
    /// caller would pass over the account, if it would; the accounts are stored as they come.
    pub async fn bulk_ban_candidates(
        &self,
        banned_from: BulkBanFrom,
        from: DateTime<Utc>,
        until: Option<DateTime<Utc>>,
        cursor: Option<String>,
    ) -> Result<BulkBanCandidatePage, Error> {
        let since = self.0.runtime.now_ms();
        let include = Some(vec![BulkBanInclude::Users]);
        let mut page = match banned_from {
            BulkBanFrom::Community(community) => {
                let query = ReadCommunityBulkBanCandidatesQuery {
                    from,
                    until,
                    cursor,
                    include,
                };
                self.0
                    .client
                    .call(ops::read_community_bulk_ban_candidates(&community, &query))
                    .await?
            }
            BulkBanFrom::Deployment => {
                let query = ReadDeploymentBulkBanCandidatesQuery {
                    from,
                    until,
                    cursor,
                    include,
                };
                self.0
                    .client
                    .call(ops::read_deployment_bulk_ban_candidates(&query))
                    .await?
            }
        };
        let included = std::mem::take(&mut page.included);
        self.write(|store| store.ingest(included, Some(since)));
        Ok(page)
    }

    /// Whom a bulk ban's window picks from a community or the deployment, one offered outright
    /// reaching back from now on the server's clock: its pages read in turn until the last, or
    /// until they hold as many as one bulk ban may name ([`BulkBanPreview::take_page`]).
    pub async fn bulk_ban_preview(
        &self,
        banned_from: BulkBanFrom,
        span: BulkBanSpan,
    ) -> Result<BulkBanPreview, Error> {
        let mut preview = BulkBanPreview::default();
        let Some((from, until)) = span.instants(self.0.client.server_now_ms()) else {
            return Ok(preview);
        };
        let mut cursor = None;
        loop {
            let page = self
                .bulk_ban_candidates(banned_from, from, until, cursor)
                .await?;
            let max = usize::try_from(page.max_accounts).unwrap_or(0);
            if preview.take_page(page.data, max, page.next_cursor.as_deref()) {
                return Ok(preview);
            }
            cursor = page.next_cursor;
        }
    }

    /// Bans `users` from a community on `terms`, each as a ban of that one person would, by a
    /// job on the server. The bulk ban as it begins is stored, and `bulkBanChanged` events carry
    /// it on from there (`RecordStore::bulk_ban`).
    pub async fn bulk_ban(
        &self,
        community: CommunityId,
        users: Vec<UserId>,
        terms: BanTerms<CommunityBulkBanRequestReason>,
    ) -> Result<BulkBan, Error> {
        let request = CommunityBulkBanRequest {
            users,
            reason: terms.reason,
            duration_seconds: terms.duration_seconds,
            delete_messages_seconds: terms.delete_messages_seconds,
        };
        let bulk_ban = self
            .0
            .client
            .call(ops::bulk_ban_community_members(&community, &request))
            .await?;
        self.write(|store| store.put_bulk_ban(bulk_ban.clone()));
        Ok(bulk_ban)
    }

    /// Bans `users` from the deployment on `terms`, each as a ban of that one person from it
    /// would, by a job on the server; stored and followed as [`Sync::bulk_ban`]'s is.
    pub async fn bulk_ban_from_deployment(
        &self,
        users: Vec<UserId>,
        terms: BanTerms<DeploymentBulkBanRequestReason>,
    ) -> Result<BulkBan, Error> {
        let request = DeploymentBulkBanRequest {
            users,
            reason: terms.reason,
            duration_seconds: terms.duration_seconds,
            delete_messages_seconds: terms.delete_messages_seconds,
        };
        let bulk_ban = self
            .0
            .client
            .call(ops::bulk_ban_from_deployment(&request))
            .await?;
        self.write(|store| store.put_bulk_ban(bulk_ban.clone()));
        Ok(bulk_ban)
    }

    /// Reads a bulk ban the caller asked for, for a device that has not followed it since it
    /// began; stored as `bulkBanChanged` would store it.
    pub async fn load_bulk_ban(&self, id: BulkBanId) -> Result<BulkBan, Error> {
        let bulk_ban = self.0.client.call(ops::read_bulk_ban(&id)).await?;
        self.write(|store| store.put_bulk_ban(bulk_ban.clone()));
        Ok(bulk_ban)
    }

    /// Waits until a bulk ban an event told has ended reads as ended, which says that its last
    /// bans are committed and a list read now shows them. Gives up after a few reads, when what
    /// the caller reads next is as good as it will get.
    pub async fn bulk_ban_committed(&self, id: BulkBanId) {
        for _ in 0..ANNOUNCED_READ_ATTEMPTS {
            match self.0.client.call(ops::read_bulk_ban(&id)).await {
                Ok(bulk_ban) if bulk_ban.status != BulkBanStatus::Running => return,
                Err(error) if !error.passes() => return,
                Ok(_) | Err(_) => self.committed().await,
            }
        }
    }

    /// The community whose member sample `event` may change, before it is applied: the server
    /// puts connected holders of roles shown apart first, by their rank, so a role coming to be
    /// shown apart or not, one shown apart moving or going, or one given or taken, may change who
    /// is in it (`#mayResampleMembers` in the TypeScript client's `sync.ts`).
    pub(super) fn may_resample_members(&self, event: &ServerEvent) -> Option<CommunityId> {
        let store = self.store();
        match event {
            ServerEvent::Role(role) => {
                let id = match role {
                    RoleEvent::Create(_) => return None,
                    RoleEvent::Update { id, .. } | RoleEvent::Delete { id } => *id,
                };
                let held = store.role(id)?;
                let shown_apart = held.hoist;
                let changes = match role {
                    RoleEvent::Create(_) => false,
                    RoleEvent::Delete { .. } => shown_apart,
                    RoleEvent::Update {
                        hoist, position, ..
                    } => {
                        hoist.is_some_and(|hoist| hoist != shown_apart)
                            || (shown_apart && position.is_some())
                    }
                };
                changes.then_some(held.community)
            }
            ServerEvent::UserCommunity(UserCommunityEvent::Update {
                community,
                user,
                roles: Some(after),
                ..
            }) => {
                let before = store.member_roles(*community, *user).unwrap_or_default();
                let shown_apart = store.roles(*community).iter().any(|role| {
                    role.hoist && before.contains(&role.id) != after.contains(&role.id)
                });
                shown_apart.then_some(*community)
            }
            _ => None,
        }
    }

    /// Has a view show `community`'s member sample until the guard answered is dropped: while
    /// any does, a change that may alter who is in it reads it again
    /// ([`Sync::member_sample_changed`]); while none does, it is marked out of date, and read
    /// again as the first view shows it.
    pub fn show_member_sample(&self, community: CommunityId) -> MemberSampleShown {
        let stale = {
            let mut state = self.0.state.borrow_mut();
            *state.member_samples_shown.entry(community).or_insert(0) += 1;
            state.stale_member_samples.contains(&community)
        };
        if stale {
            let sync = self.clone();
            self.spawn(async move { sync.read_member_sample_again(community).await });
        }
        MemberSampleShown {
            sync: Rc::downgrade(&self.0),
            community,
        }
    }

    fn member_sample_shown(&self, community: CommunityId) -> bool {
        self.0
            .state
            .borrow()
            .member_samples_shown
            .contains_key(&community)
    }

    /// An event may have changed who is in `community`'s member sample: every member hears of
    /// it at once, so those showing the sample read it again, spread
    /// ([`Sync::schedule_member_resample`]), and the rest mark it out of date.
    pub(super) fn member_sample_changed(&self, community: CommunityId) {
        if self.member_sample_shown(community) {
            self.schedule_member_resample(community);
        } else {
            self.0
                .state
                .borrow_mut()
                .stale_member_samples
                .insert(community);
        }
    }

    /// Reads a community's member sample again soon, at a random moment within
    /// [`MEMBER_RESAMPLE_SPREAD`], once however many changes ask meanwhile; marked out of date
    /// instead when no view shows it by then.
    fn schedule_member_resample(&self, community: CommunityId) {
        let generation = {
            let mut state = self.0.state.borrow_mut();
            if !state.member_resamples.insert(community) {
                return;
            }
            state.generation
        };
        let sync = self.clone();
        let wait = MEMBER_RESAMPLE_SPREAD.mul_f64(self.0.runtime.random());
        let sleep = self.0.runtime.sleep(wait);
        self.spawn(async move {
            sleep.await;
            sync.0
                .state
                .borrow_mut()
                .member_resamples
                .remove(&community);
            if !sync.current(generation) {
                return;
            }
            if sync.member_sample_shown(community) {
                sync.read_member_sample_again(community).await;
            } else {
                sync.0
                    .state
                    .borrow_mut()
                    .stale_member_samples
                    .insert(community);
            }
        });
    }

    async fn read_member_sample_again(&self, community: CommunityId) {
        if let Err(error) = self.load_member_sample(community).await {
            log::warn!(
                "reading community {}'s members again failed: {error}",
                community.0
            );
        }
    }

    /// Reads a community's member sample again, with each member's roles. It is no longer out of
    /// date ([`Sync::show_member_sample`]) unless a change told of after the read was sent says
    /// so again, or the read fails.
    pub async fn load_member_sample(&self, community: CommunityId) -> Result<(), Error> {
        let since = self.0.runtime.now_ms();
        let generation = {
            let mut state = self.0.state.borrow_mut();
            state.stale_member_samples.remove(&community);
            state.generation
        };
        let read = self
            .0
            .client
            .call(ops::list_community_members(
                &community,
                &ListCommunityMembersQuery::default(),
            ))
            .await;
        let mut page = match read {
            Ok(page) => page,
            Err(error) => {
                if self.current(generation) {
                    self.0
                        .state
                        .borrow_mut()
                        .stale_member_samples
                        .insert(community);
                }
                return Err(error);
            }
        };
        let memberships = page.included.user_communities.take().unwrap_or_default();
        self.write(|store| {
            store.batch(|store| {
                store.ingest(
                    Included {
                        users: Some(page.data),
                        user_communities: Some(memberships),
                        ..Default::default()
                    },
                    Some(since),
                );
            })
        });
        Ok(())
    }

    /// The categories a report may be made in, in the order they are offered, named in the
    /// reader's language.
    pub async fn report_categories(&self) -> Result<Vec<ReportCategory>, Error> {
        Ok(self
            .0
            .client
            .call(ops::list_report_categories())
            .await?
            .data)
    }

    /// Reports a message to the deployment's moderators.
    pub async fn report_message(
        &self,
        message: MessageId,
        category: ReportCategoryId,
        explanation: Option<MessageReportRequestExplanation>,
    ) -> Result<(), Error> {
        let request = MessageReportRequest {
            category,
            explanation,
        };
        self.0
            .client
            .call(ops::report_message(&message, &request))
            .await?;
        Ok(())
    }

    /// Reports someone's profile, naming what is wrong with it.
    pub async fn report_profile(
        &self,
        user: UserId,
        category: ReportCategoryId,
        explanation: Option<ProfileReportRequestExplanation>,
        aspects: Vec<ProfileAspect>,
    ) -> Result<(), Error> {
        let request = ProfileReportRequest {
            aspects,
            category,
            explanation,
        };
        self.0
            .client
            .call(ops::report_profile(&user, &request))
            .await?;
        Ok(())
    }

    /// Reports the nickname a fellow member chose in a community, as it stands.
    pub async fn report_nickname(
        &self,
        community: CommunityId,
        user: UserId,
        category: ReportCategoryId,
        explanation: Option<NicknameReportRequestExplanation>,
    ) -> Result<(), Error> {
        let request = NicknameReportRequest {
            category,
            explanation,
        };
        self.0
            .client
            .call(ops::report_nickname(&community, &user, &request))
            .await?;
        Ok(())
    }

    /// Reads `warning` again with the message it is about (`warned`) when the store lacks that
    /// one, once at a time: a warning that came by event names it by id alone. When the read
    /// succeeds without it, or the warning is gone, it is marked missing, which a view shows
    /// as unavailable; any other failure passes, and the next view that needs it asks again. The
    /// warning is read again while the store holds it and the deployment finds none: the event
    /// that brought it may come before its commit ([`Sync::read_announced`]).
    pub fn ensure_warned(&self, warning: MessageId, warned: MessageId) {
        {
            let store = self.store();
            if store.warned_message(warned).is_some() || store.missing(Missing::Warned(warned)) {
                return;
            }
        }
        if !self.0.state.borrow_mut().warned_loads.insert(warning) {
            return;
        }
        let generation = self.0.state.borrow().generation;
        let sync = self.clone();
        self.spawn(async move {
            let since = sync.0.runtime.now_ms();
            let query = GetMessageQuery {
                include: Some(vec![MessageInclude::Authors, MessageInclude::Warnings]),
            };
            let read = sync
                .read_announced(
                    |store| store.message(warning).is_some(),
                    async || sync.0.client.call(ops::get_message(&warning, &query)).await,
                )
                .await;
            sync.0.state.borrow_mut().warned_loads.remove(&warning);
            if !sync.current(generation) {
                return;
            }
            match read {
                Ok(read) => sync.write(|store| {
                    let Included {
                        users,
                        warned_messages,
                        ..
                    } = read.included;
                    let found = warned_messages
                        .iter()
                        .flatten()
                        .any(|kept| kept.message.id == warned);
                    store.ingest(
                        Included {
                            users,
                            warned_messages,
                            ..Default::default()
                        },
                        Some(since),
                    );
                    if !found {
                        store.mark_missing(Missing::Warned(warned));
                    }
                }),
                Err(error)
                    if error.is(ProblemCode::NotFound) || error.is(ProblemCode::Forbidden) =>
                {
                    sync.write(|store| store.mark_missing(Missing::Warned(warned)))
                }
                Err(error) => log::info!(
                    "reading what warning {} is about failed: {error}",
                    warning.0
                ),
            }
        });
    }
}
