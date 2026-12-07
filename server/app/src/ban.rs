//! Bans from a community (`community_ban`): a member removed and refused every way back in,
//! with a reason they are told, until the ban ends or is lifted. Banning takes Ban members, and
//! ranks as removing does: only someone below the banner's highest role, never the owner; a
//! deployment moderator's ban is logged. Banning may also delete the person's recent messages
//! in the community, which takes Manage messages besides.

use crate::context::GlobalServerContext;
use crate::cursor::{List, Paged};
use crate::events::{EventScope, publish_event};
use crate::moderation_log::{ModerationAction, log_moderation};
use crate::permissions::{CommunityAccess, Permissions, community_access, require_member};
use crate::t;
use crate::visibility::Visibility;
use crate::{CommunityId, UserId};
use aspen_schema::community_ban;
use aspen_wire::message_enum::server_event::{CommunityBanEvent, ServerEvent};
use aspen_wire::message_enum::{self};
use chrono::{DateTime, Duration, Utc};
use diesel::{
    BoolExpressionMethods, ExpressionMethods, Insertable, OptionalExtension, QueryDsl, Queryable,
    Selectable, SelectableHelper,
};
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};

/// How long a reason may be, in characters.
pub const REASON_MAX_CHARS: usize = 512;
/// The shortest ban, in seconds; anything shorter is a removal.
pub const MIN_SECONDS: u32 = 60;
/// How far back a ban may delete the person's messages: the last hour, or the last day.
pub const DELETE_WINDOWS_SECONDS: [u32; 2] = [3_600, 86_400];

#[derive(Debug, Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = community_ban)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct CommunityBanRow {
    pub community: CommunityId,
    pub user: UserId,
    pub banned_by: Option<UserId>,
    pub reason: Option<String>,
    pub banned_at: DateTime<Utc>,
    pub until: Option<DateTime<Utc>>,
}

impl From<&CommunityBanRow> for message_enum::CommunityBan {
    fn from(row: &CommunityBanRow) -> Self {
        message_enum::CommunityBan {
            community: row.community,
            user: row.user,
            reason: row.reason.clone(),
            until: row.until,
            banned_by: row.banned_by,
            banned_at: row.banned_at,
        }
    }
}

/// What a ban asks for.
#[derive(Debug, Clone, Default)]
pub struct BanRequest {
    pub reason: Option<String>,
    /// How long it lasts, or `None` until lifted.
    pub duration_seconds: Option<u32>,
    /// How far back the person's messages in the community are deleted, one of
    /// `DELETE_WINDOWS_SECONDS`, or `None` to leave them.
    pub delete_messages_seconds: Option<u32>,
}

/// What banning did: the ban, whether one stood already, and how many messages are being
/// deleted, a batch at a time once the ban commits (`message::queue_deletion_of_recent`).
pub struct Banned {
    pub ban: message_enum::CommunityBan,
    pub replaced: bool,
    pub deleted_messages: usize,
}

/// Refuses `user` the community while a ban of them stands (`Error::Banned`, with the reason).
/// Every way in checks this (`app::community::add_member`).
pub async fn check_not_banned(
    conn: &mut AsyncPgConnection,
    community: CommunityId,
    user: UserId,
) -> crate::Result<()> {
    let standing: Option<Option<String>> = community_ban::table
        .select(community_ban::reason)
        .filter(community_ban::community.eq(community))
        .filter(community_ban::user.eq(user))
        .filter(
            community_ban::until
                .is_null()
                .or(community_ban::until.gt(Utc::now())),
        )
        .first(conn)
        .await
        .optional()?;
    match standing {
        Some(reason) => Err(crate::Error::Banned { reason }),
        None => Ok(()),
    }
}

/// Where a ban stands among a community's, the columns they are ordered by: when it was made,
/// in microseconds since the epoch, and whom it bans. The ban list's cursor.
#[derive(serde::Serialize, serde::Deserialize)]
struct BanPosition(i64, UserId);

