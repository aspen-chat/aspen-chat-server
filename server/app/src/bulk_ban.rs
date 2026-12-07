//! Bulk bans: banning, in one go, the accounts a window of join times picks, from a community
//! (by holders of Ban members) or from the whole deployment (by holders of Ban users). A raid
//! is many accounts that joined within minutes of each other, which a moderator would
//! otherwise ban one by one.
//!
//! The moderator first reads whom a window picks, a page at a time
//! ([`community_candidates`], [`deployment_candidates`]): a community's members who joined in
//! it, or the accounts made on this deployment in it (foreign users counted from when they
//! first arrived), each with the reason a ban by the moderator would pass over them, as a ban of
//! that one person would refuse them. They then ask for the bans of the accounts they kept, at
//! most [`MAX_ACCOUNTS`], with the reason, end, and deletion window a ban of one person takes
//! ([`ban_in_community`], [`ban_from_deployment`]). The request saves a `bulkBan` job ([`step`])
//! in its transaction, which bans [`BATCH`] of them a step, each exactly as a ban of one person
//! bans them (`ban::ban_with`, `user_ban::ban_one`) in a savepoint of its own, passing over
//! whom that ban would refuse and whoever is banned already. The banner's authority is read
//! again each step; once they may no longer ban as they asked, the job stops.
//!
//! Its progress is a `bulk_ban` row, which each step adds its counts to in its own transaction
//! and publishes as `bulkBanChanged` to the banner alone: as it is asked for, after each step,
//! and as it ends. The banner's apps follow it by that event, and read it by [`read`]. See
//! `docs/architecture/roles-and-permissions/bulk-bans.md`.

use crate::ban::{BanRequest, BanTarget, Ranking, ranking, validate};
use crate::context::GlobalServerContext;
use crate::cursor::{List, Paged};
use crate::deployment::{DeploymentAccess, DeploymentPermission, deployment_access};
use crate::events::{EventScope, Publishing, publish_event};
use crate::jobs::{Claimed, JobClass, JobKind, NewJob, Outcome, checkpoint};
use crate::permissions::{CommunityAccess, Permissions, require_member};
use crate::t;
use crate::user_ban::UserBanned;
use crate::{CommunityId, UserId};
use aspen_schema::bulk_ban;
use aspen_wire::BulkBanId;
use aspen_wire::bulk_ban::{BulkBan, BulkBanCandidate, BulkBanSkip, BulkBanStatus};
use aspen_wire::message_enum::server_event::ServerEvent;
use chrono::{DateTime, Utc};
use diesel::sql_types::{
    Array, BigInt, Bool, Integer, Nullable, Text, Timestamptz, Uuid as PgUuid,
};
use diesel::{
    ExpressionMethods, Insertable, QueryDsl, Queryable, QueryableByName, Selectable,
    SelectableHelper,
};
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// The most accounts one bulk ban names.
pub const MAX_ACCOUNTS: usize = 1000;
/// How many accounts one step of the job bans: each ban is a few statements and an event or
/// two of its own.
const BATCH: usize = 50;

/// A window of join times: from `from`, until just before `until`, or until now without one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub from: DateTime<Utc>,
    pub until: Option<DateTime<Utc>>,
}

impl Window {
    fn validate(&self) -> crate::Result<()> {
        match self.until {
            Some(until) if until <= self.from => {
                Err(crate::Error::Validation(t!("bulkBanWindowEmpty")))
            }
            _ => Ok(()),
        }
    }
}

/// What a bulk ban asks for: the accounts, and the reason, end, and deletion window each ban
/// takes, as a ban of one person takes them.
#[derive(Debug, Clone, Default)]
pub struct BulkBanRequest {
    pub users: Vec<UserId>,
    pub ban: BanRequest,
}

/// Where a candidate stands in a window's order, the columns it is read by: when they joined,
/// in microseconds since the epoch, and who. The preview's cursor.
#[derive(Serialize, Deserialize)]
struct CandidatePosition(i64, UserId);

/// The place `cursor` holds in `list`, or the window's start when there is none.
fn position_after(
    list: List,
    cursor: Option<&str>,
    window: &Window,
) -> crate::Result<(DateTime<Utc>, uuid::Uuid)> {
    match cursor {
        Some(cursor) => {
            let CandidatePosition(micros, user) = crate::cursor::decode(list, cursor)?;
            Ok((crate::cursor::instant(micros)?, user.0))
        }
        // Every id is above the nil one, so the first page starts at the window's first instant.
        None => Ok((window.from, uuid::Uuid::nil())),
    }
}

fn page_of(list: List, rows: Vec<BulkBanCandidate>) -> Paged<BulkBanCandidate> {
    crate::cursor::cut(list, rows, crate::LIST_PAGE as usize, |last| {
        CandidatePosition(last.joined_at.timestamp_micros(), last.user)
    })
}

#[derive(QueryableByName)]
struct Member {
    #[diesel(sql_type = PgUuid)]
    user: UserId,
    #[diesel(sql_type = Timestamptz)]
    joined_at: DateTime<Utc>,
    #[diesel(sql_type = Bool)]
    owner: bool,
    #[diesel(sql_type = Bool)]
    system: bool,
    #[diesel(sql_type = Bool)]
    banned: bool,
    #[diesel(sql_type = Integer)]
    role_rank: i32,
    #[diesel(sql_type = Integer)]
    deployment_rank: i32,
}

/// The highest position among the roles the `cu` membership in a query holds, everyone's
/// included, as `CommunityAccess::role_rank` reckons it for someone not the owner.
const ROLE_RANK_SQL: &str = r#"COALESCE((SELECT max(r.position) FROM community_role r
    WHERE r.community = cu.community AND r.deleted_at IS NULL
    AND (r.everyone OR r.id IN (SELECT m.role FROM community_member_role m
        WHERE m.community = cu.community AND m."user" = cu."user"))), 0)"#;

/// Why a ban by `access` would pass over `member`, as `ban::ban_with` would refuse them or as
/// a bulk ban leaves them: `banner_rank` is the banner's deployment rank, which a ban that is
/// moderation must be above.
fn community_skip(
    access: &CommunityAccess,
    banner_rank: i32,
    member: &Member,
) -> Option<BulkBanSkip> {
    if member.user == access.user {
        return Some(BulkBanSkip::Caller);
    }
    let target = BanTarget {
        owner: member.owner,
        role_rank: Some(member.role_rank),
    };
    // Whether the deletion window is moderation is not known before it is chosen; the job
    // passes over whoever its ban then refuses.
    let ban_moderated = match ranking(access, target, false) {
        Ranking::Owner => return Some(BulkBanSkip::Owner),
        Ranking::Outranked => return Some(BulkBanSkip::Outranks),
        Ranking::Allowed { ban_moderated, .. } => ban_moderated,
    };
    if member.system {
        Some(BulkBanSkip::SystemAccount)
    } else if member.banned {
        Some(BulkBanSkip::AlreadyBanned)
    } else if ban_moderated && member.deployment_rank >= banner_rank {
        Some(BulkBanSkip::Outranks)
    } else {
        None
    }
}

