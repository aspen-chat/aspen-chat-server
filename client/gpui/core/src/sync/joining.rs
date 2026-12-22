//! Getting into a community, and inviting others to one: reading the invite a link names,
//! joining with it, making a community, a registration link's community invite, and a
//! community's invites, a page at a time, as their managers make, change, and revoke them.

use super::reads::COMMUNITY_SIDELOADS;
use super::{LIST_PAGE, Sync};
use crate::invite_links::{InviteLinks, share_base};
use crate::net::Error;
use crate::store::PagedList;
use aspen_client_api::operations::{
    self as ops, CreateCommunityQuery, GetInviteQuery, GetRegistrationInviteHeaders,
    GetRegistrationInviteQuery, JoinCommunityQuery, ListCommunityInvitesQuery,
};
use aspen_client_api::{InviteCreateRequest, InviteInclude, JoinInclude};
use aspen_wire::CommunityId;
use aspen_wire::message_enum::request::{
    CommunityCreateRequest, InviteUpdateRequest, UserCommunityCreateRequest,
};
use aspen_wire::message_enum::server_event::{ServerEvent, UserCommunityEvent};
use aspen_wire::message_enum::{Community, Invite, UserCommunity};
use chrono::{DateTime, Utc};

/// What joining a community sideloads: the community, and what a read of it does
/// ([`COMMUNITY_SIDELOADS`]), so its channels show with no read after.
pub(super) const JOIN_SIDELOADS: [JoinInclude; 11] = [
    JoinInclude::Community,
    JoinInclude::Channels,
    JoinInclude::Categories,
    JoinInclude::Members,
    JoinInclude::Voice,
    JoinInclude::ReadStates,
    JoinInclude::Mutes,
    JoinInclude::Collapses,
    JoinInclude::Roles,
    JoinInclude::Notifications,
    JoinInclude::Emoji,
];

/// An invite as its screen shows it, with the community it opens.
#[derive(Debug, Clone)]
pub struct InviteLookup {
    pub invite: Invite,
    pub community: Community,
    /// Whether the invite's end had passed when it was read, by the deployment's clock.
    pub expired: bool,
}

impl Sync {
    /// Reads the invite `code` names, with its community. An expired invite is still answered,
    /// and said to be expired; one unknown or revoked is the deployment's `notFound`.
    pub async fn lookup_invite(&self, code: &str) -> Result<InviteLookup, Error> {
        let query = GetInviteQuery {
            include: Some(vec![InviteInclude::Community]),
        };
        let read = self
            .0
            .client
            .call(ops::get_invite(&code.to_owned(), &query))
            .await?;
        let community = read
            .included
            .communities
            .and_then(|communities| communities.into_iter().next())
            .ok_or(Error::Malformed {
                operation: "get_invite",
                cause: "the invite's community was not included".into(),
            })?;
        let now = self.0.client.server_now_ms();
        let expired = read
            .data
            .expires_at
            .is_some_and(|ends| ends.timestamp_millis() < now);
        Ok(InviteLookup {
            invite: read.data,
            community,
            expired,
        })
    }

    /// Joins `community` with the invite `code`, with it whole beside the membership, so its
    /// channels show at once. Joining one the caller already belongs to succeeds.
    pub async fn join_community(&self, community: CommunityId, code: &str) -> Result<(), Error> {
        let request = UserCommunityCreateRequest {
            invite_code: code.to_owned(),
        };
        let query = JoinCommunityQuery {
            include: Some(JOIN_SIDELOADS.to_vec()),
        };
        let since = self.0.runtime.now_ms();
        self.note_community_read(community);
        let joined = self
            .0
            .client
            .call(ops::join_community(&community, &query, &request))
            .await?;
        self.hold_membership(joined.record);
        self.write(|store| store.ingest(joined.included, Some(since)));
        Ok(())
    }

    /// Makes a community named `name`, which the deployment joins the caller to and gives its
    /// first channels, with it whole beside it. The deployment tells of the membership by event
    /// but not of the community, so both are held from the answer, the caller's membership from
    /// among the members it sideloads, which always holds it.
    pub async fn create_community(&self, name: String) -> Result<Community, Error> {
        let request = CommunityCreateRequest {
            name,
            icon: None,
            default_channel: None,
            suppress_join_messages: false,
        };
        let query = CreateCommunityQuery {
            include: Some(COMMUNITY_SIDELOADS.to_vec()),
        };
        let since = self.0.runtime.now_ms();
        let made = self
            .0
            .client
            .call(ops::create_community(&query, &request))
            .await?;
        self.note_community_read(made.id);
        let community = made.record;
        let mut included = made.included;
        let me = self.store().my_user_id();
        let mine = included
            .user_communities
            .iter()
            .flatten()
            .find(|membership| Some(membership.user) == me && membership.community == community.id)
            .cloned();
        included
            .communities
            .get_or_insert_with(Vec::new)
            .push(community.clone());
        self.write(|store| store.ingest(included, Some(since)));
        if let Some(membership) = mine {
            self.hold_membership(membership);
        }
        Ok(community)
    }