/// The place a ban list's cursor holds.
fn ban_position(cursor: &str) -> crate::Result<(DateTime<Utc>, UserId)> {
    let BanPosition(micros, user) = crate::cursor::decode(List::Bans, cursor)?;
    Ok((crate::cursor::instant(micros)?, user))
}

/// The ban of `user` standing in the community, if one does, for a holder of Ban members: what
/// a ban dialog shows before it replaces it.
pub async fn read_ban(
    state: &GlobalServerContext,
    caller: UserId,
    community: CommunityId,
    user: UserId,
) -> crate::Result<Option<message_enum::CommunityBan>> {
    let mut conn = state.connection_pool.get().await?;
    let access = require_member(conn.as_mut(), caller, community).await?;
    access.require(Permissions::BAN_MEMBERS)?;
    let row: Option<CommunityBanRow> = community_ban::table
        .select(CommunityBanRow::as_select())
        .filter(community_ban::community.eq(community))
        .filter(community_ban::user.eq(user))
        .filter(
            community_ban::until
                .is_null()
                .or(community_ban::until.gt(Utc::now())),
        )
        .first(conn.as_mut())
        .await
        .optional()?;
    Ok(row.as_ref().map(message_enum::CommunityBan::from))
}

/// A page of the community's standing bans, newest first, for a holder of Ban members: at most
/// `limit` of them (up to [`crate::LIST_PAGE`]), after the place `cursor` holds when given,
/// which is the `next_cursor` of the page before.
pub async fn read_bans(
    state: &GlobalServerContext,
    caller: UserId,
    community: CommunityId,
    cursor: Option<&str>,
    limit: i64,
) -> crate::Result<Paged<message_enum::CommunityBan>> {
    let after = cursor.map(ban_position).transpose()?;
    let mut conn = state.connection_pool.get().await?;
    let access = require_member(conn.as_mut(), caller, community).await?;
    access.require(Permissions::BAN_MEMBERS)?;
    bans_page(conn.as_mut(), community, after, limit).await
}

/// One page of `community`'s standing bans and the cursor of the next, by
/// `(banned_at, "user")` descending, the order `community_ban_listed` keeps them in, after
/// `after`. The place is compared as a row value against the cursor's own, so the index scan
/// starts there whether or not that ban still stands. Bans that have ended are passed over
/// before the limit.
async fn bans_page(
    conn: &mut AsyncPgConnection,
    community: CommunityId,
    after: Option<(DateTime<Utc>, UserId)>,
    limit: i64,
) -> crate::Result<Paged<message_enum::CommunityBan>> {
    use diesel::sql_types::{Bool, Timestamptz, Uuid};
    let limit = limit.clamp(1, crate::LIST_PAGE);
    let mut query = community_ban::table
        .select(CommunityBanRow::as_select())
        .filter(community_ban::community.eq(community))
        .filter(
            community_ban::until
                .is_null()
                .or(community_ban::until.gt(Utc::now())),
        )
        .into_boxed();
    if let Some((at, user)) = after {
        query = query.filter(
            diesel::dsl::sql::<Bool>(r#"(community_ban.banned_at, community_ban."user") < ("#)
                .bind::<Timestamptz, _>(at)
                .sql(", ")
                .bind::<Uuid, _>(user)
                .sql(")"),
        );
    }
    let rows: Vec<CommunityBanRow> = query
        .order((community_ban::banned_at.desc(), community_ban::user.desc()))
        .limit(limit + 1)
        .load(conn)
        .await?;
    let page = crate::cursor::cut(List::Bans, rows, limit as usize, |last| {
        BanPosition(last.banned_at.timestamp_micros(), last.user)
    });
    Ok(Paged {
        items: page
            .items
            .iter()
            .map(message_enum::CommunityBan::from)
            .collect(),
        next_cursor: page.next_cursor,
    })
}

pub fn validate(request: &BanRequest) -> crate::Result<(Option<String>, Option<DateTime<Utc>>)> {
    let reason = request
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_string);
    if reason
        .as_ref()
        .is_some_and(|r| r.chars().count() > REASON_MAX_CHARS)
    {
        return Err(crate::Error::Validation(t!(
            "banReasonLength",
            max = REASON_MAX_CHARS
        )));
    }
    let until = match request.duration_seconds {
        None => None,
        Some(seconds) if seconds >= MIN_SECONDS => {
            Some(Utc::now() + Duration::seconds(i64::from(seconds)))
        }
        Some(_) => return Err(crate::Error::Validation(t!("banDurationRange"))),
    };
    if request
        .delete_messages_seconds
        .is_some_and(|w| !DELETE_WINDOWS_SECONDS.contains(&w))
    {
        return Err(crate::Error::Validation(t!("banDeleteWindow")));
    }
    Ok((reason, until))
}

