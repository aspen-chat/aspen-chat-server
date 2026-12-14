//! Notices: what one deployment tells another about that deployment's users, server to server.
//! A notice is a signed statement (`aspen-notice+jwt`) addressed to one user's home, POSTed to
//! `/api/v1/federation/notices` there, naming the user by their id at home. What it says is its
//! `kind`; a kind the receiver does not know it accepts and ignores (`spec/federation.md`).
//!
//! The kinds so far:
//! - `dmJoined`, from a host to a home: a deployment that hosts a DM tells each of its
//!   participants' homes that they are in it, when it is started with them or they are added to
//!   it, and the home tells their devices (`foreignDmJoined`), which sign in there if they are
//!   not and read it. A home passes it on only from deployments its user still uses, so one they
//!   left stays left.
//! - `accountDeleted`, from a home to the deployments its user used: the account is gone, and
//!   each retires its user from there (`app::user::retire`).
//! - `refused`, from a home to a deployment its user used: the home's standing answer about
//!   them there has become `refused` (`standing::standings_at`), because they were banned here
//!   ([`queue_refused`]), left it ([`queue_left`]), or the emigration gate closed to it
//!   ([`tell_refused_step`]), and it ends their sessions there at once
//!   (`standing::refuse`) rather than at its next standing pass.
//!
//! A notice is delivered by a job (`deliverNotice`, [`deliver_step`]), one per receiver, saved
//! in the transaction of the change it tells of, so a notice is never lost to a restart or a
//! receiver that is down for a while: each attempt signs it afresh, and the job keeps trying
//! with the jobs' backoff for about a day ([`MAX_ATTEMPTS`]) before giving up with a warning.
//! A `refused` notice is sent only while it is still true, so one delayed past the user's
//! signing in there again ends nothing (`still_refused`).

use crate::context::GlobalServerContext;
use crate::federation::keys::signing_key;
use crate::federation::received::{Received, Senders, Statement, receive};
use crate::federation::{Direction, Domain, FederationList, Subject, admits, jws, own_domain};
use crate::jobs::{Claimed, JobClass, JobKind, NewJob, Outcome, enqueue_many, last_attempt};
use crate::t;
use crate::{ChannelId, EventScope, UserId, publish_event};
use aspen_schema::{user, user_foreign_deployment};
use aspen_wire::message_enum::request::UserUpdateRequest;
use aspen_wire::message_enum::server_event::ServerEvent;
use chrono::DateTime;
use chrono::{Duration, Utc};
use diesel::prelude::*;
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use reqwest::StatusCode;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The `typ` of a notice.
const NOTICE_TYPE: &str = "aspen-notice+jwt";
/// How long a notice is good for once signed. Each delivery attempt signs it afresh, so the
/// lifetime need only cover the request.
const NOTICE_LIFETIME: Duration = Duration::minutes(2);
/// Where a home receives notices, under the API.
pub const NOTICES_PATH: &str = "/federation/notices";
/// How many times a notice is tried before it is given up: with the jobs' backoff (ten seconds
/// doubling to an hour, `jobs::backoff`), about a day, which is as long as a receiver's outage
/// is worth waiting out. The standing pass covers what a lost `accountDeleted` would have done
/// for users with a session there, and a DM its user will find on signing in there.
pub const MAX_ATTEMPTS: i32 = 32;

/// A notice about one user, to their home.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    /// The deployment telling.
    pub iss: Domain,
    /// The user's home.
    pub aud: Domain,
    /// The user's id at home.
    pub sub: Uuid,
    /// When it was signed, in seconds since the Unix epoch.
    pub iat: i64,
    /// When it stops being accepted, in seconds since the Unix epoch.
    pub exp: i64,
    /// Its id, which the receiver remembers until it expires so it is used once.
    pub jti: Uuid,
    #[serde(flatten)]
    pub about: About,
}

/// What a notice says.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum About {
    /// The user is in a DM on the deployment telling: started with them, or they were added.
    DmJoined {
        /// The DM, by the telling deployment's id.
        channel: ChannelId,
        /// Who started it or added them.
        by: Person,
    },
    /// The user deleted their account at home.
    AccountDeleted,
    /// The user's home no longer lets them use the deployment told: a standing answer about
    /// them would say `refused`.
    Refused,
    /// A kind this deployment does not know, sent by a newer one; accepted and ignored.
    #[serde(other)]
    Unknown,
}

