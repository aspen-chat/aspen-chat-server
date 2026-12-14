//! Bans from the whole deployment (`user.banned_at`): the person can no longer use it at all.
//! Banning ends every sign-in they hold, closes their event streams (the `accountBanned` event
//! tells each one why, `app::event_feed`), and takes them out of every call, and does the same
//! to the bots they own, which act for them; while the ban stands, signing in is refused with
//! `deploymentBanned` and the reason they were given, a bot's token is refused though kept,
//! whether the bot or its owner is banned (`shut_out`), so lifting the ban restores it, and
//! the other deployments they use are told they are refused there (a `refused` notice,
//! `app::federation::notices`), as they are told when asking after them
//! (`app::federation::standing`). Their memberships stay, so their name and what they posted
//! still show.
//!
//! A ban takes Ban users and ranks by deployment roles: only someone whose highest role is below
//! the banner's, never the banner themselves or the system account. It may carry a reason, an
//! end, and the deletion of the person's messages anywhere on the deployment from the last hour
//! or day, which takes Remove content besides. A bot may be banned with its owner. Each
//! ban and lift is written to the moderation log.

use crate::ban::{BanRequest, validate};
use crate::context::GlobalServerContext;
use crate::deployment::{DeploymentAccess, DeploymentPermission, deployment_access};
use crate::moderation_log::{ModerationAction, log_moderation};
use crate::t;
use crate::{EventScope, UserId, publish_event};
use aspen_schema::user;
use aspen_wire::message_enum::server_event::ServerEvent;
use chrono::{DateTime, Duration, Utc};
use diesel::prelude::*;
use diesel::sql_types::Bool;
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};

/// Whether the `user` row in a query is banned now: a ban that has no end, or one whose end is
/// still to come.
pub const BANNED_SQL: &str = "(\"user\".banned_at IS NOT NULL \
     AND (\"user\".banned_until IS NULL OR \"user\".banned_until > now()))";

/// The SQL condition that the `user` row in a query is banned now.
pub fn banned() -> diesel::expression::SqlLiteral<Bool> {
    diesel::dsl::sql::<Bool>(BANNED_SQL)
}

/// Whether the `user` row in a query is shut out of the deployment now: banned itself, or a
/// bot whose owner is banned. A bot acts for its owner, so it is shut out while they are.
pub const SHUT_OUT_SQL: &str = "((\"user\".banned_at IS NOT NULL \
     AND (\"user\".banned_until IS NULL OR \"user\".banned_until > now())) \
     OR EXISTS (SELECT 1 FROM \"user\" owner_row WHERE owner_row.id = \"user\".bot_owner \
     AND owner_row.banned_at IS NOT NULL \
     AND (owner_row.banned_until IS NULL OR owner_row.banned_until > now())))";

/// The SQL condition that the `user` row in a query is shut out now (`SHUT_OUT_SQL`).
pub fn shut_out() -> diesel::expression::SqlLiteral<Bool> {
    diesel::dsl::sql::<Bool>(SHUT_OUT_SQL)
}

/// Why a ban from the deployment by the account `banner` (an SQL expression, such as a bound
/// parameter), whose highest deployment role is at `rank`, passes over the `"user"` row in a
/// query, as `wire::bulk_ban::BulkBanSkip`'s name, or `NULL` when it reaches them: the system
/// account, the banner, anyone banned already, and anyone ranked at or above the banner
/// (`deployment::RANK_SQL`), as [`ban_one`] ranks them. A community takedown and a bulk
/// ban from the dashboard choose whom to ban by it.
pub fn skip_sql(banner: &str, rank: &str) -> String {
    format!(
        r#"(CASE WHEN "user".system THEN 'systemAccount'
            WHEN "user".id = {banner} THEN 'caller'
            WHEN {BANNED_SQL} THEN 'alreadyBanned'
            WHEN {rank_of_user} >= {rank} THEN 'outranks'
            END)"#,
        rank_of_user = crate::deployment::RANK_SQL
    )
}

/// A ban as it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserBan {
    pub reason: Option<String>,
    pub until: Option<DateTime<Utc>>,
    pub banned_at: DateTime<Utc>,
    pub banned_by: Option<UserId>,
}