    fn hold_membership(&self, membership: UserCommunity) {
        self.write(|store| {
            store.apply_event(ServerEvent::UserCommunity(UserCommunityEvent::Create(
                membership,
            )))
        });
    }

    /// The community invite a registration invite carries, for someone signed in who opens its
    /// link: `None` for a plain registration invite, and for one that no longer works.
    pub async fn registration_community_invite(&self, code: &str) -> Result<Option<String>, Error> {
        let read = self
            .0
            .client
            .call(ops::get_registration_invite(
                &code.to_owned(),
                &GetRegistrationInviteQuery { include: None },
                &GetRegistrationInviteHeaders::default(),
            ))
            .await;
        match read {
            Ok(read) => Ok(read.data.community_invite),
            Err(error) if error.is(aspen_client_api::ProblemCode::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Reads the first page of a community's invites into the store, or, with `more`, the page
    /// after those held, by the cursor the last page gave; nothing when it gave none. Without
    /// Manage invites the deployment lists the caller's own alone, so a change of that
    /// permission calls for a read again.
    pub async fn load_invites(&self, community: CommunityId, more: bool) -> Result<(), Error> {
        let cursor = if more {
            match self.store().list_cursor(PagedList::Invites(community)) {
                Some(cursor) => Some(cursor.to_owned()),
                None => return Ok(()),
            }
        } else {
            None
        };
        let query = ListCommunityInvitesQuery {
            cursor,
            limit: Some(LIST_PAGE),
        };
        let page = self
            .0
            .client
            .call(ops::list_community_invites(&community, &query))
            .await?;
        self.write(|store| {
            if more {
                store.append_invites(community, page.data, page.next_cursor);
            } else {
                store.replace_invites(community, page.data, page.next_cursor);
            }
        });
        Ok(())
    }

    /// Makes an invite to `community` that ends at `expires_at` (`None` for never), with
    /// `custom_code` when given, which takes Manage invites; the deployment makes one otherwise.
    pub async fn create_invite(
        &self,
        community: CommunityId,
        expires_at: Option<DateTime<Utc>>,
        custom_code: Option<String>,
    ) -> Result<Invite, Error> {
        let request = InviteCreateRequest {
            custom_code,
            expires_at,
        };
        let invite = self
            .0
            .client
            .call(ops::create_invite(&community, &request))
            .await?;
        self.write(|store| store.upsert_invite(invite.clone()));
        Ok(invite)
    }

    /// Gives an invite a new end, `None` for never.
    pub async fn update_invite(
        &self,
        code: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<Invite, Error> {
        let request = InviteUpdateRequest {
            expires_at: Some(expires_at),
        };
        let invite = self
            .0
            .client
            .call(ops::update_invite(&code.to_owned(), &request))
            .await?;
        self.write(|store| store.upsert_invite(invite.clone()));
        Ok(invite)
    }

    /// What a community's invites are shared by: the deployment's web client, as its profile
    /// names it (`page`, the web client serving the page in a browser, where the profile cannot
    /// be read), and its name among deployments as the bootstrap read it, which a link names
    /// with `?at=` (none where it takes no part in federation, or before a bootstrap has said).
    /// It is the name [`Sync::home_names`] knows the home by, so this client opens the invites
    /// it shares itself.
    pub async fn invite_links(&self, page: Option<String>) -> InviteLinks {
        let profile = self.0.client.deployment_profile().await;
        InviteLinks {
            base: share_base(profile.ok().map(|profile| profile.web_client_url), page),
            domain: self.0.state.borrow().federation_domain.clone(),
        }
    }

    pub async fn revoke_invite(&self, code: &str) -> Result<(), Error> {
        self.0
            .client
            .call(ops::revoke_invite(&code.to_owned()))
            .await?;
        self.write(|store| store.remove_invite(code));
        Ok(())
    }
}