/// Someone a notice names, as the telling deployment shows them.
#[aspen_wire::sent]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    /// Their username on the telling deployment.
    pub name: String,
    /// Their display name there; `null` for none.
    pub display_name: Option<String>,
}

impl Person {
    /// The same checks a name and display name chosen here pass, since a home shows them to
    /// its user as it would its own users'.
    fn check(&self) -> crate::Result<()> {
        crate::user::validate_username(&self.name)?;
        crate::user::validate_profile(&UserUpdateRequest {
            display_name: Some(self.display_name.clone()),
            ..UserUpdateRequest::default()
        })
    }
}

impl Statement for Notice {
    const TYPE: &'static str = NOTICE_TYPE;
    fn issuer(&self) -> &Domain {
        &self.iss
    }
    fn audience(&self) -> &Domain {
        &self.aud
    }
    fn issued_at(&self) -> i64 {
        self.iat
    }
    fn expires_at(&self) -> i64 {
        self.exp
    }
    fn id(&self) -> Uuid {
        self.jti
    }
}

/// One notice to deliver: what a `deliverNotice` job is given. The notice itself is signed when
/// the job runs, since a signature is good for minutes and a delivery may wait hours.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    /// The receiver: the user's home, or a deployment they used.
    pub to: Domain,
    /// The user's id at home.
    pub sub: Uuid,
    #[serde(flatten)]
    pub about: About,
}

/// Saves one `deliverNotice` job per receiver on `conn`, in the transaction of what they tell
/// of. A `dmJoined` is interactive, since the user's devices wait on it to sign in and read the
/// DM; a `refused` is urgent, as signing out those the gates no longer admit is (`shutOut`),
/// since until it arrives the user can still act there; an `accountDeleted` is cleaning up
/// after a decision made.
async fn queue(conn: &mut AsyncPgConnection, deliveries: Vec<Delivery>) -> crate::Result<()> {
    let jobs = deliveries
        .into_iter()
        .map(|delivery| {
            let class = match delivery.about {
                About::DmJoined { .. } => JobClass::Interactive,
                About::Refused => JobClass::Urgent,
                About::AccountDeleted | About::Unknown => JobClass::Normal,
            };
            NewJob::new(JobKind::DeliverNotice, class, &delivery)
        })
        .collect::<crate::Result<Vec<_>>>()?;
    enqueue_many(conn, jobs).await
}

/// Queues telling the homes of the users of `joined` from elsewhere that `by` put them in the
/// DM `channel` here, in the transaction that put them there. Nothing is queued where
/// federation is off or nobody in `joined` is from elsewhere.
pub async fn queue_dm(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    channel: ChannelId,
    joined: &[UserId],
    by: UserId,
) -> crate::Result<()> {
    if own_domain(&state.config.federation).is_none() {
        return Ok(());
    }
    let foreign: Vec<(Option<Domain>, Option<Uuid>)> = user::table
        .select((user::home_domain, user::home_id))
        .filter(user::id.eq_any(joined))
        .filter(user::id.ne(by))
        .filter(user::home_domain.is_not_null())
        .load(conn)
        .await?;
    if foreign.is_empty() {
        return Ok(());
    }
    let (name, display_name): (String, Option<String>) = user::table
        .select((user::name, user::display_name))
        .find(by)
        .first(conn)
        .await?;
    let deliveries = foreign
        .into_iter()
        .filter_map(|(home, home_id)| Some((home?, home_id?)))
        .map(|(to, sub)| Delivery {
            to,
            sub,
            about: About::DmJoined {
                channel,
                by: Person {
                    name: name.clone(),
                    display_name: display_name.clone(),
                },
            },
        })
        .collect();
    queue(conn, deliveries).await
}

/// Queues telling every other deployment `user_id`, one of this deployment's own, has used that
/// their account is gone, in the transaction that retires it (`app::user::retire`).
pub async fn queue_deleted(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    user_id: UserId,
) -> crate::Result<()> {
    if own_domain(&state.config.federation).is_none() {
        return Ok(());
    }
    let used: Vec<String> = user_foreign_deployment::table
        .select(user_foreign_deployment::domain)
        .filter(user_foreign_deployment::user.eq(user_id))
        .load(conn)
        .await?;
    let deliveries = used
        .iter()
        .filter_map(|domain| Domain::parse(domain).ok())
        .map(|to| Delivery {
            to,
            sub: user_id.0,
            about: About::AccountDeleted,
        })
        .collect();
    queue(conn, deliveries).await
}