/// A page of the members of `community` who joined in `window`, earliest first, after the
/// place `cursor` holds when given, which is the `next_cursor` of the page before. Takes Ban
/// members.
pub async fn community_candidates(
    state: &GlobalServerContext,
    caller: UserId,
    community: CommunityId,
    window: Window,
    cursor: Option<&str>,
) -> crate::Result<Paged<BulkBanCandidate>> {
    window.validate()?;
    let after = position_after(List::CommunityBulkBanCandidates, cursor, &window)?;
    let mut conn = state.connection_pool.get().await?;
    let access = require_member(conn.as_mut(), caller, community).await?;
    access.require(Permissions::BAN_MEMBERS)?;
    let banner_rank = if access.moderator {
        deployment_access(conn.as_mut(), caller).await?.rank()
    } else {
        0
    };
    community_page(conn.as_mut(), &access, banner_rank, window, after).await
}

/// One page of the members of `access`'s community who joined in `window`, after `after`, for
/// a banner of deployment rank `banner_rank`.
async fn community_page(
    conn: &mut AsyncPgConnection,
    access: &CommunityAccess,
    banner_rank: i32,
    window: Window,
    (after_at, after_user): (DateTime<Utc>, uuid::Uuid),
) -> crate::Result<Paged<BulkBanCandidate>> {
    // `community_user_by_joined` walks the window in order; each row's ranks are bounded
    // lookups of its own roles and deployment roles.
    let members: Vec<Member> = diesel::sql_query(format!(
        r#"SELECT cu."user", cu.joined_at, c.owner IS NOT DISTINCT FROM cu."user" AS owner,
                  "user".system,
                  EXISTS (SELECT 1 FROM community_ban b
                          WHERE b.community = cu.community AND b."user" = cu."user"
                          AND (b.until IS NULL OR b.until > now())) AS banned,
                  {ROLE_RANK_SQL} AS role_rank,
                  {deployment_rank} AS deployment_rank
           FROM community_user cu
           JOIN community c ON c.id = cu.community
           JOIN "user" ON "user".id = cu."user"
           WHERE cu.community = $1 AND "user".deleted_at IS NULL
             AND cu.joined_at >= $2 AND cu.joined_at < COALESCE($3, 'infinity'::timestamptz)
             AND (cu.joined_at, cu."user") > ($4, $5)
           ORDER BY cu.joined_at, cu."user"
           LIMIT $6"#,
        deployment_rank = crate::deployment::RANK_SQL,
    ))
    .bind::<PgUuid, _>(access.community.0)
    .bind::<Timestamptz, _>(window.from)
    .bind::<Nullable<Timestamptz>, _>(window.until)
    .bind::<Timestamptz, _>(after_at)
    .bind::<PgUuid, _>(after_user)
    .bind::<BigInt, _>(crate::LIST_PAGE + 1)
    .load(conn)
    .await?;
    let rows = members
        .iter()
        .map(|member| BulkBanCandidate {
            user: member.user,
            joined_at: member.joined_at,
            skip: community_skip(access, banner_rank, member),
        })
        .collect();
    Ok(page_of(List::CommunityBulkBanCandidates, rows))
}

#[derive(QueryableByName)]
struct Account {
    #[diesel(sql_type = PgUuid)]
    user: UserId,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<Text>)]
    skip: Option<BulkBanSkip>,
}

/// A page of the accounts made on this deployment in `window`, foreign users' from when they
/// first arrived, earliest first, after the place `cursor` holds when given. People only: a
/// bot is shut out with its banned owner (`user_ban::shut_out`). Takes Ban users.
pub async fn deployment_candidates(
    state: &GlobalServerContext,
    access: &DeploymentAccess,
    window: Window,
    cursor: Option<&str>,
) -> crate::Result<Paged<BulkBanCandidate>> {
    access.require(DeploymentPermission::BanUsers)?;
    window.validate()?;
    let after = position_after(List::DeploymentBulkBanCandidates, cursor, &window)?;
    let mut conn = state.connection_pool.get().await?;
    deployment_page(conn.as_mut(), access, window, after).await
}

/// One page of the accounts made in `window`, after `after`, for a ban by `access`.
async fn deployment_page(
    conn: &mut AsyncPgConnection,
    access: &DeploymentAccess,
    window: Window,
    (after_at, after_user): (DateTime<Utc>, uuid::Uuid),
) -> crate::Result<Paged<BulkBanCandidate>> {
    // `user_created` walks the window in order; it leaves out the system account, as the
    // statement does.
    let accounts: Vec<Account> = diesel::sql_query(format!(
        r#"SELECT "user".id AS "user", "user".created_at, {skip} AS skip
           FROM "user"
           WHERE NOT "user".system AND "user".deleted_at IS NULL AND NOT "user".bot
             AND "user".created_at >= $3
             AND "user".created_at < COALESCE($4, 'infinity'::timestamptz)
             AND ("user".created_at, "user".id) > ($5, $6)
           ORDER BY "user".created_at, "user".id
           LIMIT $7"#,
        skip = crate::user_ban::skip_sql("$1", "$2"),
    ))
    .bind::<PgUuid, _>(access.user.0)
    .bind::<Integer, _>(access.rank())
    .bind::<Timestamptz, _>(window.from)
    .bind::<Nullable<Timestamptz>, _>(window.until)
    .bind::<Timestamptz, _>(after_at)
    .bind::<PgUuid, _>(after_user)
    .bind::<BigInt, _>(crate::LIST_PAGE + 1)
    .load(conn)
    .await?;
    let rows = accounts
        .into_iter()
        .map(|account| BulkBanCandidate {
            user: account.user,
            joined_at: account.created_at,
            skip: account.skip,
        })
        .collect();
    Ok(page_of(List::DeploymentBulkBanCandidates, rows))
}

/// How long a bulk ban can be read after it was asked for, once its job is gone; swept by
/// `sweepExpired` after it.
pub const KEPT_DAYS: i32 = 7;

/// The job's payload, fixed when the bulk ban was asked for.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Job {
    /// The `bulk_ban` row it keeps up to date, by whose id the job is keyed.
    id: BulkBanId,
    /// The community banned from; `None` for the deployment.
    community: Option<CommunityId>,
    /// Who asked for it, whose authority each step reads again.
    by: UserId,
    users: Vec<UserId>,
    reason: Option<String>,
    /// When each ban ends, the same moment for everyone, fixed when it was asked for.
    until: Option<DateTime<Utc>>,
    delete_messages_seconds: Option<u32>,
}

/// How far the job has come: how many of the payload's `users`, in order. What became of them
/// is counted on its `bulk_ban` row.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    next: usize,
}