/// A ban's columns of `user`.
#[derive(Queryable, Selectable)]
#[diesel(table_name = user)]
#[diesel(check_for_backend(diesel::pg::Pg))]
struct BanColumns {
    ban_reason: Option<String>,
    banned_until: Option<DateTime<Utc>>,
    banned_at: Option<DateTime<Utc>>,
    banned_by: Option<UserId>,
}

/// The ban of `user` standing now, if one does.
pub async fn standing(
    conn: &mut AsyncPgConnection,
    user: UserId,
) -> crate::Result<Option<UserBan>> {
    let row: Option<BanColumns> = user::table
        .select(BanColumns::as_select())
        .filter(user::id.eq(user))
        .filter(banned())
        .first(conn)
        .await
        .optional()?;
    Ok(row.and_then(|row| {
        Some(UserBan {
            reason: row.ban_reason,
            until: row.banned_until,
            banned_at: row.banned_at?,
            banned_by: row.banned_by,
        })
    }))
}

/// The ban of `target` standing now, if one does, for a holder of Ban users: what a ban dialog
/// shows before it replaces it.
pub async fn read_ban(
    state: &GlobalServerContext,
    access: &DeploymentAccess,
    target: UserId,
) -> crate::Result<Option<UserBan>> {
    access.require(DeploymentPermission::BanUsers)?;
    let mut conn = state.connection_pool.get().await?;
    standing(conn.as_mut(), target).await
}

/// Refuses `user` with `DeploymentBanned` while a ban of them stands. A sign-in asks this
/// before asking for a second factor that could not be used (`login::first_factor_proved`);
/// what keeps a ban from missing a sign-in is [`admit_sign_in`].
pub async fn check_not_banned(conn: &mut AsyncPgConnection, user: UserId) -> crate::Result<()> {
    match standing(conn, user).await? {
        Some(ban) => Err(crate::Error::DeploymentBanned {
            reason: ban.reason,
            until: ban.until,
        }),
        None => Ok(()),
    }
}

/// Refuses with `DeploymentBanned` a sign-in of `user` while they are shut out of the
/// deployment (`shut_out`: banned, or a bot whose owner is). Every path that creates or renews a
/// sign-in calls it inside the transaction that writes it, before writing: issuing a session
/// (`login::issue`, which every sign-in passes through), refreshing one
/// (`login::try_token_refresh`), and giving a bot a token (`bot`).
///
/// It locks the user's row `FOR SHARE`, and then a bot's owner's, the order `ban_user` locks them
/// in when it bans both, and reads the ban after taking each lock. A ban locks its row `FOR
/// UPDATE` (`ban_one`), so either it committed first and is seen here, or it waits for this
/// transaction to commit and then ends what it wrote (`login::revoke_all_sessions`). Without the
/// lock, a ban committing between the check and the write would miss the sign-in, which would
/// then outlive the ban once it is lifted.
pub async fn admit_sign_in(conn: &mut AsyncPgConnection, user: UserId) -> crate::Result<()> {
    let owner: Option<Option<UserId>> = user::table
        .select(user::bot_owner)
        .filter(user::id.eq(user))
        .for_share()
        .first(conn)
        .await
        .optional()?;
    check_not_banned(conn, user).await?;
    if let Some(Some(owner)) = owner {
        user::table
            .select(user::id)
            .filter(user::id.eq(owner))
            .for_share()
            .first::<UserId>(conn)
            .await
            .optional()?;
        check_not_banned(conn, owner).await?;
    }
    Ok(())
}

/// What a deployment ban asks for: a community ban's reason, end, and deletion window, the
/// window reaching every channel and DM, and for a bot whether its owner is banned too.
#[derive(Debug, Clone, Default)]
pub struct UserBanRequest {
    pub ban: BanRequest,
    pub with_owner: bool,
}

/// What banning did.
#[derive(Debug, Clone, Default)]
pub struct UserBanned {
    /// Whether a ban stood already, which this one replaced.
    pub replaced: bool,
    /// The people banned: the one named, and a bot's owner when asked.
    pub banned: Vec<UserId>,
    /// How many of their messages are being deleted, a batch at a time once the ban commits
    /// (`message::queue_deletion_of_recent`).
    pub deleted_messages: usize,
}