/// Queues telling every other deployment each of `users`, this deployment's own, has used and
/// was not told so already that they are refused there, in the transaction that bans them
/// (`user_ban::ban_one`), and marks those deployments told
/// (`user_foreign_deployment.refused_at`, cleared when they sign in there again).
pub async fn queue_refused(conn: &mut AsyncPgConnection, users: &[UserId]) -> crate::Result<()> {
    let told: Vec<(UserId, String)> = diesel::update(
        user_foreign_deployment::table
            .filter(user_foreign_deployment::user.eq_any(users))
            .filter(user_foreign_deployment::refused_at.is_null()),
    )
    .set(user_foreign_deployment::refused_at.eq(diesel::dsl::now))
    .returning((
        user_foreign_deployment::user,
        user_foreign_deployment::domain,
    ))
    .get_results(conn)
    .await?;
    queue(conn, refusals(told)).await
}

/// Queues telling `domain` that `user`, who has just stopped using it, is refused there, in the
/// transaction that forgets it; `told_at` is when it was told so already, if it was, and then
/// nothing is queued.
pub async fn queue_left(
    conn: &mut AsyncPgConnection,
    user: UserId,
    domain: &Domain,
    told_at: Option<DateTime<Utc>>,
) -> crate::Result<()> {
    if told_at.is_some() {
        return Ok(());
    }
    queue(conn, refusals(vec![(user, domain.to_string())])).await
}

/// One `refused` delivery for each of `told`, a user and a deployment they used.
fn refusals(told: Vec<(UserId, String)>) -> Vec<Delivery> {
    told.into_iter()
        .filter_map(|(user, domain)| {
            Some(Delivery {
                to: Domain::parse(&domain).ok()?,
                sub: user.0,
                about: About::Refused,
            })
        })
        .collect()
}

/// Whether `sub`, one of this deployment's users, is still refused at `to`, as a standing answer
/// would say now. When they are not (they signed in there again, the ban was lifted, the gate
/// opened again), the mark that `to` was told is taken off, so a later refusal tells it again.
async fn still_refused(state: &GlobalServerContext, to: &Domain, sub: Uuid) -> crate::Result<bool> {
    let mut conn = state.connection_pool.get().await?;
    let lists = super::lists_of(&mut conn, std::slice::from_ref(to))
        .await?
        .remove(to)
        .unwrap_or_default();
    let standing =
        super::standing::standings_at(&mut conn, &state.settings().federation, to, &lists, &[sub])
            .await?;
    let refused = standing == [super::standing::Standing::Refused];
    if !refused {
        diesel::update(
            user_foreign_deployment::table
                .filter(user_foreign_deployment::user.eq(sub))
                .filter(user_foreign_deployment::domain.eq(to.as_str())),
        )
        .set(user_foreign_deployment::refused_at.eq(None::<DateTime<Utc>>))
        .execute(&mut conn)
        .await?;
    }
    Ok(refused)
}

/// Starts telling the deployments the emigration gates no longer let this deployment's users
/// use that its users there are refused, for a change to the gates or the lists they read: a
/// job saved in the caller's transaction (`tellRefused`, urgent, [`tell_refused_step`]).
pub async fn queue_tell_refused(conn: &mut AsyncPgConnection) -> crate::Result<()> {
    crate::jobs::enqueue(
        conn,
        NewJob::new(
            JobKind::TellRefused,
            JobClass::Urgent,
            &serde_json::Value::Null,
        )?,
    )
    .await?;
    Ok(())
}

/// How far a `tellRefused` job has come: the deployment it is at, by its domain as stored, and
/// the last of this deployment's users there it told of ([`Uuid::max`] once it told them all).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TellPosition {
    domain: String,
    after: Uuid,
}

impl Default for TellPosition {
    fn default() -> Self {
        TellPosition {
            domain: String::new(),
            after: Uuid::nil(),
        }
    }
}

