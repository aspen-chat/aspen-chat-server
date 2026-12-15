//! The Administration Dashboard's calls, as the TypeScript client's `AdminApi` makes them. Its
//! reads are the deployment's answer of the moment rather than records the store keeps: the
//! dashboard holds each while it shows it. What they name that every view draws the same way
//! (people, a DM's channel) is put in the store, so names and cards read as elsewhere.

use super::Sync;
use crate::admin::{OffsetPage, REPORT_PAGE, joined_cases};
use crate::net::Error;
use aspen_client_api::operations::{
    self as ops, GetReportContextQuery, ListCommunitiesQuery, ListReportCasesQuery,
    ListUserDmsQuery, ListUsersQuery, ReadModerationLogQuery,
};
use aspen_client_api::{
    AdminAccess, AdminCommunityEntry, AdminOverview, AdminUserBan, AdminUserEntry, CommunityReach,
    CommunityTakedown, CommunityTakedownRequest, DeploymentRoleOrderRequest, Included,
    ModerationEntry, ProblemCode, ReportCaseList, ReportCategoryOrder, ReportContext, ReportCounts,
    ReportResolutionRequest, ReportStatus, UserBanOutcome, UserBanRequest,
};
use aspen_wire::message_enum::request::{ReportCategoryCreateRequest, ReportCategoryUpdateRequest};
use aspen_wire::message_enum::{Attachment, Channel, DeploymentRole, ReportCategory, User};
use aspen_wire::{
    CommunityId, DeploymentRoleId, MessageId, ReportCaseId, ReportCategoryId, UserId,
};

/// What a directory asks for: a page of its rows, searched by name, in an order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DirectoryQuery {
    /// Only those whose names contain this, ignoring case; nothing narrows when it is blank.
    pub name: String,
    /// The order, as the server names it; the server's own when `None`.
    pub sort: Option<String>,
    pub offset: i64,
    /// How many rows the page shows; one more is asked for, to know whether another follows.
    pub size: i64,
}

impl DirectoryQuery {
    fn name(&self) -> Option<String> {
        let name = self.name.trim();
        (!name.is_empty()).then(|| name.to_owned())
    }

    fn offset(&self) -> Option<i64> {
        (self.offset > 0).then_some(self.offset)
    }
}

/// A page of a log read by cursor: its entries, and the cursor of the page after it, `None` on
/// the last.
#[derive(Debug, Clone, PartialEq)]
pub struct CursorPage<T> {
    pub data: Vec<T>,
    pub next_cursor: Option<String>,
}

impl Sync {
    /// How many report cases await review, read when first needed by a reviewer and kept from
    /// then on by `reportsChanged` (`useOpenReports`). Reads once while none is held; a read that
    /// fails is asked again by the next view that needs it.
    pub fn ensure_open_reports(&self) {
        let reviewer = self.store().deployment_permissions().any(|permission| {
            permission == aspen_wire::deployment::DeploymentPermission::ReviewReports
        });
        if !reviewer || self.store().open_reports().is_some() {
            return;
        }
        if std::mem::replace(&mut self.0.state.borrow_mut().report_counts_load, true) {
            return;
        }
        let generation = self.0.state.borrow().generation;
        let sync = self.clone();
        self.spawn(async move {
            let read = sync.0.client.call(ops::get_report_counts()).await;
            sync.0.state.borrow_mut().report_counts_load = false;
            if !sync.current(generation) {
                return;
            }
            match read {
                // An event since the read was sent holds the newer count.
                Ok(counts) => sync.write(|store| {
                    if store.open_reports().is_none() {
                        store.set_open_reports(counts.open);
                    }
                }),
                Err(error) => log::info!("reading the open report count failed: {error}"),
            }
        });
    }

    /// The deployment's totals. Takes View dashboard.
    pub async fn admin_overview(&self) -> Result<AdminOverview, Error> {
        self.0.client.call(ops::get_overview()).await
    }