#[derive(Debug, Clone, Queryable, QueryableByName, Selectable, Insertable)]
#[diesel(table_name = bulk_ban)]
#[diesel(check_for_backend(diesel::pg::Pg))]
struct BulkBanRow {
    id: BulkBanId,
    banned_by: UserId,
    community: Option<CommunityId>,
    total: i32,
    banned: i32,
    skipped: i32,
    deleted_messages: i32,
    status: BulkBanStatus,
}

impl From<BulkBanRow> for BulkBan {
    fn from(row: BulkBanRow) -> Self {
        let count = |n: i32| u32::try_from(n).unwrap_or(0);
        BulkBan {
            id: row.id,
            community: row.community,
            total: count(row.total),
            banned: count(row.banned),
            skipped: count(row.skipped),
            deleted_messages: count(row.deleted_messages),
            status: row.status,
        }
    }
}

/// What one step adds to its bulk ban's counts.
#[derive(Debug, Clone, Copy, Default)]
struct Counted {
    banned: i32,
    skipped: i32,
    deleted_messages: i32,
}

fn count(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

impl Job {
    /// Adds `counted` to the bulk ban's row, setting its status to `ended`, or `running` while it
    /// goes on (as it does again once an operator retries one that failed), and announces the
    /// row as it then stands to the banner, on `conn`.
    async fn record(
        &self,
        state: &impl Publishing,
        conn: &mut AsyncPgConnection,
        counted: Counted,
        ended: Option<BulkBanStatus>,
    ) -> crate::Result<BulkBan> {
        let row: BulkBanRow = diesel::sql_query(
            "UPDATE bulk_ban SET banned = banned + $2, skipped = skipped + $3, \
             deleted_messages = deleted_messages + $4, status = $5 \
             WHERE id = $1 \
             RETURNING id, banned_by, community, total, banned, skipped, deleted_messages, status",
        )
        .bind::<PgUuid, _>(self.id.0)
        .bind::<Integer, _>(counted.banned)
        .bind::<Integer, _>(counted.skipped)
        .bind::<Integer, _>(counted.deleted_messages)
        .bind::<Text, _>(ended.unwrap_or(BulkBanStatus::Running))
        .get_result(conn)
        .await?;
        let record = BulkBan::from(row);
        publish_event(
            state,
            conn,
            EventScope::User(self.by),
            &ServerEvent::BulkBanChanged {
                bulk_ban: record.clone(),
            },
        )
        .await?;
        Ok(record)
    }
}

/// What a bulk ban asks for, checked: the accounts, each once in the order first named, and
/// each ban's reason and end.
struct Validated {
    users: Vec<UserId>,
    reason: Option<String>,
    until: Option<DateTime<Utc>>,
}

/// `request` checked, refusing no accounts or more than [`MAX_ACCOUNTS`].
fn validated(request: &BulkBanRequest) -> crate::Result<Validated> {
    let mut seen = HashSet::new();
    let users: Vec<UserId> = request
        .users
        .iter()
        .copied()
        .filter(|user| seen.insert(*user))
        .collect();
    if users.is_empty() {
        return Err(crate::Error::Validation(t!("bulkBanNoAccounts")));
    }
    if users.len() > MAX_ACCOUNTS {
        return Err(crate::Error::Validation(t!(
            "bulkBanTooMany",
            max = MAX_ACCOUNTS
        )));
    }
    let (reason, until) = validate(&request.ban)?;
    Ok(Validated {
        users,
        reason,
        until,
    })
}

/// Saves `job`'s bulk ban and the job that carries it out, and announces it to its banner, in
/// the caller's transaction.
async fn start(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    job: Job,
) -> crate::Result<BulkBan> {
    let row = BulkBanRow {
        id: job.id,
        banned_by: job.by,
        community: job.community,
        total: count(job.users.len()),
        banned: 0,
        skipped: 0,
        deleted_messages: 0,
        status: BulkBanStatus::Running,
    };
    diesel::insert_into(bulk_ban::table)
        .values(&row)
        .execute(conn)
        .await?;
    crate::jobs::enqueue(
        conn,
        NewJob::new(JobKind::BulkBan, JobClass::Interactive, &job)?.keyed(job.id.0.to_string()),
    )
    .await?;
    let record = BulkBan::from(row);
    publish_event(
        state,
        conn,
        EventScope::User(job.by),
        &ServerEvent::BulkBanChanged {
            bulk_ban: record.clone(),
        },
    )
    .await?;
    Ok(record)
}

/// The bulk ban `id`, as it stands, for the one who asked for it; not found for anyone else,
/// and a week after it was asked for, once it has ended.
pub async fn read(
    state: &GlobalServerContext,
    caller: UserId,
    id: BulkBanId,
) -> crate::Result<BulkBan> {
    let mut conn = state.connection_pool.get().await?;
    let row: BulkBanRow = bulk_ban::table
        .select(BulkBanRow::as_select())
        .filter(bulk_ban::id.eq(id))
        .filter(bulk_ban::banned_by.eq(caller))
        .first(conn.as_mut())
        .await?;
    Ok(row.into())
}

/// Bans from `community` the accounts `request` names, as a ban of each one person would,
/// by a job that starts at once; answers the bulk ban as it begins. Takes Ban members, and
/// Manage messages besides for a deletion window, as a ban of one person does.
pub async fn ban_in_community(
    state: &GlobalServerContext,
    caller: UserId,
    community: CommunityId,
    request: &BulkBanRequest,
) -> crate::Result<BulkBan> {
    let Validated {
        users,
        reason,
        until,
    } = validated(request)?;
    let delete_messages_seconds = request.ban.delete_messages_seconds;
    let mut conn = state.connection_pool.get().await?;
    let record = conn
        .transaction(|conn| {
            async move {
                let access = require_member(conn.as_mut(), caller, community).await?;
                access.require(Permissions::BAN_MEMBERS)?;
                if delete_messages_seconds.is_some() {
                    access.require(Permissions::MANAGE_MESSAGES)?;
                }
                let job = Job {
                    id: BulkBanId::new(),
                    community: Some(community),
                    by: caller,
                    users,
                    reason,
                    until,
                    delete_messages_seconds,
                };
                start(state, conn.as_mut(), job).await
            }
            .scope_boxed()
        })
        .await?;
    crate::jobs::wake(state).await;
    Ok(record)
}

/// Bans from the deployment the accounts `request` names, as a ban of each one person would,
/// by a job that starts at once; answers the bulk ban as it begins. Takes Ban users, and Remove
/// content besides for a deletion window, as a ban of one person does.
pub async fn ban_from_deployment(
    state: &GlobalServerContext,
    access: &DeploymentAccess,
    request: &BulkBanRequest,
) -> crate::Result<BulkBan> {
    access.require(DeploymentPermission::BanUsers)?;
    if request.ban.delete_messages_seconds.is_some() {
        access.require(DeploymentPermission::RemoveContent)?;
    }
    let Validated {
        users,
        reason,
        until,
    } = validated(request)?;
    let job = Job {
        id: BulkBanId::new(),
        community: None,
        by: access.user,
        users,
        reason,
        until,
        delete_messages_seconds: request.ban.delete_messages_seconds,
    };
    let mut conn = state.connection_pool.get().await?;
    let record = conn
        .transaction(|conn| async move { start(state, conn.as_mut(), job).await }.scope_boxed())
        .await?;
    crate::jobs::wake(state).await;
    Ok(record)
}

/// One step of `bulkBan`, in a transaction of its own. A step that fails on the job's last
/// attempt tells the banner it was given up before the runner gives it up.
pub async fn step(state: &GlobalServerContext, job: &Claimed) -> crate::Result<Outcome> {
    let payload: Job = job.payload()?;
    let progress = job.progress::<Progress>()?.unwrap_or_default();
    let stepped = async {
        let mut conn = state.connection_pool.get().await?;
        conn.transaction(|conn| {
            let payload = &payload;
            async move {
                let (outcome, progress) = batch(state, conn.as_mut(), payload, progress).await?;
                if matches!(outcome, Outcome::Continue) {
                    checkpoint(conn.as_mut(), job.id, &progress).await?;
                }
                Ok(outcome)
            }
            .scope_boxed()
        })
        .await
    }
    .await;
    if stepped.is_err() && crate::jobs::last_attempt(job) {
        let told = async {
            let mut conn = state.connection_pool.get().await?;
            payload
                .record(
                    state,
                    conn.as_mut(),
                    Counted::default(),
                    Some(BulkBanStatus::Failed),
                )
                .await
        };
        if let Err(e) = told.await {
            tracing::warn!(bulk_ban = %payload.id.0, "could not tell a banner their bulk ban was given up: {e}");
        }
    }
    stepped
}

/// Bans the next [`BATCH`] accounts, each as a ban of one person bans them, in a savepoint of
/// its own, and counts and announces what became of them, on `conn`, inside the step's
/// transaction; or, when the banner may no longer ban as they asked, ends the bulk ban there,
/// counting those it had not come to as passed over. Answers what the step did and how far the
/// job has come, which the caller saves when it goes on.
async fn batch(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    payload: &Job,
    progress: Progress,
) -> crate::Result<(Outcome, Progress)> {
    let banner = match payload.community {
        Some(community) => community_banner(conn, payload, community)
            .await?
            .map(Banner::Community),
        None => deployment_banner(conn, payload)
            .await?
            .map(Banner::Deployment),
    };
    let Some(banner) = banner else {
        tracing::warn!(
            bulk_ban = %payload.id.0,
            banner = %payload.by.0,
            "a bulk ban's banner may no longer ban as it asked; its remaining accounts are not banned"
        );
        let remaining = Counted {
            skipped: count(payload.users.len().saturating_sub(progress.next)),
            ..Counted::default()
        };
        payload
            .record(state, conn, remaining, Some(BulkBanStatus::Stopped))
            .await?;
        let end = Progress {
            next: payload.users.len(),
        };
        return Ok((Outcome::Done, end));
    };
    let end = (progress.next + BATCH).min(payload.users.len());
    let accounts = &payload.users[progress.next..end];
    let to_ban = bannable(conn, payload, accounts).await?;
    let mut counted = Counted {
        skipped: count(accounts.len() - to_ban.len()),
        ..Counted::default()
    };
    for user in to_ban {
        // Each in a savepoint of its own: someone whose rank or account changed since the
        // request is passed over rather than failing the batch.
        let banned = conn
            .transaction(|conn| {
                let banner = &banner;
                async move { banner.ban(state, conn, payload, user).await }.scope_boxed()
            })
            .await;
        match banned {
            Ok(deleted_messages) => {
                counted.banned += 1;
                counted.deleted_messages += count(deleted_messages);
            }
            Err(e) if passed_over(&e) => counted.skipped += 1,
            Err(e) => return Err(e),
        }
    }
    let done = end >= payload.users.len();
    payload
        .record(state, conn, counted, done.then_some(BulkBanStatus::Done))
        .await?;
    let outcome = if done {
        Outcome::Done
    } else {
        Outcome::Continue
    };
    Ok((outcome, Progress { next: end }))
}

/// The banner's authority as a step reads it again.
enum Banner {
    Community(CommunityAccess),
    Deployment(DeploymentAccess),
}

impl Banner {
    /// Bans `user` as a ban of one person would, answering how many of their messages go with
    /// the ban.
    async fn ban(
        &self,
        state: &impl Publishing,
        conn: &mut AsyncPgConnection,
        payload: &Job,
        user: UserId,
    ) -> crate::Result<usize> {
        match self {
            Banner::Community(access) => Ok(crate::ban::ban_with(
                state,
                conn,
                access,
                user,
                payload.reason.clone(),
                payload.until,
                payload.delete_messages_seconds,
            )
            .await?
            .deleted_messages),
            Banner::Deployment(access) => {
                let mut outcome = UserBanned::default();
                crate::user_ban::ban_one(
                    state,
                    conn,
                    access,
                    user,
                    &payload.reason,
                    payload.until,
                    payload.delete_messages_seconds,
                    &mut outcome,
                )
                .await?;
                Ok(outcome.deleted_messages)
            }
        }
    }
}

/// Whether the banner's own account still stands: not deleted, and not banned from the
/// deployment, which ends every sign-in of theirs and so everything they were doing.
async fn banner_stands(conn: &mut AsyncPgConnection, banner: UserId) -> crate::Result<bool> {
    use aspen_schema::user;
    use diesel::{ExpressionMethods, OptionalExtension, QueryDsl};
    let standing: Option<bool> = user::table
        .select(crate::user_ban::banned())
        .filter(user::id.eq(banner))
        .filter(user::deleted_at.is_null())
        .first(conn)
        .await
        .optional()?;
    Ok(standing == Some(false))
}

/// The banner's access to `community`, while their account stands and they still hold Ban
/// members there (and Manage messages, for a deletion window); `None` once they do not, or the
/// community is gone, or they are no longer in it.
async fn community_banner(
    conn: &mut AsyncPgConnection,
    payload: &Job,
    community: CommunityId,
) -> crate::Result<Option<CommunityAccess>> {
    if !banner_stands(conn, payload.by).await? {
        return Ok(None);
    }
    let Some(access) = crate::permissions::community_access(conn, payload.by, community).await?
    else {
        return Ok(None);
    };
    let still_may = access.has(Permissions::BAN_MEMBERS)
        && (payload.delete_messages_seconds.is_none() || access.has(Permissions::MANAGE_MESSAGES));
    Ok(still_may.then_some(access))
}

/// The banner's access to the deployment, while their account stands and they still hold Ban
/// users (and Remove content, for a deletion window); `None` once they do not.
async fn deployment_banner(
    conn: &mut AsyncPgConnection,
    payload: &Job,
) -> crate::Result<Option<DeploymentAccess>> {
    if !banner_stands(conn, payload.by).await? {
        return Ok(None);
    }
    let access = deployment_access(conn, payload.by).await?;
    let still_may = access.has(DeploymentPermission::BanUsers)
        && (payload.delete_messages_seconds.is_none()
            || access.has(DeploymentPermission::RemoveContent));
    Ok(still_may.then_some(access))
}

/// Whether a ban's refusal of one person passes them over rather than failing the step: they
/// rank too high, are someone no ban reaches, or their account is gone.
fn passed_over(error: &crate::Error) -> bool {
    matches!(
        error,
        crate::Error::Forbidden(_)
            | crate::Error::Validation(_)
            | crate::Error::Diesel(diesel::result::Error::NotFound)
    )
}

#[derive(QueryableByName)]
struct Standing {
    #[diesel(sql_type = PgUuid)]
    user: UserId,
}

/// Those of `accounts` to ban: standing accounts, not the banner or the system account, and not
/// banned already, from the community for a community's bulk ban and from the deployment for
/// the deployment's; in the order named.
async fn bannable(
    conn: &mut AsyncPgConnection,
    payload: &Job,
    accounts: &[UserId],
) -> crate::Result<Vec<UserId>> {
    let banned = match payload.community {
        Some(_) => {
            r#"EXISTS (SELECT 1 FROM community_ban b WHERE b.community = $3
               AND b."user" = "user".id AND (b.until IS NULL OR b.until > now()))"#
        }
        None => crate::user_ban::BANNED_SQL,
    };
    let query = diesel::sql_query(format!(
        r#"SELECT "user".id AS "user" FROM "user"
           WHERE "user".id = ANY($1) AND "user".id <> $2 AND "user".deleted_at IS NULL
             AND NOT "user".system AND NOT {banned}"#
    ))
    .bind::<Array<PgUuid>, _>(accounts.iter().map(|u| u.0).collect::<Vec<_>>())
    .bind::<PgUuid, _>(payload.by.0);
    let rows: Vec<Standing> = match payload.community {
        Some(community) => query.bind::<PgUuid, _>(community.0).load(conn).await?,
        None => query.load(conn).await?,
    };
    let kept: HashSet<UserId> = rows.into_iter().map(|row| row.user).collect();
    Ok(accounts
        .iter()
        .copied()
        .filter(|user| kept.contains(user))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(n: usize) -> Vec<UserId> {
        (0..n).map(|_| UserId::new()).collect()
    }

    #[test]
    fn a_bulk_ban_names_one_account_at_least_and_a_thousand_at_most() {
        let refused = |users: Vec<UserId>| {
            matches!(
                validated(&BulkBanRequest {
                    users,
                    ban: BanRequest::default(),
                }),
                Err(crate::Error::Validation(_))
            )
        };
        assert!(refused(Vec::new()));
        assert!(refused(named(MAX_ACCOUNTS + 1)));
        assert!(!refused(named(MAX_ACCOUNTS)));
        // A thousand named, one of them twice, is a thousand.
        let mut users = named(MAX_ACCOUNTS);
        users.push(users[7]);
        let checked = validated(&BulkBanRequest {
            users: users.clone(),
            ban: BanRequest::default(),
        })
        .unwrap();
        assert_eq!(checked.users, users[..MAX_ACCOUNTS]);
        // And a ban's own fields are checked as a ban of one person checks them.
        assert!(matches!(
            validated(&BulkBanRequest {
                users: named(1),
                ban: BanRequest {
                    delete_messages_seconds: Some(60),
                    ..BanRequest::default()
                },
            }),
            Err(crate::Error::Validation(_))
        ));
    }

    #[test]
    fn a_window_ends_after_it_starts() {
        let from = DateTime::from_timestamp(1_000_000_000, 0).unwrap();
        let window = |until: Option<DateTime<Utc>>| Window { from, until };
        assert!(window(None).validate().is_ok());
        assert!(
            window(Some(from + chrono::Duration::seconds(1)))
                .validate()
                .is_ok()
        );
        assert!(window(Some(from)).validate().is_err());
        assert!(
            window(Some(from - chrono::Duration::seconds(1)))
                .validate()
                .is_err()
        );
    }
}

#[cfg(test)]
mod database_tests {
    use super::*;
    use crate::events::{ChannelHomes, channel_homes};
    use diesel_async::SimpleAsyncConnection;
    use futures_util::StreamExt;

    /// Event publishing onto a bus held in the test, with the event stream made on it.
    struct TestBus {
        bus: aspen_bus::Bus,
        homes: ChannelHomes,
    }

    impl Publishing for TestBus {
        fn bus(&self) -> &aspen_bus::Bus {
            &self.bus
        }

        fn channel_homes(&self) -> &ChannelHomes {
            &self.homes
        }
    }

    impl TestBus {
        async fn new() -> Self {
            let bus = aspen_bus::Bus::Memory(aspen_bus::Memory::new(None));
            bus.create_or_update_stream(crate::event_feed::stream_config(64 << 20))
                .await
                .unwrap();
            Self {
                bus,
                homes: channel_homes(),
            }
        }

        /// The last bulk ban published to `user`.
        async fn last_bulk_ban(&self, user: UserId) -> BulkBan {
            let (mut read, held) = self
                .bus
                .ordered(
                    crate::ASPEN_NATS_STREAM_NAME,
                    aspen_bus::Start::BySequence(0),
                )
                .await
                .unwrap();
            let subject = crate::events::user_subject(user);
            let mut last = None;
            for _ in 0..held {
                let message = read.next().await.unwrap().unwrap();
                if message.subject != subject {
                    continue;
                }
                let event: serde_json::Value = serde_json::from_slice(&message.payload).unwrap();
                if event["serverEvent"] == "bulkBanChanged" {
                    last = Some(serde_json::from_value(event["bulkBan"].clone()).unwrap());
                }
            }
            last.expect("a bulk ban was announced")
        }
    }

    /// The first instant of every window here, long before any account a test did not make.
    const START: &str = "2001-02-03T04:05:06Z";

    fn at(seconds: i64) -> DateTime<Utc> {
        START.parse::<DateTime<Utc>>().unwrap() + chrono::Duration::seconds(seconds)
    }

    async fn connect() -> Option<AsyncPgConnection> {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            eprintln!("DATABASE_URL is not set; skipped");
            return None;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        Some(conn)
    }

    /// An account made `seconds` after [`START`].
    async fn account(conn: &mut AsyncPgConnection, seconds: i64) -> UserId {
        let user = UserId::new();
        conn.batch_execute(&format!(
            r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at)
               VALUES ('{id}', 'b{id}', '', '{made}', now())"#,
            id = user.0,
            made = at(seconds).to_rfc3339(),
        ))
        .await
        .unwrap();
        user
    }

    /// The system account, made if the database has none.
    async fn system_account(conn: &mut AsyncPgConnection) -> UserId {
        conn.batch_execute(&format!(
            r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at, system)
               VALUES ('{}', 'system-test', '', now(), now(), true)
               ON CONFLICT (system) WHERE system DO NOTHING"#,
            uuid::Uuid::now_v7()
        ))
        .await
        .unwrap();
        #[derive(QueryableByName)]
        struct Id {
            #[diesel(sql_type = PgUuid)]
            id: UserId,
        }
        diesel::sql_query(r#"SELECT id FROM "user" WHERE system"#)
            .get_result::<Id>(conn)
            .await
            .unwrap()
            .id
    }

    /// A community, its owner, a role of moderators holding Ban members and Manage messages,
    /// one of seniors above it, and a member of each, every one of them joined in the window.
    struct Community {
        id: CommunityId,
        owner: UserId,
        mods: uuid::Uuid,
        banner: UserId,
        senior: UserId,
    }

    async fn community(conn: &mut AsyncPgConnection) -> Community {
        let id = CommunityId::new();
        let (everyone, mods, seniors) = (
            uuid::Uuid::now_v7(),
            uuid::Uuid::now_v7(),
            uuid::Uuid::now_v7(),
        );
        let owner = account(conn, 0).await;
        let banner = account(conn, 0).await;
        let senior = account(conn, 0).await;
        let powers = (Permissions::BAN_MEMBERS | Permissions::MANAGE_MESSAGES).bits();
        conn.batch_execute(&format!(
            r#"INSERT INTO community (id, name, owner) VALUES ('{id}', 'raided', '{owner}');
               INSERT INTO community_role (id, community, name, position, everyone)
                   VALUES ('{everyone}', '{id}', 'everyone', 0, true);
               INSERT INTO community_role (id, community, name, position, permissions)
                   VALUES ('{mods}', '{id}', 'mods', 10, {powers});
               INSERT INTO community_role (id, community, name, position)
                   VALUES ('{seniors}', '{id}', 'seniors', 20);"#,
            id = id.0,
            owner = owner.0,
        ))
        .await
        .unwrap();
        for (user, seconds) in [(owner, 1), (banner, 2), (senior, 3)] {
            join(conn, id, user, seconds).await;
        }
        conn.batch_execute(&format!(
            r#"INSERT INTO community_member_role ("user", community, role)
                   VALUES ('{banner}', '{id}', '{mods}'), ('{senior}', '{id}', '{seniors}')"#,
            banner = banner.0,
            senior = senior.0,
            id = id.0,
        ))
        .await
        .unwrap();
        Community {
            id,
            owner: owner.0.into(),
            mods,
            banner,
            senior,
        }
    }

    async fn join(
        conn: &mut AsyncPgConnection,
        community: CommunityId,
        user: UserId,
        seconds: i64,
    ) {
        conn.batch_execute(&format!(
            r#"INSERT INTO community_user ("user", community, joined_at)
               VALUES ('{}', '{}', '{}')"#,
            user.0,
            community.0,
            at(seconds).to_rfc3339(),
        ))
        .await
        .unwrap();
    }

    /// `n` members who joined a second apart, from ten seconds into the window.
    async fn raiders(
        conn: &mut AsyncPgConnection,
        community: CommunityId,
        n: usize,
    ) -> Vec<UserId> {
        let mut raiders = Vec::new();
        for i in 0..n {
            let seconds = 10 + i as i64;
            let user = account(conn, seconds).await;
            join(conn, community, user, seconds).await;
            raiders.push(user);
        }
        raiders
    }

    async fn banned_from(conn: &mut AsyncPgConnection, community: CommunityId) -> HashSet<UserId> {
        #[derive(QueryableByName)]
        struct Banned {
            #[diesel(sql_type = PgUuid)]
            user: UserId,
        }
        diesel::sql_query(r#"SELECT "user" FROM community_ban WHERE community = $1"#)
            .bind::<PgUuid, _>(community.0)
            .load::<Banned>(conn)
            .await
            .unwrap()
            .into_iter()
            .map(|b| b.user)
            .collect()
    }

    /// Every page of the community's window, read as a client reads them.
    async fn every_page(
        conn: &mut AsyncPgConnection,
        access: &CommunityAccess,
        window: Window,
    ) -> Vec<Paged<BulkBanCandidate>> {
        let mut pages = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let after =
                position_after(List::CommunityBulkBanCandidates, cursor.as_deref(), &window)
                    .unwrap();
            let page = community_page(conn, access, 0, window, after)
                .await
                .unwrap();
            cursor = page.next_cursor.clone();
            pages.push(page);
            if cursor.is_none() {
                return pages;
            }
        }
    }

    fn window_of(seconds: i64) -> Window {
        Window {
            from: at(0),
            until: Some(at(seconds)),
        }
    }

    /// The bulk ban as its row stands.
    async fn stood(conn: &mut AsyncPgConnection, id: BulkBanId) -> BulkBan {
        bulk_ban::table
            .select(BulkBanRow::as_select())
            .find(id)
            .first(conn)
            .await
            .unwrap()
            .into()
    }

    /// One step of the job, as the runner takes it: what it did, how far it came, and the bulk
    /// ban as it then stands.
    async fn once(
        bus: &TestBus,
        conn: &mut AsyncPgConnection,
        payload: &Job,
        progress: Progress,
    ) -> (Outcome, Progress, BulkBan) {
        let (outcome, progress) = batch(bus, conn, payload, progress).await.unwrap();
        (outcome, progress, stood(conn, payload.id).await)
    }

    /// Runs the job's steps until it is done, as the runner would, answering how many steps it
    /// took and the bulk ban as it ended.
    async fn run(
        bus: &TestBus,
        conn: &mut AsyncPgConnection,
        payload: &Job,
        mut progress: Progress,
    ) -> (usize, BulkBan) {
        let mut steps = 0;
        loop {
            steps += 1;
            let (outcome, now, ban) = once(bus, conn, payload, progress).await;
            progress = now;
            if matches!(outcome, Outcome::Done) {
                return (steps, ban);
            }
        }
    }

    /// `job` asked for, as a request asks for it.
    async fn begin(bus: &TestBus, conn: &mut AsyncPgConnection, job: Job) -> Job {
        let begun = start(bus, conn, job.clone()).await.unwrap();
        assert_eq!(begun.status, BulkBanStatus::Running);
        assert_eq!(begun.total as usize, job.users.len());
        assert_eq!(bus.last_bulk_ban(job.by).await, begun);
        job
    }

    fn community_job(community: &Community, users: Vec<UserId>) -> Job {
        Job {
            id: BulkBanId::new(),
            community: Some(community.id),
            by: community.banner,
            users,
            reason: Some("raid".into()),
            until: None,
            delete_messages_seconds: None,
        }
    }

    /// The preview names whom the window picks, a page at a time past the first hundred, and
    /// says why the ban passes over the banner, the owner, a senior, and someone banned
    /// already; those who joined outside the window are not among them.
    #[tokio::test]
    async fn the_preview_pages_through_the_window_and_names_whom_it_passes_over() {
        let Some(mut conn) = connect().await else {
            return;
        };
        let place = community(&mut conn).await;
        let raiders = raiders(&mut conn, place.id, 150).await;
        let early = account(&mut conn, -10).await;
        join(&mut conn, place.id, early, -10).await;
        let late = account(&mut conn, 500).await;
        join(&mut conn, place.id, late, 500).await;
        conn.batch_execute(&format!(
            r#"INSERT INTO community_ban (community, "user", banned_at)
               VALUES ('{}', '{}', now())"#,
            place.id.0, raiders[5].0
        ))
        .await
        .unwrap();
        let access = require_member(&mut conn, place.banner, place.id)
            .await
            .unwrap();
        let pages = every_page(&mut conn, &access, window_of(500)).await;
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].items.len(), crate::LIST_PAGE as usize);
        let seen: Vec<&BulkBanCandidate> = pages.iter().flat_map(|p| &p.items).collect();
        assert_eq!(seen.len(), 153);
        // Earliest first: the owner, the banner, and the senior joined first.
        let skip_of = |user: UserId| seen.iter().find(|c| c.user == user).unwrap().skip;
        assert_eq!(seen[0].user, place.owner);
        assert_eq!(skip_of(place.owner), Some(BulkBanSkip::Owner));
        assert_eq!(skip_of(place.banner), Some(BulkBanSkip::Caller));
        assert_eq!(skip_of(place.senior), Some(BulkBanSkip::Outranks));
        assert_eq!(skip_of(raiders[5]), Some(BulkBanSkip::AlreadyBanned));
        assert_eq!(skip_of(raiders[149]), None);
        assert!(seen.iter().all(|c| c.user != early && c.user != late));
        assert_eq!(seen.iter().filter(|c| c.skip.is_none()).count(), 149);
        // A window nobody joined in is one page, empty and the last.
        let empty = every_page(
            &mut conn,
            &access,
            Window {
                from: at(1_000),
                until: None,
            },
        )
        .await;
        assert_eq!(empty.len(), 1);
        assert!(empty[0].items.is_empty());
        // Another list's cursor is not a place in this one.
        let other = crate::cursor::encode(List::DeploymentBulkBanCandidates, &(1_i64, place.owner));
        assert!(matches!(
            position_after(
                List::CommunityBulkBanCandidates,
                Some(&other),
                &window_of(500)
            ),
            Err(crate::Error::Validation(_))
        ));
    }

    /// The job bans everyone a ban of one person would, fifty a step, and passes over the owner,
    /// a senior, the banner, the system account, a deleted account, someone banned already, and
    /// an id that names no one, telling the banner how it went.
    #[tokio::test]
    async fn the_job_bans_whom_a_single_ban_would_and_passes_over_the_rest() {
        let Some(mut conn) = connect().await else {
            return;
        };
        let bus = TestBus::new().await;
        let place = community(&mut conn).await;
        let raiders = raiders(&mut conn, place.id, 120).await;
        let system = system_account(&mut conn).await;
        let deleted = account(&mut conn, 5).await;
        let gone_already = account(&mut conn, 5).await;
        conn.batch_execute(&format!(
            r#"UPDATE "user" SET deleted_at = now() WHERE id = '{}';
               INSERT INTO community_ban (community, "user", banned_at, reason)
                   VALUES ('{}', '{}', now(), 'earlier');"#,
            deleted.0, place.id.0, gone_already.0
        ))
        .await
        .unwrap();
        let mut users = raiders.clone();
        users.extend([
            place.owner,
            place.senior,
            place.banner,
            system,
            deleted,
            gone_already,
            UserId::new(),
        ]);
        let payload = begin(&bus, &mut conn, community_job(&place, users)).await;
        let (steps, ban) = run(&bus, &mut conn, &payload, Progress::default()).await;
        assert_eq!(steps, 3);
        assert_eq!(
            (ban.banned, ban.skipped, ban.status),
            (120, 7, BulkBanStatus::Done)
        );
        let banned = banned_from(&mut conn, place.id).await;
        assert!(raiders.iter().all(|r| banned.contains(r)));
        assert_eq!(banned.len(), 121);
        // The ban that stood is left as it was.
        #[derive(QueryableByName)]
        struct Reason {
            #[diesel(sql_type = Nullable<Text>)]
            reason: Option<String>,
        }
        let kept: Reason = diesel::sql_query(
            r#"SELECT reason FROM community_ban WHERE community = $1 AND "user" = $2"#,
        )
        .bind::<PgUuid, _>(place.id.0)
        .bind::<PgUuid, _>(gone_already.0)
        .get_result(&mut conn)
        .await
        .unwrap();
        assert_eq!(kept.reason.as_deref(), Some("earlier"));
        // The banned are members no longer; those passed over still are.
        let still = require_member(&mut conn, place.senior, place.id).await;
        assert!(still.is_ok());
        assert!(
            crate::permissions::community_access(&conn, raiders[0], place.id)
                .await
                .unwrap()
                .is_none()
        );
        let told = bus.last_bulk_ban(place.banner).await;
        assert_eq!(told.status, BulkBanStatus::Done);
        assert_eq!((told.total, told.banned, told.skipped), (127, 120, 7));
    }

    /// A bulk ban of nobody it may ban bans nobody and ends.
    #[tokio::test]
    async fn a_bulk_ban_of_everyone_passed_over_ends_having_banned_no_one() {
        let Some(mut conn) = connect().await else {
            return;
        };
        let bus = TestBus::new().await;
        let place = community(&mut conn).await;
        let payload = begin(
            &bus,
            &mut conn,
            community_job(&place, vec![place.owner, place.senior, place.banner]),
        )
        .await;
        let (steps, ban) = run(&bus, &mut conn, &payload, Progress::default()).await;
        assert_eq!(steps, 1);
        assert_eq!((ban.banned, ban.skipped), (0, 3));
        assert!(banned_from(&mut conn, place.id).await.is_empty());
        assert_eq!(
            bus.last_bulk_ban(place.banner).await.status,
            BulkBanStatus::Done
        );
    }

    /// A banner who loses Ban members while the job runs bans nobody more: it stops, counting
    /// those it had not come to as passed over.
    #[tokio::test]
    async fn a_banner_who_loses_ban_members_stops_the_job() {
        let Some(mut conn) = connect().await else {
            return;
        };
        let bus = TestBus::new().await;
        let place = community(&mut conn).await;
        let raiders = raiders(&mut conn, place.id, 120).await;
        let payload = begin(&bus, &mut conn, community_job(&place, raiders)).await;
        let (first, progress, ban) = once(&bus, &mut conn, &payload, Progress::default()).await;
        assert!(matches!(first, Outcome::Continue));
        assert_eq!(
            (progress.next, ban.banned, ban.status),
            (BATCH, 50, BulkBanStatus::Running)
        );
        conn.batch_execute(&format!(
            r#"DELETE FROM community_member_role WHERE "user" = '{}' AND role = '{}'"#,
            place.banner.0, place.mods
        ))
        .await
        .unwrap();
        let (steps, ban) = run(&bus, &mut conn, &payload, progress).await;
        assert_eq!(steps, 1);
        assert_eq!(
            (ban.banned, ban.skipped, ban.status),
            (50, 70, BulkBanStatus::Stopped)
        );
        assert_eq!(banned_from(&mut conn, place.id).await.len(), 50);
        let told = bus.last_bulk_ban(place.banner).await;
        assert_eq!(told.status, BulkBanStatus::Stopped);
        assert_eq!((told.banned, told.skipped), (50, 70));
    }

    /// A deletion window takes Manage messages for as long as the job runs: a banner who keeps
    /// Ban members but loses Manage messages stops it too.
    #[tokio::test]
    async fn a_deletion_window_stops_with_manage_messages() {
        let Some(mut conn) = connect().await else {
            return;
        };
        let bus = TestBus::new().await;
        let place = community(&mut conn).await;
        let raiders = raiders(&mut conn, place.id, 60).await;
        let mut job = community_job(&place, raiders);
        job.delete_messages_seconds = Some(3_600);
        let payload = begin(&bus, &mut conn, job).await;
        let (_, progress, ban) = once(&bus, &mut conn, &payload, Progress::default()).await;
        assert_eq!(ban.banned, 50);
        conn.batch_execute(&format!(
            "UPDATE community_role SET permissions = {} WHERE id = '{}'",
            Permissions::BAN_MEMBERS.bits(),
            place.mods
        ))
        .await
        .unwrap();
        let (_, ban) = run(&bus, &mut conn, &payload, progress).await;
        assert_eq!((ban.banned, ban.skipped), (50, 10));
        assert_eq!(
            bus.last_bulk_ban(place.banner).await.status,
            BulkBanStatus::Stopped
        );
    }

    /// A deployment role holding Ban users, at `position`, held by `user`.
    async fn deployment_role(
        conn: &mut AsyncPgConnection,
        user: UserId,
        position: i32,
        powers: i64,
    ) -> uuid::Uuid {
        let role = uuid::Uuid::now_v7();
        conn.batch_execute(&format!(
            r#"INSERT INTO deployment_role (id, name, position, permissions)
                   VALUES ('{role}', 'r{role}', {position}, {powers});
               INSERT INTO user_deployment_role ("user", role) VALUES ('{}', '{role}');"#,
            user.0
        ))
        .await
        .unwrap();
        role
    }

    /// From the dashboard: the window picks accounts made in it, people alone, saying who a ban
    /// passes over; the job bans the rest from the deployment, and stops once the banner loses
    /// Ban users.
    #[tokio::test]
    async fn a_deployment_bulk_ban_previews_bans_and_stops() {
        let Some(mut conn) = connect().await else {
            return;
        };
        let bus = TestBus::new().await;
        let banner = account(&mut conn, 1).await;
        let senior = account(&mut conn, 2).await;
        let banned_already = account(&mut conn, 3).await;
        let bot = account(&mut conn, 4).await;
        let role = deployment_role(
            &mut conn,
            banner,
            9_000,
            crate::deployment::DeploymentPermissions::BAN_USERS.bits(),
        )
        .await;
        deployment_role(&mut conn, senior, 9_001, 0).await;
        conn.batch_execute(&format!(
            r#"UPDATE "user" SET banned_at = now() WHERE id = '{}';
               UPDATE "user" SET bot = true, bot_owner = '{}' WHERE id = '{}';"#,
            banned_already.0, senior.0, bot.0
        ))
        .await
        .unwrap();
        let mut raiders = Vec::new();
        for i in 0..70 {
            raiders.push(account(&mut conn, 10 + i).await);
        }
        let access = deployment_access(&conn, banner).await.unwrap();
        let window = window_of(100);
        let first = deployment_page(&mut conn, &access, window, (window.from, uuid::Uuid::nil()))
            .await
            .unwrap();
        assert!(first.next_cursor.is_none());
        assert_eq!(first.items.len(), 73);
        let skip_of = |user: UserId| first.items.iter().find(|c| c.user == user).unwrap().skip;
        assert_eq!(skip_of(banner), Some(BulkBanSkip::Caller));
        assert_eq!(skip_of(senior), Some(BulkBanSkip::Outranks));
        assert_eq!(skip_of(banned_already), Some(BulkBanSkip::AlreadyBanned));
        assert_eq!(skip_of(raiders[0]), None);
        assert!(first.items.iter().all(|c| c.user != bot));
        let mut users = raiders.clone();
        users.extend([banner, senior, banned_already]);
        let payload = begin(
            &bus,
            &mut conn,
            Job {
                id: BulkBanId::new(),
                community: None,
                by: banner,
                users,
                reason: Some("raid".into()),
                until: None,
                delete_messages_seconds: None,
            },
        )
        .await;
        let (_, progress, ban) = once(&bus, &mut conn, &payload, Progress::default()).await;
        assert_eq!(ban.banned, 50);
        let after = deployment_page(&mut conn, &access, window, (window.from, uuid::Uuid::nil()))
            .await
            .unwrap();
        assert_eq!(
            after
                .items
                .iter()
                .filter(|c| c.skip == Some(BulkBanSkip::AlreadyBanned))
                .count(),
            51
        );
        conn.batch_execute(&format!(
            r#"DELETE FROM user_deployment_role WHERE role = '{role}'"#
        ))
        .await
        .unwrap();
        let (_, ban) = run(&bus, &mut conn, &payload, progress).await;
        assert_eq!((ban.banned, ban.skipped), (50, 23));
        let told = bus.last_bulk_ban(banner).await;
        assert_eq!(
            (told.status, told.community),
            (BulkBanStatus::Stopped, None)
        );
    }

    /// The whole of a deployment bulk ban, with nobody to stop it, reaches the end.
    #[tokio::test]
    async fn a_deployment_bulk_ban_bans_from_the_deployment() {
        let Some(mut conn) = connect().await else {
            return;
        };
        let bus = TestBus::new().await;
        let banner = account(&mut conn, 1).await;
        deployment_role(
            &mut conn,
            banner,
            9_000,
            crate::deployment::DeploymentPermissions::BAN_USERS.bits(),
        )
        .await;
        let raiders = [account(&mut conn, 10).await, account(&mut conn, 11).await];
        let payload = begin(
            &bus,
            &mut conn,
            Job {
                id: BulkBanId::new(),
                community: None,
                by: banner,
                users: raiders.to_vec(),
                reason: None,
                until: None,
                delete_messages_seconds: None,
            },
        )
        .await;
        let (_, ban) = run(&bus, &mut conn, &payload, Progress::default()).await;
        assert_eq!((ban.banned, ban.skipped), (2, 0));
        for raider in raiders {
            assert!(
                crate::user_ban::standing(&mut conn, raider)
                    .await
                    .unwrap()
                    .is_some()
            );
        }
        assert_eq!(bus.last_bulk_ban(banner).await.status, BulkBanStatus::Done);
    }
}