/// Bans `target` from the deployment, replacing a ban that stood. See the module's account of
/// what that does.
pub async fn ban_user(
    state: &GlobalServerContext,
    access: &DeploymentAccess,
    target: UserId,
    request: &UserBanRequest,
) -> crate::Result<UserBanned> {
    access.require(DeploymentPermission::BanUsers)?;
    let (reason, until) = validate(&request.ban)?;
    if request.ban.delete_messages_seconds.is_some() {
        access.require(DeploymentPermission::RemoveContent)?;
    }
    let mut conn = state.connection_pool.get().await?;
    let outcome = conn
        .transaction(|conn| {
            let (reason, until) = (reason.clone(), until);
            async move {
                let mut outcome = UserBanned::default();
                let owner = ban_one(
                    state,
                    conn.as_mut(),
                    access,
                    target,
                    &reason,
                    until,
                    request.ban.delete_messages_seconds,
                    &mut outcome,
                )
                .await?;
                if request.with_owner {
                    let Some(owner) = owner else {
                        return Err(crate::Error::Validation(t!("banOwnerNoBot")));
                    };
                    ban_one(
                        state,
                        conn.as_mut(),
                        access,
                        owner,
                        &reason,
                        until,
                        request.ban.delete_messages_seconds,
                        &mut outcome,
                    )
                    .await?;
                }
                Ok::<_, crate::Error>(outcome)
            }
            .scope_boxed()
        })
        .await?;
    // `accountBanned` takes each of them out of their calls once this settles
    // (`app::events::rechecks_of`).
    Ok(outcome)
}

/// Bans one person inside the caller's transaction, adding to `outcome`. Returns a bot's owner.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn ban_one(
    state: &impl crate::events::Publishing,
    conn: &mut AsyncPgConnection,
    access: &DeploymentAccess,
    target: UserId,
    reason: &Option<String>,
    until: Option<DateTime<Utc>>,
    delete_messages_seconds: Option<u32>,
    outcome: &mut UserBanned,
) -> crate::Result<Option<UserId>> {
    if target == access.user {
        return Err(crate::Error::Validation(t!("banSelf")));
    }
    let (system, bot_owner, was_banned): (bool, Option<UserId>, bool) = user::table
        .select((user::system, user::bot_owner, banned()))
        .filter(user::id.eq(target).and(user::deleted_at.is_null()))
        .for_update()
        .first(conn)
        .await?;
    if system {
        return Err(crate::Error::Validation(t!("banSystemAccount")));
    }
    access.require_above(deployment_access(conn, target).await?.rank())?;
    diesel::update(user::table.find(target))
        .set((
            user::banned_at.eq(diesel::dsl::now),
            user::banned_by.eq(Some(access.user)),
            user::ban_reason.eq(reason),
            user::banned_until.eq(until),
        ))
        .execute(conn)
        .await?;
    crate::login::revoke_all_sessions(state, conn, target).await?;
    log_moderation(
        conn,
        access.user,
        ModerationAction::BanUser,
        None,
        None,
        Some(target.0.to_string()),
    )
    .await?;
    if let Some(window) = delete_messages_seconds {
        log_moderation(
            conn,
            access.user,
            ModerationAction::DeleteRecentMessages,
            None,
            None,
            Some(target.0.to_string()),
        )
        .await?;
        let since = Utc::now() - Duration::seconds(i64::from(window));
        outcome.deleted_messages +=
            crate::message::queue_deletion_of_recent(conn, None, target, since).await?;
    }
    // Their bots act for them, so their streams close and they leave their calls too; their
    // tokens are refused while the ban stands (`shut_out`).
    let bots: Vec<UserId> = user::table
        .select(user::id)
        .filter(user::bot_owner.eq(target).and(user::deleted_at.is_null()))
        .load(conn)
        .await?;
    // The other deployments they and their bots use end their sessions there too.
    let accounts: Vec<UserId> = std::iter::once(target).chain(bots).collect();
    crate::federation::notices::queue_refused(conn, &accounts).await?;
    let at = crate::login::database_clock(conn).await?;
    for account in accounts {
        crate::message::held::drop_held_by(
            conn,
            account,
            crate::message::held::HeldScope::Everywhere,
        )
        .await?;
        publish_event(
            state,
            conn,
            EventScope::User(account),
            &ServerEvent::AccountBanned {
                reason: reason.clone(),
                until,
                at,
            },
        )
        .await?;
    }
    outcome.replaced |= was_banned;
    outcome.banned.push(target);
    Ok(bot_owner)
}