    /// A page of the deployment's users, searched and sorted; with `banned`, only those banned
    /// from it now.
    pub async fn admin_users(
        &self,
        query: &DirectoryQuery,
        banned: bool,
    ) -> Result<OffsetPage<AdminUserEntry>, Error> {
        let asked = ListUsersQuery {
            filter_name: query.name(),
            filter_banned: banned.then_some(true),
            sort: query.sort.clone(),
            offset: query.offset(),
            limit: Some(query.size + 1),
        };
        let page = self.0.client.call(ops::list_users(&asked)).await?;
        Ok(OffsetPage::of(page.data, query.size))
    }

    /// A page of the deployment's communities, searched and sorted.
    pub async fn admin_communities(
        &self,
        query: &DirectoryQuery,
    ) -> Result<OffsetPage<AdminCommunityEntry>, Error> {
        let asked = ListCommunitiesQuery {
            filter_name: query.name(),
            sort: query.sort.clone(),
            offset: query.offset(),
            limit: Some(query.size + 1),
        };
        let page = self.0.client.call(ops::list_communities(&asked)).await?;
        Ok(OffsetPage::of(page.data, query.size))
    }

    /// How many a community's takedown reaches: its members, and those of them a ban by the
    /// caller would. Takes Moderate any community.
    pub async fn community_reach(&self, community: CommunityId) -> Result<CommunityReach, Error> {
        self.0
            .client
            .call(ops::get_community_reach(&community))
            .await
    }

    /// Takes a community down: deleted for everyone, what it held hidden or erased, and its
    /// members banned when asked. A community whose events the caller does not read is let go of
    /// here, as its deletion event would. Takes Moderate any community, and Ban users to ban.
    pub async fn take_down_community(
        &self,
        community: CommunityId,
        request: &CommunityTakedownRequest,
    ) -> Result<CommunityTakedown, Error> {
        let outcome = self
            .0
            .client
            .call(ops::take_down_community(&community, request))
            .await?;
        self.write(|store| {
            if !store.is_member(community) {
                store.forget_taken_down(community);
            }
        });
        Ok(outcome)
    }

    /// Bans someone from the deployment: their sign-ins end, and they cannot sign in until the
    /// ban ends or is lifted. Takes Ban users.
    pub async fn ban_user(
        &self,
        user: UserId,
        request: &UserBanRequest,
    ) -> Result<UserBanOutcome, Error> {
        self.0.client.call(ops::ban_user(&user, request)).await
    }