/// How a ban by `access` ranks against the person it would ban: whether it is refused, and
/// otherwise which of its parts are moderation, which must also outrank them on the deployment
/// (`deployment::require_outranks`) and is logged. Both a ban of one person and a bulk ban's
/// preview decide by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ranking {
    /// The owner, whom no ban reaches.
    Owner,
    /// A member whose highest role is at or above the banner's rank.
    Outranked,
    Allowed {
        /// Banning them is moderation: the banner's roles do not allow Ban members over them.
        ban_moderated: bool,
        /// Deleting their messages is moderation: the banner's roles do not allow Manage
        /// messages.
        delete_moderated: bool,
    },
}

/// The person a ban would reach, as the community knows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BanTarget {
    pub owner: bool,
    /// Their highest role's position (`CommunityAccess::role_rank`) while they are a member;
    /// `None` for someone who is not.
    pub role_rank: Option<i32>,
}

/// How a ban by `access` of `target` ranks, deleting their recent messages when `deleting`.
pub(crate) fn ranking(access: &CommunityAccess, target: BanTarget, deleting: bool) -> Ranking {
    if target.owner {
        return Ranking::Owner;
    }
    // Someone still a member must rank below the banner; someone who has left may be banned by
    // their id whatever they held.
    let by_rank = match target.role_rank {
        Some(rank) if rank >= access.rank() => return Ranking::Outranked,
        Some(rank) => rank < access.role_rank(),
        None => true,
    };
    Ranking::Allowed {
        ban_moderated: access.moderator
            && !(access.member_permissions.contains(Permissions::BAN_MEMBERS) && by_rank),
        delete_moderated: deleting && access.moderating(Permissions::MANAGE_MESSAGES),
    }
}

/// Bans `member` from the community: their membership ends as removal ends it, a ban that
/// stood is replaced, and, asked to, their messages in the community from the last hour or day
/// are deleted. Someone who has already left may be banned too, by their id.
pub async fn ban_member(
    state: &GlobalServerContext,
    caller: UserId,
    community: CommunityId,
    member: UserId,
    request: &BanRequest,
) -> crate::Result<Banned> {
    let (reason, until) = validate(request)?;
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        let reason = reason.clone();
        async move {
            let access = require_member(conn.as_mut(), caller, community).await?;
            access.require(Permissions::BAN_MEMBERS)?;
            ban_with(
                state,
                conn.as_mut(),
                &access,
                member,
                reason,
                until,
                request.delete_messages_seconds,
            )
            .await
        }
        .scope_boxed()
    })
    .await
}