/// How many users one step of a `tellRefused` job tells of.
const TELL_BATCH: i64 = 100;
/// How many deployments one step of a `tellRefused` job decides on, the gates admitting them or
/// not, before it saves how far it came.
const TELL_DOMAINS: i64 = 64;

/// The deployments, from `$1` on in the order of their domains, that some of this deployment's
/// users use and have not been told are refused at, at most `$2` of them, stepping from one to
/// the next through `user_foreign_deployment_untold`.
const UNTOLD_DOMAINS_SQL: &str = r#"
WITH RECURSIVE d AS (
    (SELECT f.domain FROM user_foreign_deployment f
     WHERE f.refused_at IS NULL AND f.domain >= $1 ORDER BY f.domain LIMIT 1)
    UNION ALL
    SELECT (SELECT f.domain FROM user_foreign_deployment f
            WHERE f.refused_at IS NULL AND f.domain > d.domain ORDER BY f.domain LIMIT 1)
    FROM d WHERE d.domain IS NOT NULL
)
SELECT domain FROM d WHERE domain IS NOT NULL LIMIT $2"#;

/// Marks told the first `$4` users of `$1` after `$2`, of those not told yet, who are bots or
/// not as `$3` lists, returning them.
const TELL_SQL: &str = r#"
UPDATE user_foreign_deployment f SET refused_at = now()
FROM (SELECT t."user" FROM user_foreign_deployment t JOIN "user" u ON u.id = t."user"
      WHERE t.domain = $1 AND t.refused_at IS NULL AND t."user" > $2
        AND u.bot = ANY($3) AND u.deleted_at IS NULL
      ORDER BY t."user" LIMIT $4) picked
WHERE f.domain = $1 AND f."user" = picked."user" AND f.refused_at IS NULL
RETURNING f."user""#;

/// One step of telling the deployments the emigration gates no longer let this deployment's
/// users use: the gates are decided afresh per deployment, from the settings' row rather than
/// this server's copy, which may not yet have followed the change that saved the job, and a
/// batch of the users there not told yet are marked told and a `refused` notice queued for
/// each, in one transaction with how far the job came. Those told stay marked until they sign
/// in there again, so a later change to the gates tells nobody twice.
pub async fn tell_refused_step(
    state: &GlobalServerContext,
    job: &Claimed,
) -> crate::Result<Outcome> {
    let at: TellPosition = job.progress()?.unwrap_or_default();
    let id = job.id;
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            match tell_refused(conn.as_mut(), &at).await? {
                Some(next) => {
                    crate::jobs::checkpoint(conn.as_mut(), id, &next).await?;
                    Ok(Outcome::Continue)
                }
                None => Ok(Outcome::Done),
            }
        }
        .scope_boxed()
    })
    .await
}