/// Lifts a ban from the deployment. Nothing standing is not an error. Takes Ban users and, as
/// banning does, ranking above the person banned; written to the moderation log when it lifted
/// something.
pub async fn lift_ban(
    state: &GlobalServerContext,
    access: &DeploymentAccess,
    target: UserId,
) -> crate::Result<bool> {
    access.require(DeploymentPermission::BanUsers)?;
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            // Their row is locked as `ban_one` locks it, so a ban and a lift of one person take
            // turns.
            let exists = user::table
                .select(user::id)
                .filter(user::id.eq(target))
                .for_update()
                .first::<UserId>(conn.as_mut())
                .await
                .optional()?
                .is_some();
            if !exists {
                return Ok(false);
            }
            access.require_above(deployment_access(conn.as_mut(), target).await?.rank())?;
            let lifted = diesel::update(user::table.find(target))
                .filter(user::banned_at.is_not_null())
                .set((
                    user::banned_at.eq(None::<DateTime<Utc>>),
                    user::banned_by.eq(None::<UserId>),
                    user::ban_reason.eq(None::<String>),
                    user::banned_until.eq(None::<DateTime<Utc>>),
                ))
                .execute(conn.as_mut())
                .await?;
            if lifted > 0 {
                log_moderation(
                    conn.as_mut(),
                    access.user,
                    ModerationAction::LiftUserBan,
                    None,
                    None,
                    Some(target.0.to_string()),
                )
                .await?;
            }
            Ok(lifted > 0)
        }
        .scope_boxed()
    })
    .await
}

#[cfg(test)]
mod database_tests {
    use super::*;
    use crate::deployment::DeploymentPermissions;
    use crate::events::TestBus;
    use diesel_async::SimpleAsyncConnection;
    use std::sync::Arc;

    /// How long a statement that should be waiting on a lock is given to show it is not.
    const WAIT: std::time::Duration = std::time::Duration::from_millis(300);