/// Bans `member` from `access`'s community inside the caller's transaction, for a banner whose
/// Ban members the caller has checked: the rest of what [`ban_member`] does, which a bulk ban
/// does for each person it names (`app::bulk_ban`). `until` is when the ban ends, already
/// worked out from its duration.
pub(crate) async fn ban_with(
    state: &impl crate::events::Publishing,
    conn: &mut AsyncPgConnection,
    access: &CommunityAccess,
    member: UserId,
    reason: Option<String>,
    until: Option<DateTime<Utc>>,
    delete_messages_seconds: Option<u32>,
) -> crate::Result<Banned> {
    let caller = access.user;
    let community = access.community;
    if member == caller {
        return Err(crate::Error::Validation(t!("banSelf")));
    }
    // Every way in holds the community's row for share while it checks for a ban and adds the
    // membership (`community::add_member`), so a join under way finishes before the ban is made
    // and its membership is ended below, and one after it finds the ban. Held first, before
    // anything else here locks a row.
    crate::community::hold_for_count(conn, community).await?;
    // It is no member and speaks only in its own DMs, so a ban would shut out nothing, and a
    // ban of it would read in the ban list as one of a person.
    if crate::system_account::is(conn, member).await? {
        return Err(crate::Error::Validation(t!("banSystemAccount")));
    }
    if delete_messages_seconds.is_some() && !access.has(Permissions::MANAGE_MESSAGES) {
        return Err(crate::permissions::missing(Permissions::MANAGE_MESSAGES));
    }
    let theirs = community_access(conn, member, community).await?;
    let target = BanTarget {
        owner: theirs.as_ref().is_some_and(|theirs| theirs.owner),
        role_rank: theirs
            .as_ref()
            .filter(|theirs| theirs.member)
            .map(CommunityAccess::role_rank),
    };
    let (ban_moderated, delete_moderated) =
        match ranking(access, target, delete_messages_seconds.is_some()) {
            Ranking::Owner => return Err(crate::Error::Forbidden(t!("banOwner"))),
            Ranking::Outranked => return Err(crate::Error::Forbidden(t!("permissionRank"))),
            Ranking::Allowed {
                ban_moderated,
                delete_moderated,
            } => (ban_moderated, delete_moderated),
        };
    if ban_moderated || delete_moderated {
        crate::deployment::require_outranks(conn, caller, member).await?;
    }
    if ban_moderated {
        log_moderation(
            conn,
            caller,
            ModerationAction::BanMember,
            Some(community),
            None,
            Some(member.0.to_string()),
        )
        .await?;
    }
    let row = CommunityBanRow {
        community,
        user: member,
        banned_by: Some(caller),
        reason,
        banned_at: Utc::now(),
        until,
    };
    // One statement makes the ban or replaces the one standing, and says which, so two bans of
    // one member at once both succeed, the later one standing.
    let made: bool = diesel::insert_into(community_ban::table)
        .values(&row)
        .on_conflict((community_ban::community, community_ban::user))
        .do_update()
        .set((
            community_ban::banned_by.eq(row.banned_by),
            community_ban::reason.eq(&row.reason),
            community_ban::banned_at.eq(row.banned_at),
            community_ban::until.eq(row.until),
        ))
        .returning(diesel::dsl::sql::<diesel::sql_types::Bool>("xmax = 0"))
        .get_result(conn)
        .await?;
    let replaced = !made;
    if replaced {
        // A ban's record does not change in place: the one that stood goes, and the new one is
        // announced whole.
        publish_event(
            state,
            conn,
            EventScope::Community(community),
            &ServerEvent::CommunityBan(CommunityBanEvent::Delete {
                community,
                user: member,
            }),
        )
        .await?;
    }
    let record = message_enum::CommunityBan::from(&row);
    publish_event(
        state,
        conn,
        EventScope::Community(community),
        &ServerEvent::CommunityBan(CommunityBanEvent::Create(record.clone())),
    )
    .await?;
    crate::community::end_membership(state, conn, member, community).await?;
    // After the membership ends: a message being posted holds the membership's row
    // (`message::may_post`), so ending it waits for that message to commit, and the deletion's
    // end, fixed now, comes after it.
    let deleted = match delete_messages_seconds {
        None => 0,
        Some(window) => {
            if delete_moderated {
                log_moderation(
                    conn,
                    caller,
                    ModerationAction::DeleteRecentMessages,
                    Some(community),
                    None,
                    Some(member.0.to_string()),
                )
                .await?;
            }
            let since = Utc::now() - Duration::seconds(i64::from(window));
            // Only where the banner may view, as deleting one by one would allow.
            let visible = Visibility::load_on(conn, caller, &[community]).await?;
            crate::message::queue_deletion_of_recent(conn, Some(&visible), member, since).await?
        }
    };
    Ok(Banned {
        ban: record,
        replaced,
        deleted_messages: deleted,
    })
}