/// One step's work of [`tell_refused_step`] from `at`, on `conn`: where the next step goes on
/// from, or `None` when there is nothing more to tell.
async fn tell_refused(
    conn: &mut AsyncPgConnection,
    at: &TellPosition,
) -> crate::Result<Option<TellPosition>> {
    use diesel::sql_types::{Array, BigInt, Bool, Text};
    #[derive(QueryableByName)]
    struct Untold {
        #[diesel(sql_type = Text)]
        domain: String,
    }
    #[derive(QueryableByName)]
    struct Told {
        #[diesel(sql_type = diesel::sql_types::Uuid)]
        user: Uuid,
    }
    let domains: Vec<String> = diesel::sql_query(UNTOLD_DOMAINS_SQL)
        .bind::<Text, _>(&at.domain)
        .bind::<BigInt, _>(TELL_DOMAINS)
        .load::<Untold>(conn)
        .await?
        .into_iter()
        .map(|untold| untold.domain)
        .collect();
    let Some(last) = domains.last().cloned() else {
        return Ok(None);
    };
    let policy = crate::deployment_settings::load(conn).await?.federation;
    let parsed: Vec<Domain> = domains
        .iter()
        .filter_map(|domain| Domain::parse(domain).ok())
        .collect();
    let lists = super::lists_of(conn, &parsed).await?;
    for domain in &parsed {
        let on = lists.get(domain).map(Vec::as_slice).unwrap_or_default();
        let bots: Vec<bool> = [(Subject::Users, false), (Subject::Bots, true)]
            .into_iter()
            .filter(|(subject, _)| !admits(&policy, *subject, Direction::Emigration, on))
            .map(|(_, bot)| bot)
            .collect();
        if bots.is_empty() {
            continue;
        }
        let after = if domain.as_str() == at.domain {
            at.after
        } else {
            Uuid::nil()
        };
        let told: Vec<Uuid> = diesel::sql_query(TELL_SQL)
            .bind::<Text, _>(domain.as_str())
            .bind::<diesel::sql_types::Uuid, _>(after)
            .bind::<Array<Bool>, _>(&bots)
            .bind::<BigInt, _>(TELL_BATCH)
            .load::<Told>(conn)
            .await?
            .into_iter()
            .map(|told| told.user)
            .collect();
        let Some(furthest) = told.iter().max().copied() else {
            continue;
        };
        let full = i64::try_from(told.len()).unwrap_or(i64::MAX) >= TELL_BATCH;
        queue(
            conn,
            told.into_iter()
                .map(|sub| Delivery {
                    to: domain.clone(),
                    sub,
                    about: About::Refused,
                })
                .collect(),
        )
        .await?;
        return Ok(Some(TellPosition {
            domain: domain.to_string(),
            after: if full { furthest } else { Uuid::max() },
        }));
    }
    if i64::try_from(domains.len()).unwrap_or(i64::MAX) < TELL_DOMAINS {
        return Ok(None);
    }
    Ok(Some(TellPosition {
        domain: last,
        after: Uuid::max(),
    }))
}

/// What a receiver's answer to a notice means for its delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Taken,
    /// Refused for a reason another attempt would meet again.
    Refused,
    /// Not taken this time; a later attempt may be.
    NotTaken,
}

impl Answer {
    /// Of the refusals (`4xx`), four pass on their own, so their notice is tried again: `401`,
    /// which a receiver gives a statement it could not verify when it came (its sender was
    /// contacted moments before, or the two clocks disagree; each attempt signs afresh), `408`,
    /// `425`, and `429`. Every other refusal is final, and anything that is neither success
    /// nor refusal is a receiver that could not answer.
    fn of(status: StatusCode) -> Self {
        match status {
            status if status.is_success() => Answer::Taken,
            StatusCode::UNAUTHORIZED
            | StatusCode::REQUEST_TIMEOUT
            | StatusCode::TOO_EARLY
            | StatusCode::TOO_MANY_REQUESTS => Answer::NotTaken,
            status if status.is_client_error() => Answer::Refused,
            _ => Answer::NotTaken,
        }
    }
}

/// One attempt of a `deliverNotice` job: signs the notice and POSTs it to its receiver. Taken,
/// or refused for good, the job is done ([`Answer`]); otherwise it fails, to be tried again
/// after the jobs' backoff, until on its last attempt it is given up with a warning. Without
/// federation, or a signing key, there is nothing to deliver.
pub async fn deliver_step(state: &GlobalServerContext, job: &Claimed) -> crate::Result<Outcome> {
    let Delivery { to, sub, about } = job.payload()?;
    let Some(here) = own_domain(&state.config.federation) else {
        return Ok(Outcome::Done);
    };
    let Some(key) = signing_key(state.connection_pool.get().await?.as_mut()).await? else {
        return Ok(Outcome::Done);
    };
    if matches!(about, About::Refused) && !still_refused(state, &to, sub).await? {
        return Ok(Outcome::Done);
    }
    let now = Utc::now();
    let notice = key.sign(
        NOTICE_TYPE,
        &Notice {
            iss: here,
            aud: to.clone(),
            sub,
            iat: now.timestamp(),
            exp: (now + NOTICE_LIFETIME).timestamp(),
            jti: Uuid::new_v4(),
            about,
        },
    )?;
    let url = format!("https://{to}{}{NOTICES_PATH}", aspen_wire::API_PREFIX);
    let body = serde_json::json!({ "notice": notice });
    let failure = match state.federation_client.post(&url).json(&body).send().await {
        Ok(response) => match Answer::of(response.status()) {
            Answer::Taken => return Ok(Outcome::Done),
            Answer::Refused => {
                tracing::info!(%to, status = %response.status(), "a deployment refused a notice");
                return Ok(Outcome::Done);
            }
            Answer::NotTaken => format!("answered {}", response.status()),
        },
        Err(error) => error.to_string(),
    };
    if last_attempt(job) {
        tracing::warn!(%to, attempts = job.attempts, %failure, "gave up delivering a notice");
        return Ok(Outcome::Done);
    }
    tracing::info!(%to, %failure, "a deployment could not take a notice");
    Err(crate::Error::DeploymentUnreachable(t!(
        "federationNoAnswer",
        domain = to.as_str()
    )))
}