    /// The ban from the deployment standing on someone; `None` for none. Takes Ban users.
    pub async fn user_ban(&self, user: UserId) -> Result<Option<AdminUserBan>, Error> {
        match self.0.client.call(ops::read_user_ban(&user)).await {
            Ok(ban) => Ok(Some(ban)),
            Err(error) if error.is(ProblemCode::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Lifts a ban from the deployment. Takes Ban users.
    pub async fn lift_user_ban(&self, user: UserId) -> Result<(), Error> {
        self.0.client.call(ops::lift_ban(&user)).await
    }

    /// Someone's DMs, the most recently active first, a page at a time, for a moderator to open:
    /// the page `cursor` asks for, or the first. Each is put in the store with its people asked
    /// for, so it is named as any DM is and opens as one. Listing them is written to the
    /// moderation log. Takes Moderate any community.
    pub async fn user_dms(
        &self,
        user: UserId,
        cursor: Option<String>,
    ) -> Result<CursorPage<Channel>, Error> {
        let since = self.0.runtime.now_ms();
        let query = ListUserDmsQuery {
            cursor,
            limit: None,
        };
        let page = self
            .0
            .client
            .call(ops::list_user_dms(&user, &query))
            .await?;
        let people: Vec<UserId> = page
            .data
            .iter()
            .flat_map(|dm| dm.recipients.iter().copied())
            .collect();
        self.write(|store| {
            store.ingest(
                Included {
                    channels: Some(page.data.clone()),
                    ..Default::default()
                },
                Some(since),
            )
        });
        for person in people {
            self.ensure_user(person);
        }
        Ok(CursorPage {
            data: page.data,
            next_cursor: page.next_cursor,
        })
    }

    /// The deployment's roles, lowest first.
    pub async fn deployment_roles(&self) -> Result<Vec<DeploymentRole>, Error> {
        Ok(self.0.client.call(ops::list_deployment_roles()).await?.data)
    }

    /// The caller's deployment permissions and roles, and which permissions include others.
    /// What they hold is also the store's, which is kept current from here too.
    pub async fn deployment_access(&self) -> Result<AdminAccess, Error> {
        let access = self.0.client.call(ops::get_admin_access()).await?;
        self.write(|store| store.set_deployment_permissions(&access.permissions));
        Ok(access)
    }

    /// Makes a deployment role below the caller's highest. Takes Manage deployment roles.
    pub async fn create_deployment_role(
        &self,
        request: &aspen_wire::message_enum::request::DeploymentRoleCreateRequest,
    ) -> Result<DeploymentRole, Error> {
        self.0
            .client
            .call(ops::create_deployment_role(request))
            .await
    }

    /// Changes a deployment role, as a merge patch. Takes Manage deployment roles.
    pub async fn update_deployment_role(
        &self,
        role: DeploymentRoleId,
        patch: &aspen_wire::message_enum::request::DeploymentRoleUpdateRequest,
    ) -> Result<DeploymentRole, Error> {
        self.0
            .client
            .call(ops::update_deployment_role(&role, patch))
            .await
    }

    /// Deletes a deployment role. Takes Manage deployment roles.
    pub async fn delete_deployment_role(&self, role: DeploymentRoleId) -> Result<(), Error> {
        self.0.client.call(ops::delete_deployment_role(&role)).await
    }

    /// Puts the roles below the caller's highest in `roles`' order, lowest first, answering
    /// every role in its new place. Takes Manage deployment roles.
    pub async fn reorder_deployment_roles(
        &self,
        roles: Vec<DeploymentRoleId>,
    ) -> Result<Vec<DeploymentRole>, Error> {
        let request = DeploymentRoleOrderRequest { roles };
        Ok(self
            .0
            .client
            .call(ops::reorder_deployment_roles(&request))
            .await?
            .data)
    }

    /// Gives someone a deployment role, or takes it from them. Takes Manage deployment roles.
    pub async fn set_user_deployment_role(
        &self,
        user: UserId,
        role: DeploymentRoleId,
        held: bool,
    ) -> Result<(), Error> {
        let call = if held {
            ops::add_user_deployment_role(&user, &role)
        } else {
            ops::remove_user_deployment_role(&user, &role)
        };
        self.0.client.call(call).await
    }

    /// A page of the moderation log, newest first: the one `cursor` asks for, or the first. The
    /// people it names are asked for, so they are drawn by name. Takes View dashboard.
    pub async fn moderation_log(
        &self,
        cursor: Option<String>,
    ) -> Result<CursorPage<ModerationEntry>, Error> {
        let query = ReadModerationLogQuery {
            cursor,
            limit: None,
        };
        let page = self.0.client.call(ops::read_moderation_log(&query)).await?;
        let mut people = Vec::new();
        for entry in &page.data {
            people.extend(entry.actor);
            people.extend(entry.details.user);
            people.extend(entry.details.message.as_ref().map(|message| message.author));
            if let Some(channel) = &entry.details.channel {
                people.extend(channel.recipients.iter().copied());
            }
        }
        for person in people {
            self.ensure_user(person);
        }
        Ok(CursorPage {
            data: page.data,
            next_cursor: page.next_cursor,
        })
    }

    /// The people and files a review names, held as every view draws them, but for what the
    /// stream changed since `since`.
    fn put_reviewed(&self, users: &[User], attachments: &[Attachment], since: i64) {
        self.write(|store| {
            store.ingest(
                Included {
                    users: Some(users.to_vec()),
                    attachments: Some(attachments.to_vec()),
                    ..Default::default()
                },
                Some(since),
            )
        });
    }

    /// The first `pages` pages of the cases in `status`, as one, or as many as there are. The
    /// list's `next_cursor` says whether a page follows them. Takes Review reports.
    pub async fn report_cases(
        &self,
        status: ReportStatus,
        pages: usize,
    ) -> Result<ReportCaseList, Error> {
        let since = self.0.runtime.now_ms();
        let page = |cursor: Option<String>| {
            ops::list_report_cases(&ListReportCasesQuery {
                filter_status: Some(status),
                cursor,
                limit: Some(REPORT_PAGE),
            })
        };
        let mut list = self.0.client.call(page(None)).await?;
        for _ in 1..pages {
            let Some(cursor) = list.next_cursor.clone() else {
                break;
            };
            let next = self.0.client.call(page(Some(cursor))).await?;
            list = joined_cases(list, next);
        }
        self.put_reviewed(&list.users, &list.attachments, since);
        Ok(list)
    }

    /// How many cases are open, and how many dismissed. Takes Review reports.
    pub async fn report_counts(&self) -> Result<ReportCounts, Error> {
        self.0.client.call(ops::get_report_counts()).await
    }

    /// The messages around a case's reported message, or before or after one of them. The
    /// deployment logs the read of a DM's. Takes Review reports.
    pub async fn report_context(
        &self,
        case: ReportCaseId,
        before: Option<MessageId>,
        after: Option<MessageId>,
    ) -> Result<ReportContext, Error> {
        let since = self.0.runtime.now_ms();
        let context = self
            .0
            .client
            .call(ops::get_report_context(
                &case,
                &GetReportContextQuery { before, after },
            ))
            .await?;
        self.put_reviewed(&context.users, &context.attachments, since);
        Ok(context)
    }

    /// Dismisses an open case, or restores a dismissed one to review. Takes Review reports, and
    /// a case the caller may act on.
    pub async fn set_report_case_dismissed(
        &self,
        case: ReportCaseId,
        dismissed: bool,
    ) -> Result<(), Error> {
        if dismissed {
            self.0.client.call(ops::dismiss_report_case(&case)).await?;
            Ok(())
        } else {
            self.0.client.call(ops::restore_report_case(&case)).await
        }
    }

    /// Resolves an open case with what `request` asks for, each action taking its own
    /// permission.
    pub async fn resolve_report_case(
        &self,
        case: ReportCaseId,
        request: &ReportResolutionRequest,
    ) -> Result<(), Error> {
        self.0
            .client
            .call(ops::resolve_report_case(&case, request))
            .await?;
        Ok(())
    }

    /// Every report category, hidden ones too, in the order they are offered. Takes Manage report
    /// categories or Review reports.
    pub async fn all_report_categories(&self) -> Result<Vec<ReportCategory>, Error> {
        Ok(self
            .0
            .client
            .call(ops::list_all_report_categories())
            .await?
            .data)
    }

    /// Adds a category of the deployment's own, offered after the others it added. Takes Manage
    /// report categories, as each of the category writes below does.
    pub async fn create_report_category(
        &self,
        request: &ReportCategoryCreateRequest,
    ) -> Result<ReportCategory, Error> {
        self.0
            .client
            .call(ops::create_report_category(request))
            .await
    }

    /// Renames, describes, hides, or shows a category; a built-in one may only be hidden or
    /// shown.
    pub async fn update_report_category(
        &self,
        category: ReportCategoryId,
        request: &ReportCategoryUpdateRequest,
    ) -> Result<ReportCategory, Error> {
        self.0
            .client
            .call(ops::update_report_category(&category, request))
            .await
    }

    /// Puts the deployment's own categories in `order`.
    pub async fn order_report_categories(&self, order: Vec<ReportCategoryId>) -> Result<(), Error> {
        self.0
            .client
            .call(ops::order_report_categories(&ReportCategoryOrder {
                categories: order,
            }))
            .await
    }
}