/// Lifts a ban. Nothing standing is not an error. Takes Ban members.
pub async fn lift_ban(
    state: &GlobalServerContext,
    caller: UserId,
    community: CommunityId,
    member: UserId,
) -> crate::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let access = require_member(conn.as_mut(), caller, community).await?;
            access.require(Permissions::BAN_MEMBERS)?;
            if access.moderating(Permissions::BAN_MEMBERS) {
                log_moderation(
                    conn.as_mut(),
                    caller,
                    ModerationAction::LiftBan,
                    Some(community),
                    None,
                    Some(member.0.to_string()),
                )
                .await?;
            }
            let deleted = diesel::delete(community_ban::table)
                .filter(community_ban::community.eq(community))
                .filter(community_ban::user.eq(member))
                .execute(conn.as_mut())
                .await?;
            if deleted > 0 {
                publish_event(
                    state,
                    conn.as_mut(),
                    EventScope::Community(community),
                    &ServerEvent::CommunityBan(CommunityBanEvent::Delete {
                        community,
                        user: member,
                    }),
                )
                .await?;
            }
            Ok(())
        }
        .scope_boxed()
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_is_trimmed_and_bounded() {
        let (reason, until) = validate(&BanRequest {
            reason: Some("  spam  ".into()),
            ..BanRequest::default()
        })
        .unwrap();
        assert_eq!(reason.as_deref(), Some("spam"));
        assert!(until.is_none());
        assert!(
            validate(&BanRequest {
                reason: Some("x".repeat(REASON_MAX_CHARS + 1)),
                ..BanRequest::default()
            })
            .is_err()
        );
        assert!(
            validate(&BanRequest {
                reason: Some("   ".into()),
                ..BanRequest::default()
            })
            .unwrap()
            .0
            .is_none()
        );
    }

    #[test]
    fn a_duration_is_at_least_a_minute_and_a_window_is_an_hour_or_a_day() {
        assert!(
            validate(&BanRequest {
                duration_seconds: Some(30),
                ..BanRequest::default()
            })
            .is_err()
        );
        assert!(
            validate(&BanRequest {
                duration_seconds: Some(3_600),
                ..BanRequest::default()
            })
            .unwrap()
            .1
            .is_some()
        );
        assert!(
            validate(&BanRequest {
                delete_messages_seconds: Some(600),
                ..BanRequest::default()
            })
            .is_err()
        );
        assert!(
            validate(&BanRequest {
                delete_messages_seconds: Some(86_400),
                ..BanRequest::default()
            })
            .is_ok()
        );
    }
}

#[cfg(test)]
mod database_tests {
    use super::*;
    use diesel_async::SimpleAsyncConnection;

    const COMMUNITY: &str = "ba4c7000-0000-4000-8000-000000000001";

    fn banned(n: u8) -> UserId {
        UserId(
            format!("ba4c7000-0000-4000-8000-0000000001{n:02x}")
                .parse()
                .unwrap(),
        )
    }