/// Takes a notice from another deployment: about one of this deployment's users, from a
/// deployment they use, or about one of that deployment's users signed in here, from their home.
/// A notice is taken from a deployment a gate admits, and an `accountDeleted` or `refused`
/// notice, which only takes away, also from any whose key is pinned here, so a home closed off
/// since its users arrived may still retire them or end their sessions.
pub async fn receive_notice(state: &GlobalServerContext, token: &str) -> crate::Result<()> {
    const DIRECTIONS: &[Direction] = &[Direction::Emigration, Direction::Immigration];
    // The kind read before the signature is checked only chooses which senders to hear; the
    // claims acted on are those that verify, which are the same claims.
    let only_takes_away = jws::parse(token)
        .ok()
        .and_then(|unverified| unverified.peek::<Notice>().ok())
        .is_some_and(|notice| matches!(notice.about, About::AccountDeleted | About::Refused));
    let senders = if only_takes_away {
        Senders::AdmittedOrPinned(DIRECTIONS)
    } else {
        Senders::Admitted(DIRECTIONS)
    };
    let Received {
        claims,
        from,
        lists,
    } = receive::<Notice>(state, token, senders).await?;
    match claims.about {
        About::DmJoined { channel, by } => {
            // Taken, as every notice that verifies is, but not passed on.
            if let Err(error) = by.check() {
                tracing::info!(%from, %error, "ignored a notice naming someone in a way this deployment does not accept");
                return Ok(());
            }
            dm_joined(state, &from, &lists, claims.sub, channel, by).await
        }
        About::AccountDeleted => account_deleted(state, &from, claims.sub).await,
        About::Refused => refused(state, &from, claims.sub).await,
        About::Unknown => Ok(()),
    }
}

/// One of this deployment's users is in a DM on `from`: their devices hear of it while they
/// still use `from`.
async fn dm_joined(
    state: &GlobalServerContext,
    from: &Domain,
    lists: &[FederationList],
    sub: Uuid,
    channel: ChannelId,
    by: Person,
) -> crate::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    let found: Option<(UserId, bool)> = user::table
        .select((user::id, user::bot))
        .filter(user::id.eq(sub))
        .filter(user::home_domain.is_null())
        .filter(user::deleted_at.is_null())
        .first(&mut conn)
        .await
        .optional()?;
    let Some((user_id, bot)) = found else {
        return Ok(());
    };
    let subject = if bot { Subject::Bots } else { Subject::Users };
    let uses = diesel::select(diesel::dsl::exists(
        user_foreign_deployment::table
            .filter(user_foreign_deployment::user.eq(user_id))
            .filter(user_foreign_deployment::domain.eq(from.as_str())),
    ))
    .get_result::<bool>(&mut conn)
    .await?;
    if !uses
        || !admits(
            &state.settings().federation,
            subject,
            Direction::Emigration,
            lists,
        )
    {
        return Ok(());
    }
    publish_event(
        state,
        &mut conn,
        EventScope::User(user_id),
        &ServerEvent::ForeignDmJoined {
            domain: from.to_string(),
            channel,
            by_name: by.name,
            by_display_name: by.display_name,
        },
    )
    .await
}

/// A user from `from` deleted their account there: their user here is retired. Any home whose
/// key is pinned here may say so of its own users, whatever the gates now say, since it only
/// takes away.
async fn account_deleted(
    state: &GlobalServerContext,
    from: &Domain,
    sub: Uuid,
) -> crate::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    let found: Option<UserId> = user::table
        .select(user::id)
        .filter(user::home_domain.eq(from))
        .filter(user::home_id.eq(sub))
        .filter(user::deleted_at.is_null())
        .first(&mut conn)
        .await
        .optional()?;
    let Some(user_id) = found else {
        return Ok(());
    };
    let retired = conn
        .transaction(|conn| crate::user::retire(state, conn, user_id).scope_boxed())
        .await?;
    retired.finish(state).await;
    tracing::info!(%from, user = %user_id.0, "retired a user whose home account was deleted");
    Ok(())
}