    /// Two committed accounts, the one to be banned and its banner, on a connection of their own
    /// (the transactions under test must see them), and the connection, which `remove` takes.
    async fn accounts(url: &str) -> (AsyncPgConnection, UserId, UserId) {
        let mut conn = crate::database::connect(url).await.unwrap();
        let (person, banner) = (UserId::new(), UserId::new());
        conn.batch_execute(&format!(
            r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at)
                 VALUES ('{person}', 'p{person}', '', now(), now()),
                        ('{banner}', 'b{banner}', '', now(), now())"#,
            person = person.0,
            banner = banner.0,
        ))
        .await
        .unwrap();
        (conn, person, banner)
    }

    async fn remove(mut conn: AsyncPgConnection, users: [UserId; 2]) {
        for user in users {
            conn.batch_execute(&format!(
                r#"DELETE FROM moderation_log WHERE actor = '{user}' OR subject = '{user}';
                 DELETE FROM refresh_token WHERE "user" = '{user}';
                 DELETE FROM "user" WHERE id = '{user}';"#,
                user = user.0,
            ))
            .await
            .unwrap();
        }
    }

    /// What `login::issue` writes once `admit_sign_in` lets it: a sign-in, live for a day.
    async fn sign_in(conn: &mut AsyncPgConnection, user: UserId) -> crate::Result<()> {
        admit_sign_in(conn, user).await?;
        conn.batch_execute(&format!(
            r#"INSERT INTO refresh_token (token, expires, "user", verified_at, method)
                 VALUES ('{token}', now() + interval '1 day', '{user}', now(), 'password')"#,
            token = uuid::Uuid::now_v7(),
            user = user.0,
        ))
        .await?;
        Ok(())
    }

    /// Bans `person` as `banner` on `conn`, inside the transaction open there.
    async fn ban(bus: &TestBus, conn: &mut AsyncPgConnection, banner: UserId, person: UserId) {
        let access = DeploymentAccess {
            user: banner,
            positions: vec![i32::MAX],
            permissions: DeploymentPermissions::all(),
        };
        ban_one(
            bus,
            conn,
            &access,
            person,
            &None,
            None,
            None,
            &mut UserBanned::default(),
        )
        .await
        .unwrap();
    }

    async fn live_sign_ins(conn: &mut AsyncPgConnection, user: UserId) -> i64 {
        aspen_schema::refresh_token::table
            .filter(aspen_schema::refresh_token::user.eq(user))
            .filter(aspen_schema::refresh_token::expires.gt(diesel::dsl::now))
            .count()
            .get_result(conn)
            .await
            .unwrap()
    }

    /// A ban made while a sign-in is being written waits for it, and then ends it: no sign-in
    /// made as the ban was being made outlives it.
    #[tokio::test]
    async fn a_ban_waits_for_a_sign_in_under_way_and_ends_it() {
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let (mut setup, person, banner) = accounts(&url).await;
        let bus = Arc::new(TestBus::new().await);
        let mut signing_in = crate::database::connect(&url).await.unwrap();
        crate::test_transaction::begin(&mut signing_in).await;
        sign_in(&mut signing_in, person).await.unwrap();
        let banning = tokio::spawn({
            let (url, bus) = (url.clone(), bus.clone());
            async move {
                let mut conn = crate::database::connect(&url).await.unwrap();
                crate::test_transaction::begin(&mut conn).await;
                ban(&bus, &mut conn, banner, person).await;
                crate::test_transaction::commit(&mut conn).await;
            }
        });
        tokio::time::sleep(WAIT).await;
        let waited = !banning.is_finished();
        crate::test_transaction::commit(&mut signing_in).await;
        banning.await.unwrap();
        let live = live_sign_ins(&mut setup, person).await;
        remove(setup, [person, banner]).await;
        assert!(waited, "the ban did not wait for the sign-in");
        assert_eq!(live, 0, "a sign-in made during the ban outlived it");
    }

    /// A sign-in begun while a ban is being made waits for it, and is then refused.
    #[tokio::test]
    async fn a_sign_in_waits_for_a_ban_under_way_and_is_refused() {
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let (mut setup, person, banner) = accounts(&url).await;
        let bus = TestBus::new().await;
        let mut banning = crate::database::connect(&url).await.unwrap();
        crate::test_transaction::begin(&mut banning).await;
        ban(&bus, &mut banning, banner, person).await;
        let signing_in = tokio::spawn({
            let url = url.clone();
            async move {
                let mut conn = crate::database::connect(&url).await.unwrap();
                crate::test_transaction::begin(&mut conn).await;
                let outcome = sign_in(&mut conn, person).await;
                if outcome.is_ok() {
                    crate::test_transaction::commit(&mut conn).await;
                } else {
                    crate::test_transaction::rollback(&mut conn).await;
                }
                outcome
            }
        });
        tokio::time::sleep(WAIT).await;
        let waited = !signing_in.is_finished();
        crate::test_transaction::commit(&mut banning).await;
        let outcome = signing_in.await.unwrap();
        let live = live_sign_ins(&mut setup, person).await;
        remove(setup, [person, banner]).await;
        assert!(waited, "the sign-in did not wait for the ban");
        assert!(
            matches!(outcome, Err(crate::Error::DeploymentBanned { .. })),
            "the sign-in was not refused: {outcome:?}"
        );
        assert_eq!(live, 0);
    }

    /// A bot is admitted while neither it nor its owner is banned, and refused once its owner is.
    #[tokio::test]
    async fn a_bot_is_refused_while_its_owner_is_banned() {
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let (mut setup, owner, banner) = accounts(&url).await;
        let bot = UserId::new();
        setup
            .batch_execute(&format!(
                r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at, bot, bot_owner)
                     VALUES ('{bot}', 'bot{bot}', '', now(), now(), true, '{owner}')"#,
                bot = bot.0,
                owner = owner.0,
            ))
            .await
            .unwrap();
        let before = admit_sign_in(&mut setup, bot).await;
        let bus = TestBus::new().await;
        crate::test_transaction::begin(&mut setup).await;
        ban(&bus, &mut setup, banner, owner).await;
        crate::test_transaction::commit(&mut setup).await;
        let after = admit_sign_in(&mut setup, bot).await;
        setup
            .batch_execute(&format!(r#"DELETE FROM "user" WHERE id = '{}'"#, bot.0))
            .await
            .unwrap();
        remove(setup, [owner, banner]).await;
        assert!(before.is_ok(), "{before:?}");
        assert!(
            matches!(after, Err(crate::Error::DeploymentBanned { .. })),
            "{after:?}"
        );
    }
}