    /// A connection to the database `DATABASE_URL` names, inside a transaction that is never
    /// committed, with a community of `bans` people banned, the n-th a second before the one
    /// before, but for the third and fourth, banned at the same instant; `None` without one,
    /// when the test checks nothing.
    async fn community_with(bans: u8) -> Option<AsyncPgConnection> {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            eprintln!("DATABASE_URL is not set; skipped");
            return None;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        conn.batch_execute(&format!(
            "INSERT INTO community (id, name) VALUES ('{COMMUNITY}', 'c')"
        ))
        .await
        .unwrap();
        for n in 1..=bans {
            let user = banned(n).0;
            let second = if n == 4 { 3 } else { n };
            conn.batch_execute(&format!(
                r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at)
                     VALUES ('{user}', '{user}', '', now(), now());
                 INSERT INTO community_ban (community, "user", banned_at)
                     VALUES ('{COMMUNITY}', '{user}',
                             '2026-01-01T00:00:00.123456Z'::timestamptz - interval '{second} seconds');"#,
            ))
            .await
            .unwrap();
        }
        Some(conn)
    }

    /// Whom one page's bans name, by their numbers, and the next page's cursor.
    async fn page(
        conn: &mut AsyncPgConnection,
        cursor: Option<&str>,
        limit: i64,
    ) -> (Vec<u8>, Option<String>) {
        let page = bans_page(
            conn,
            CommunityId(COMMUNITY.parse().unwrap()),
            cursor.map(|c| ban_position(c).unwrap()),
            limit,
        )
        .await
        .unwrap();
        let users = page
            .items
            .into_iter()
            .map(|ban| (1..=u8::MAX).find(|n| banned(*n) == ban.user).unwrap())
            .collect();
        (users, page.next_cursor)
    }

    /// The ban list's cursor is a place, not a ban: the pages go on after a ban lifted since,
    /// through bans made at one instant, past one that has ended, and the last page says it is
    /// the last however many it holds.
    #[tokio::test]
    async fn the_bans_page_past_a_ban_that_is_gone() {
        let Some(mut conn) = community_with(7).await else {
            return;
        };
        // Of two bans made at one instant, the later id comes first.
        let (users, cursor) = page(&mut conn, None, 3).await;
        assert_eq!(users, [1, 2, 4]);
        // The fourth, whom the cursor was made from, is let back in; the third was banned at
        // the same instant and is still next. The fifth's ban ends.
        conn.batch_execute(&format!(
            r#"DELETE FROM community_ban WHERE "user" = '{}';
               UPDATE community_ban SET until = now() - interval '1 second' WHERE "user" = '{}';"#,
            banned(4).0,
            banned(5).0
        ))
        .await
        .unwrap();
        let (users, cursor) = page(&mut conn, cursor.as_deref(), 2).await;
        assert_eq!(users, [3, 6]);
        assert!(cursor.is_some());
        // The sixth, the boundary again, is let back in too.
        conn.batch_execute(&format!(
            r#"DELETE FROM community_ban WHERE "user" = '{}'"#,
            banned(6).0
        ))
        .await
        .unwrap();
        let (users, cursor) = page(&mut conn, cursor.as_deref(), 1).await;
        assert_eq!(users, [7]);
        assert_eq!(cursor, None);
        // A page that ends on the last ban has none after it, though it is full.
        let (users, cursor) = page(&mut conn, None, 4).await;
        assert_eq!(users, [1, 2, 3, 7]);
        assert_eq!(cursor, None);
    }

    #[test]
    fn a_cursor_of_no_ban_list_is_refused() {
        let refused =
            |cursor: &str| matches!(ban_position(cursor), Err(crate::Error::Validation(_)));
        assert!(refused("garbage"));
        // A banned person's id, which is not a place in the list.
        assert!(refused(&banned(1).0.to_string()));
        // A place of another shape, a time no clock tells, and a mute list's cursor, whose
        // place has a ban's shape.
        assert!(refused(&crate::cursor::encode(
            List::Bans,
            &(1_i64, "code")
        )));
        assert!(refused(&crate::cursor::encode(List::Bans, &banned(1))));
        assert!(refused(&crate::cursor::encode(
            List::Bans,
            &(i64::MAX, banned(1))
        )));
        assert!(refused(&crate::cursor::encode(
            List::VoiceMutes,
            &(1_i64, banned(1))
        )));
        assert!(!refused(&crate::cursor::encode(
            List::Bans,
            &(1_i64, banned(1))
        )));
    }
}