/// A user from `from` may no longer be here, their home says: their sessions here end at once,
/// as at a standing pass that heard `refused` of them. Any home whose key is pinned here may
/// say so of its own users, whatever the gates now say, since it only takes away.
async fn refused(state: &GlobalServerContext, from: &Domain, sub: Uuid) -> crate::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    let found: Option<UserId> = user::table
        .select(user::id)
        .filter(user::home_domain.eq(from))
        .filter(user::home_id.eq(sub))
        .filter(user::deleted_at.is_null())
        .first(&mut conn)
        .await
        .optional()?;
    let Some(user_id) = found else {
        return Ok(());
    };
    super::standing::refuse(state, &mut conn, user_id).await?;
    tracing::info!(%from, user = %user_id.0, "ended the sessions of a user whose home refuses them here");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_refusals_that_will_not_pass_end_a_delivery() {
        for (status, answer) in [
            (200, Answer::Taken),
            (202, Answer::Taken),
            (400, Answer::Refused),
            (403, Answer::Refused),
            (404, Answer::Refused),
            (410, Answer::Refused),
            (422, Answer::Refused),
            (401, Answer::NotTaken),
            (408, Answer::NotTaken),
            (425, Answer::NotTaken),
            (429, Answer::NotTaken),
            (302, Answer::NotTaken),
            (500, Answer::NotTaken),
            (503, Answer::NotTaken),
        ] {
            let status = StatusCode::from_u16(status).unwrap();
            assert_eq!(Answer::of(status), answer, "{status}");
        }
    }

    #[test]
    fn notices_of_every_known_kind_and_of_kinds_to_come_read() {
        let known: Notice = serde_json::from_str(include_str!(
            "../../../../spec/fixtures/federation/notice-dm-joined.json"
        ))
        .unwrap();
        assert!(matches!(known.about, About::DmJoined { .. }));
        let refused: Notice = serde_json::from_str(include_str!(
            "../../../../spec/fixtures/federation/notice-refused.json"
        ))
        .unwrap();
        assert!(matches!(refused.about, About::Refused));
        let future: Notice = serde_json::from_str(include_str!(
            "../../../../spec/fixtures/federation/notice-from-newer.json"
        ))
        .unwrap();
        assert!(matches!(future.about, About::Unknown));
    }

    /// The `refused` notices saved for `to`, by the user's id.
    async fn refusals_to(conn: &mut AsyncPgConnection, to: &str) -> Vec<Uuid> {
        #[derive(QueryableByName)]
        struct Sub {
            #[diesel(sql_type = diesel::sql_types::Uuid)]
            sub: Uuid,
        }
        let mut subs: Vec<Uuid> = diesel::sql_query(
            "SELECT (payload->>'sub')::uuid AS sub FROM job WHERE kind = 'deliverNotice' \
             AND payload->>'kind' = 'refused' AND payload->>'to' = $1",
        )
        .bind::<diesel::sql_types::Text, _>(to)
        .load::<Sub>(conn)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.sub)
        .collect();
        subs.sort();
        subs
    }

    /// Runs against the database `DATABASE_URL` names, inside a transaction that is never
    /// committed; without one it checks nothing.
    #[tokio::test]
    async fn a_ban_tells_each_deployment_used_once() {
        use diesel_async::SimpleAsyncConnection;
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let (person, bot) = (Uuid::new_v4(), Uuid::new_v4());
        conn.batch_execute(&format!(
            r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at)
                 VALUES ('{person}', 'ban-told-person', '', now(), now());
               INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at, bot,
                 bot_owner) VALUES ('{bot}', 'ban-told-bot', '', now(), now(), true, '{person}');
               INSERT INTO user_foreign_deployment ("user", domain, refused_at) VALUES
                 ('{person}', 'a.ban-told.test', NULL), ('{person}', 'b.ban-told.test', NULL),
                 ('{person}', 'told.ban-told.test', now()), ('{bot}', 'a.ban-told.test', NULL);"#
        ))
        .await
        .unwrap();
        queue_refused(&mut conn, &[UserId(person), UserId(bot)])
            .await
            .unwrap();
        let mut both = vec![person, bot];
        both.sort();
        assert_eq!(refusals_to(&mut conn, "a.ban-told.test").await, both);
        assert_eq!(
            refusals_to(&mut conn, "b.ban-told.test").await,
            vec![person]
        );
        assert!(
            refusals_to(&mut conn, "told.ban-told.test")
                .await
                .is_empty()
        );
        // A second ban while they are still refused there tells nobody again.
        queue_refused(&mut conn, &[UserId(person)]).await.unwrap();
        assert_eq!(
            refusals_to(&mut conn, "b.ban-told.test").await,
            vec![person]
        );
    }

    /// Runs against the database `DATABASE_URL` names, inside a transaction that is never
    /// committed; without one it checks nothing.
    #[tokio::test]
    async fn a_closed_gate_tells_each_deployment_it_shuts_out_in_batches() {
        use diesel_async::SimpleAsyncConnection;
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        // People's gate blocks `shut.gate-told.test`, bots' is open. 250 people and a bot use
        // it, one of the people told already; another deployment, not blocked, is used too.
        let owner = Uuid::new_v4();
        conn.batch_execute(&format!(
            r#"UPDATE deployment_settings SET users_emigration = 'blockList',
                 bots_emigration = 'open', users_shared_list = false,
                 federation_domain = 'here.gate-told.test';
               INSERT INTO federated_deployment (domain, origin)
                 VALUES ('shut.gate-told.test', 'administrator');
               INSERT INTO federation_list_entry (domain, list)
                 VALUES ('shut.gate-told.test', 'usersEmigrationBlock');
               INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at)
                 SELECT gen_random_uuid(), 'gate-told-' || g, '', now(), now()
                 FROM generate_series(1, 250) g;
               INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at)
                 VALUES ('{owner}', 'gate-told-owner', '', now(), now());
               INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at, bot,
                 bot_owner) VALUES (gen_random_uuid(), 'gate-told-bot', '', now(), now(), true,
                 '{owner}');
               INSERT INTO user_foreign_deployment ("user", domain)
                 SELECT id, 'shut.gate-told.test' FROM "user" WHERE name LIKE 'gate-told-%'
                   AND name <> 'gate-told-owner';
               INSERT INTO user_foreign_deployment ("user", domain)
                 SELECT id, 'open.gate-told.test' FROM "user" WHERE name LIKE 'gate-told-%';
               UPDATE user_foreign_deployment SET refused_at = now()
                 WHERE domain = 'shut.gate-told.test' AND "user" =
                   (SELECT id FROM "user" WHERE name = 'gate-told-1');"#
        ))
        .await
        .unwrap();
        let mut at = TellPosition::default();
        let mut steps = 0;
        while let Some(next) = tell_refused(&mut conn, &at).await.unwrap() {
            assert!(next != at, "a step went nowhere from {at:?}");
            at = next;
            steps += 1;
            assert!(steps < 1000);
        }
        let told = refusals_to(&mut conn, "shut.gate-told.test").await;
        assert_eq!(told.len(), 249);
        let mut deduped = told.clone();
        deduped.dedup();
        assert_eq!(deduped, told);
        // Three batches at the least, for 249 people at a hundred a step.
        assert!(steps >= 3, "{steps}");
        assert!(
            refusals_to(&mut conn, "open.gate-told.test")
                .await
                .is_empty()
        );
        // The bot, whose gate is open, is neither told of nor marked.
        let untold: i64 = user_foreign_deployment::table
            .inner_join(user::table)
            .filter(user_foreign_deployment::domain.eq("shut.gate-told.test"))
            .filter(user_foreign_deployment::refused_at.is_null())
            .filter(user::bot)
            .count()
            .get_result(&mut conn)
            .await
            .unwrap();
        assert_eq!(untold, 1);
        // A later change to the gates tells nobody twice.
        let mut again = TellPosition::default();
        while let Some(next) = tell_refused(&mut conn, &again).await.unwrap() {
            again = next;
        }
        assert_eq!(
            refusals_to(&mut conn, "shut.gate-told.test").await.len(),
            249
        );
    }
}
