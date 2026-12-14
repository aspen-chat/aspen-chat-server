//! Whether the users from elsewhere signed in here are still in good standing at home. About
//! every `[federation] standing_interval_seconds`, this deployment asks each home, in one signed
//! request per home (`aspen-standing-request+jwt`, POSTed to `/api/v1/federation/standing`),
//! about its users with a session here, and, with the room a pass has left, those without one
//! ([`Pool`]), and the home answers with a signed statement (`aspen-standing+jwt`) saying, for
//! each:
//! - `good`: the account exists and its home still lets it use this deployment; it is confirmed.
//! - `gone`: the account was deleted; its user here is retired.
//! - `refused`: its home no longer lets it use this deployment (the user left it, the home's
//!   emigration gate closed to it, or the home banned them or a bot's owner, `app::user_ban`);
//!   its sessions here end ([`refuse`]), and it may sign in again if that changes. A home says
//!   so at once too, by a `refused` notice (`app::federation::notices`), which this deployment
//!   acts on as on this answer.
//!
//! A home answers only for users who signed in at the asker (`user_foreign_deployment`), and
//! says `refused` of anyone else, so an answer reveals nothing of accounts the asker was never
//! given ([`standings_at`]).
//!
//! A standing this deployment does not know it takes as `refused`. Sessions also end when this
//! deployment's own immigration gate no longer admits the home, at once when the gate or a list
//! changes ([`shut_out`]) and at each pass; when the home is suspended for presenting a key
//! nothing vouches for, at once ([`shut_out`] given the home) and at each pass; and when the
//! home has gone unreached for `standing_grace_seconds`.
//!
//! Each pass is a recurring job ([`pass_step`]), so one server does it at a time, while any gate is
//! open. It reads again the documents of the deployments in use that a gate admits
//! ([`refresh_documents`]), so a key one replaced stops verifying here within an interval, and
//! beside that, while an immigration gate admits anyone, asks the homes, [`CONCURRENCY`] at a time
//! and each within [`BUDGET`], so slow homes delay no one else; then it forgets deployments
//! contacted once and never used (`directory::prune_unused`). A deployment that fails is left alone
//! for a while, the wait doubling with each failure in a row up to an interval; its users still
//! lose their sessions once unconfirmed for the grace.

use crate::UserId;
use crate::context::GlobalServerContext;
use crate::events::Publishing;
use crate::federation::contact::{ContactOutcome, contact};
use crate::federation::keys::{SigningKey, signing_key};
use crate::federation::received::{Received, Senders, Statement, receive};
use crate::federation::{
    Direction, Domain, FederationList, FederationPolicy, Subject, admits, jws, lists_of, own_domain,
};
use aspen_schema::{federated_deployment, refresh_token, user, user_foreign_deployment};
use chrono::{DateTime, Duration, Utc};
use diesel::prelude::*;
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use futures_util::StreamExt as _;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

const REQUEST_TYPE: &str = "aspen-standing-request+jwt";
const ANSWER_TYPE: &str = "aspen-standing+jwt";
/// Where a home answers for its users, under the API.
pub const STANDING_PATH: &str = "/federation/standing";
/// How long a request or an answer is good for once signed.
const LIFETIME: Duration = Duration::minutes(2);
/// The most users one request asks about, and the most one answer answers for: as many as fit,
/// request and answer alike, within the longest statement any version of Aspen reads
/// (`jws::MAX_LENGTH`). A user takes 68 bytes of an answer (`{"sub":"…","standing":"refused"},`)
/// and base64 makes that 91; the two domains, the other claims, the header, and the signature
/// (4,498 bytes of it) take at most about 5.3 KiB more. At 128 users an answer is at most about
/// 16.7 KiB, which leaves room for standings a newer home names at greater length.
pub const MAX_USERS: usize = 128;
/// The largest answer read: its statement, and the JSON around it.
const MAX_ANSWER_BYTES: usize = jws::MAX_LENGTH + 1024;

/// A deployment asks one home about the home's users signed in there.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StandingRequest {
    /// The deployment asking.
    pub iss: Domain,
    /// The users' home, asked.
    pub aud: Domain,
    /// When it was signed, in seconds since the Unix epoch.
    pub iat: i64,
    /// When it stops being accepted, in seconds since the Unix epoch.
    pub exp: i64,
    /// Its id, which the receiver remembers until it expires so it is used once.
    pub jti: Uuid,
    /// The users asked about, by their ids at home.
    pub users: Vec<Uuid>,
}

/// A home answers for its users.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StandingAnswer {
    /// The home answering.
    pub iss: Domain,
    /// The deployment that asked.
    pub aud: Domain,
    /// When it was signed, in seconds since the Unix epoch.
    pub iat: i64,
    /// When it stops being accepted, in seconds since the Unix epoch.
    pub exp: i64,
    /// Its id, which the receiver remembers until it expires so it is used once.
    pub jti: Uuid,
    /// How each user asked about stands.
    pub users: Vec<UserStanding>,
}

/// How one user stands at home.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserStanding {
    /// The user's id at home.
    pub sub: Uuid,
    /// Whether their account is in good standing, gone, or refused to the asking deployment.
    pub standing: Standing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Standing {
    Good,
    Gone,
    Refused,
    /// A standing this deployment does not know, from a newer home; taken as `refused`.
    #[serde(other)]
    Unknown,
}

macro_rules! statement {
    ($type:ty, $typ:expr) => {
        impl Statement for $type {
            const TYPE: &'static str = $typ;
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
    };
}
statement!(StandingRequest, REQUEST_TYPE);
statement!(StandingAnswer, ANSWER_TYPE);

async fn sign<T: Serialize>(
    conn: &mut AsyncPgConnection,
    typ: &str,
    claims: &T,
) -> crate::Result<String> {
    let key = signing_key(conn).await?.ok_or_else(|| {
        crate::Error::Config(config::ConfigError::Message("no federation key yet".into()))
    })?;
    key.sign(typ, claims)
}

// ---------------------------------------------------------------------------
// At home: answering for this deployment's users
// ---------------------------------------------------------------------------

/// Answers another deployment's request about this deployment's users signed in there.
pub async fn answer(state: &GlobalServerContext, token: &str) -> crate::Result<String> {
    let Received {
        claims,
        from,
        lists,
    } = receive::<StandingRequest>(state, token, Senders::Admitted(&[Direction::Emigration]))
        .await?;
    let here = own_domain(&state.config.federation)
        .ok_or_else(|| crate::Error::FederationRefused(crate::t!("federationOff")))?;
    // A request asking about more users is answered for the first of them, so the answer fits
    // in a statement; the rest go unanswered, which the asker takes as no news of them.
    let asked: Vec<Uuid> = claims.users.into_iter().take(MAX_USERS).collect();
    let mut conn = state.connection_pool.get().await?;
    let standings = standings_at(
        &mut conn,
        &state.settings().federation,
        &from,
        &lists,
        &asked,
    )
    .await?;
    let users = asked
        .into_iter()
        .zip(standings)
        .map(|(sub, standing)| UserStanding { sub, standing })
        .collect();
    let now = Utc::now();
    sign(
        &mut conn,
        ANSWER_TYPE,
        &StandingAnswer {
            iss: here,
            aud: from,
            iat: now.timestamp(),
            exp: (now + LIFETIME).timestamp(),
            jti: Uuid::new_v4(),
            users,
        },
    )
    .await
}

/// What this deployment says to `to`, a deployment on `lists` here, of each of `asked`, ids of
/// its own users, in order: what a standing answer says, and what decides whether a `refused`
/// notice is still true when it is delivered (`notices::deliver_step`), so the two never differ.
///
/// Only users who signed in at `to` are answered for, so an answer tells `to` nothing of an
/// account it was never given: whether it exists, was deleted, or is banned. Everyone else is
/// `refused`, whatever is true of them, which is also what one who left `to` is. A user shut
/// out here (banned, or a bot whose owner is banned, `user_ban::shut_out`) is `refused`, as is
/// one the emigration gate no longer lets use `to`.
pub(crate) async fn standings_at(
    conn: &mut AsyncPgConnection,
    policy: &FederationPolicy,
    to: &Domain,
    lists: &[FederationList],
    asked: &[Uuid],
) -> crate::Result<Vec<Standing>> {
    let found: Vec<(UserId, bool, bool, bool)> = user::table
        .select((
            user::id,
            user::bot,
            user::deleted_at.is_not_null(),
            crate::user_ban::shut_out(),
        ))
        .filter(user::id.eq_any(asked))
        .filter(user::home_domain.is_null())
        .filter(diesel::dsl::exists(
            user_foreign_deployment::table
                .filter(user_foreign_deployment::user.eq(user::id))
                .filter(user_foreign_deployment::domain.eq(to.as_str())),
        ))
        .load(conn)
        .await?;
    Ok(asked
        .iter()
        .map(|sub| match found.iter().find(|(id, ..)| id.0 == *sub) {
            None => Standing::Refused,
            Some((_, _, true, _)) => Standing::Gone,
            Some((_, bot, false, shut_out)) => {
                let subject = if *bot { Subject::Bots } else { Subject::Users };
                if !shut_out && admits(policy, subject, Direction::Emigration, lists) {
                    Standing::Good
                } else {
                    Standing::Refused
                }
            }
        })
        .collect())
}

// ---------------------------------------------------------------------------
// As a host: asking about the users from elsewhere signed in here
// ---------------------------------------------------------------------------

/// How many homes a pass asks at once, and how many deployments it reads the documents of at
/// once, so a few slow ones hold up no one else.
const CONCURRENCY: usize = 16;
/// The most foreign users one pass asks about; the rest are due at the next.
const MAX_DUE_PER_PASS: i64 = 5000;
/// The most homes one pass asks; the homes whose users have been due longest are asked first,
/// so the rest come first at the next pass. As many as [`CONCURRENCY`] homes at a time can ask
/// within [`CONFIRM_BUDGET`] if each takes all of [`BUDGET`].
const MAX_HOMES_PER_PASS: i64 = 192;
/// The longest a pass spends asking one home about its users, over all of its chunks: those not
/// asked by then are left due for the next pass, so a home that answers slowly holds up only
/// its own users, and holds a place in [`CONCURRENCY`] for no longer than this.
const HOME_BUDGET: std::time::Duration = std::time::Duration::from_secs(60);
/// The longest a pass spends asking homes about their users: chunks not asked by then are left
/// due for the next pass, and count against no home.
const CONFIRM_BUDGET: std::time::Duration = std::time::Duration::from_secs(240);
/// The longest a pass waits on one deployment: for all of a home's answers, or for its
/// document. A home that takes longer is taken as unreached.
const BUDGET: std::time::Duration = std::time::Duration::from_secs(20);
/// The longest a pass spends reading documents again, however many are due.
const REFRESH_BUDGET: std::time::Duration = std::time::Duration::from_secs(120);

/// How often a pass runs: every `standing_interval_seconds`, and at least every five minutes,
/// so a home failing is tried again within its backoff.
pub fn pass_every(config: &crate::aspen_config::FederationConfig) -> std::time::Duration {
    std::time::Duration::from_secs(config.standing_interval_seconds.clamp(1, 300))
}

/// One pass (`jobs::JobKind::ConfirmStanding`, recurring every [`pass_every`]), while any gate is
/// open: the documents of the deployments a gate admits are read again, so a key they replaced
/// stops verifying here, and each foreign user's home is asked whether they may still be here,
/// those due the longest first. One server runs a pass at a time, as every job runs; which homes
/// and documents are failing is remembered by each server (`StandingBackoff`), so one taking
/// over starts afresh.
pub async fn pass_step(
    state: &GlobalServerContext,
    _job: &crate::jobs::Claimed,
) -> crate::Result<crate::jobs::Outcome> {
    if state.settings().federation.enabled() {
        let mut backoff = state.standing_backoff.lock().await;
        pass(state, &mut backoff).await?;
    }
    Ok(crate::jobs::Outcome::Done)
}

/// What one server remembers between passes of which deployments are failing.
pub struct StandingBackoff(Backoffs);

impl StandingBackoff {
    pub fn new(config: &crate::aspen_config::FederationConfig) -> Self {
        let every = pass_every(config);
        let longest = std::time::Duration::from_secs(config.standing_interval_seconds.max(1));
        StandingBackoff(Backoffs {
            documents: Backoff::new(every, longest),
            homes: Backoff::new(every, longest),
        })
    }
}

/// Who a pass leaves alone for now: deployments whose documents could not be read, and homes
/// that did not answer.
struct Backoffs {
    documents: Backoff,
    homes: Backoff,
}

/// The deployments that did not answer the last time they were tried, and when each may be
/// tried again: the wait doubles from `first` with each failure in a row, up to `longest`. It
/// belongs to the server doing passes; another server taking over starts afresh.
struct Backoff {
    first: std::time::Duration,
    longest: std::time::Duration,
    failing: HashMap<Domain, (u32, tokio::time::Instant)>,
}

impl Backoff {
    fn new(first: std::time::Duration, longest: std::time::Duration) -> Self {
        Backoff {
            first,
            longest: longest.max(first),
            failing: HashMap::new(),
        }
    }

    /// Whether `domain` may be tried now.
    fn ready(&self, domain: &Domain) -> bool {
        self.failing
            .get(domain)
            .is_none_or(|(_, after)| *after <= tokio::time::Instant::now())
    }

    /// How many times in a row `domain` has failed, which orders who is tried first.
    fn failures(&self, domain: &Domain) -> u32 {
        self.failing
            .get(domain)
            .map_or(0, |(failures, _)| *failures)
    }

    fn record(&mut self, domain: &Domain, reached: bool) {
        if reached {
            self.failing.remove(domain);
            return;
        }
        let failures = self.failures(domain).saturating_add(1);
        let wait = self
            .first
            .saturating_mul(2u32.saturating_pow(failures - 1))
            .min(self.longest);
        self.failing.insert(
            domain.clone(),
            (failures, tokio::time::Instant::now() + wait),
        );
    }
}

/// Does what is due, if no other server is doing so: reads again the documents of the
/// deployments in use that a gate admits while it asks every home about its users here who are
/// due, then forgets the deployments recorded on first contact that went unused
/// (`directory::prune_unused`).
async fn pass(state: &GlobalServerContext, backoff: &mut StandingBackoff) -> crate::Result<()> {
    // The two run side by side, so however many documents are due, homes are asked about their
    // users within the pass.
    let Backoffs { documents, homes } = &mut backoff.0;
    let confirming = async {
        if state.settings().federation.admits_anyone() {
            confirm_users(state, homes).await
        } else {
            Ok(())
        }
    };
    let (refreshed, confirmed) = tokio::join!(refresh_documents(state, documents), confirming);
    refreshed?;
    confirmed?;
    let mut conn = state.connection_pool.get().await?;
    let pruned = super::directory::prune_unused(conn.as_mut()).await?;
    if pruned > 0 {
        tracing::info!(pruned, "forgot deployments contacted once and never used");
    }
    Ok(())
}

/// Reads again the document of every deployment in use (`directory::IN_USE_SQL`) that a gate
/// admits, whose key is pinned and that was last contacted more than `standing_interval_seconds`
/// ago, as [`contact`] does: a key handed over to is followed, so the key it replaced stops
/// verifying here, and a key nothing vouches for suspends the deployment and signs its users out
/// (`contact::record_contact`). A deployment no gate admits, or not in use, is not contacted.
/// The longest contacted first, and all within [`REFRESH_BUDGET`]: those not reached by then
/// are still due at the next pass, and do not count as failing.
async fn refresh_documents(
    state: &GlobalServerContext,
    backoff: &mut Backoff,
) -> crate::Result<()> {
    let config = &state.config.federation;
    let due_before = Utc::now()
        - Duration::seconds(i64::try_from(config.standing_interval_seconds).unwrap_or(i64::MAX));
    let mut conn = state.connection_pool.get().await?;
    let due: Vec<Domain> = federated_deployment::table
        .select(federated_deployment::domain)
        .filter(federated_deployment::public_key.is_not_null())
        .filter(
            federated_deployment::last_contact_at
                .is_null()
                .or(federated_deployment::last_contact_at.lt(due_before)),
        )
        .filter(super::directory::in_use())
        .order(federated_deployment::last_contact_at.asc().nulls_first())
        .load(&mut conn)
        .await?;
    let lists = lists_of(&mut conn, &due).await?;
    drop(conn);
    let policy = state.settings().federation;
    let mut due: Vec<Domain> = due
        .into_iter()
        .filter(|domain| {
            let on = lists.get(domain).map(Vec::as_slice).unwrap_or_default();
            [Subject::Users, Subject::Bots].into_iter().any(|subject| {
                [Direction::Emigration, Direction::Immigration]
                    .into_iter()
                    .any(|direction| admits(&policy, subject, direction, on))
            })
        })
        .filter(|domain| backoff.ready(domain))
        .collect();
    // A stable sort, so among those failing as often the longest contacted stay first.
    due.sort_by_key(|domain| backoff.failures(domain));
    let reached: Vec<(Domain, bool)> = futures_util::stream::iter(due)
        .map(|domain| async move {
            let reached = match tokio::time::timeout(BUDGET, contact(state, &domain)).await {
                Ok(Ok((_, ContactOutcome::KeyChanged))) => false,
                Ok(Ok(_)) => true,
                Ok(Err(error)) => {
                    tracing::info!(%domain, %error, "could not read a deployment's document again");
                    false
                }
                Err(_) => {
                    tracing::info!(%domain, "a deployment took too long to serve its document");
                    false
                }
            };
            (domain, reached)
        })
        .buffer_unordered(CONCURRENCY)
        .take_until(tokio::time::sleep(REFRESH_BUDGET))
        .collect()
        .await;
    for (domain, reached) in reached {
        backoff.record(&domain, reached);
    }
    Ok(())
}

/// A foreign user due to be asked about.
struct Due {
    id: UserId,
    home_id: Uuid,
    bot: bool,
    confirmed_at: Option<DateTime<Utc>>,
    /// Whether they had a session here when the pass chose them ([`Pool`]): only then is there
    /// anything for a refusal, or the grace running out, to end.
    session: bool,
}

/// Which foreign users a pass chooses among. Those with a session here come first, since they
/// can act here; what a pass has room for after them asks about those without one, so that a
/// deleted or refused account whose notice never arrived is caught in time, though nobody can
/// act as them until their home signs them in again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pool {
    Session,
    Sessionless,
}

/// The due users of the home named by the SQL expression `$home`, at most `$limit` of them, as
/// `id, home_id, bot, home_confirmed_at`, of `$pool` (`session` or `sessionless`): those never
/// confirmed, then those confirmed before `$due` (the pass's due time), longest ago first. Each
/// branch walks `user_home_confirmed` from the home's first due user, so it reads no further
/// than the users it returns and those of them in the other pool.
macro_rules! due_of_home {
    ($home:literal, $due:literal, $limit:literal, $pool:ident) => {
        concat!(
            "SELECT d.id, d.home_id, d.bot, d.home_confirmed_at FROM (",
            "(SELECT u.id, u.home_id, u.bot, u.home_confirmed_at, 0 AS tier FROM \"user\" u",
            " WHERE u.home_domain = ",
            $home,
            " AND u.deleted_at IS NULL AND u.home_confirmed_at IS NULL AND ",
            due_of_home!(@ $pool),
            " LIMIT ",
            $limit,
            ") UNION ALL (SELECT u.id, u.home_id, u.bot, u.home_confirmed_at, 1 AS tier",
            " FROM \"user\" u WHERE u.home_domain = ",
            $home,
            " AND u.deleted_at IS NULL AND u.home_confirmed_at < ",
            $due,
            " AND ",
            due_of_home!(@ $pool),
            " ORDER BY u.home_confirmed_at LIMIT ",
            $limit,
            ")) d ORDER BY d.tier, d.home_confirmed_at LIMIT ",
            $limit
        )
    };
    (@session) => {
        "EXISTS (SELECT 1 FROM refresh_token r WHERE r.\"user\" = u.id AND r.expires > CURRENT_TIMESTAMP)"
    };
    (@sessionless) => {
        "NOT EXISTS (SELECT 1 FROM refresh_token r WHERE r.\"user\" = u.id AND r.expires > CURRENT_TIMESTAMP)"
    };
}

/// The homes with users of `$pool` due, the one whose user has been due longest first, at most
/// `$2`. The homes are found by stepping from one to the next through `user_home_confirmed`,
/// one probe per home, rather than reading every foreign user.
macro_rules! due_homes_sql {
    ($pool:ident) => {
        concat!(
            "WITH RECURSIVE homes AS (",
            "(SELECT u.home_domain FROM \"user\" u WHERE u.home_domain IS NOT NULL",
            " AND u.deleted_at IS NULL ORDER BY u.home_domain LIMIT 1)",
            " UNION ALL SELECT (SELECT u.home_domain FROM \"user\" u",
            " WHERE u.home_domain > homes.home_domain AND u.deleted_at IS NULL",
            " ORDER BY u.home_domain LIMIT 1) FROM homes WHERE homes.home_domain IS NOT NULL)",
            " SELECT h.home_domain AS home FROM homes h CROSS JOIN LATERAL (",
            due_of_home!("h.home_domain", "$1", "1", $pool),
            ") oldest WHERE h.home_domain IS NOT NULL",
            " ORDER BY oldest.home_confirmed_at NULLS FIRST, h.home_domain LIMIT $2"
        )
    };
}

/// The due users of `$pool` of each of `$1` (domains), at most the matching `$3` (counts) of
/// each.
macro_rules! due_users_sql {
    ($pool:ident) => {
        concat!(
            "SELECT h.home, d.id, d.home_id, d.bot, d.home_confirmed_at",
            " FROM unnest($1::text[], $3::bigint[]) AS h(home, most) CROSS JOIN LATERAL (",
            due_of_home!("h.home", "$2", "h.most", $pool),
            ") d"
        )
    };
}

impl Pool {
    fn homes_sql(self) -> &'static str {
        match self {
            Pool::Session => due_homes_sql!(session),
            Pool::Sessionless => due_homes_sql!(sessionless),
        }
    }

    fn users_sql(self) -> &'static str {
        match self {
            Pool::Session => due_users_sql!(session),
            Pool::Sessionless => due_users_sql!(sessionless),
        }
    }
}

#[derive(QueryableByName)]
struct DueHome {
    #[diesel(sql_type = diesel::sql_types::Text)]
    home: Domain,
}

#[derive(QueryableByName)]
struct DueRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    home: Domain,
    #[diesel(sql_type = diesel::sql_types::Uuid)]
    id: Uuid,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Uuid>)]
    home_id: Option<Uuid>,
    #[diesel(sql_type = diesel::sql_types::Bool)]
    bot: bool,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Timestamptz>)]
    home_confirmed_at: Option<DateTime<Utc>>,
}

/// How many times a pool's due users are read: once for every home's even share, and again
/// for each handing on of what homes left of theirs to those that filled theirs. Each read
/// reads at most the pass's room, and what is still unused after the last is left to the next
/// pool, or to the next pass.
const SHARE_ROUNDS: usize = 4;

/// The users a pass asks about, by home: at most [`MAX_DUE_PER_PASS`], those with a session
/// here first and then, with the room left, those without one ([`Pool`]). Within each pool the
/// room is shared evenly among the homes with users due (at most [`MAX_HOMES_PER_PASS`] of
/// them, those due longest first), so a home whose users stay due, because it leaves them out
/// of its answers or never answers, takes no more of a pass than any other home, and what a
/// home leaves of its share is handed on to those with users still due. For users without a
/// session, who have nothing to end, a home that may not be asked ([`askable`]) is passed over.
async fn due_users(
    conn: &mut AsyncPgConnection,
    due_before: DateTime<Utc>,
    policy: &FederationPolicy,
) -> crate::Result<HashMap<Domain, Vec<Due>>> {
    let mut by_home: HashMap<Domain, Vec<Due>> = HashMap::new();
    let mut room = MAX_DUE_PER_PASS;
    for pool in [Pool::Session, Pool::Sessionless] {
        if room <= 0 {
            break;
        }
        let taken = due_in(conn, pool, due_before, room, policy).await?;
        for (home, users) in taken {
            room -= i64::try_from(users.len()).unwrap_or(i64::MAX);
            by_home.entry(home).or_default().extend(users);
        }
    }
    Ok(by_home)
}

/// At most `room` due users of `pool`, by home, shared as [`due_users`] says.
async fn due_in(
    conn: &mut AsyncPgConnection,
    pool: Pool,
    due_before: DateTime<Utc>,
    room: i64,
    policy: &FederationPolicy,
) -> crate::Result<HashMap<Domain, Vec<Due>>> {
    use diesel::sql_types::{Array, BigInt, Text, Timestamptz};
    let mut homes: Vec<Domain> = diesel::sql_query(pool.homes_sql())
        .bind::<Timestamptz, _>(due_before)
        .bind::<BigInt, _>(MAX_HOMES_PER_PASS)
        .load::<DueHome>(conn)
        .await?
        .into_iter()
        .map(|home| home.home)
        .collect();
    if pool == Pool::Sessionless {
        homes = askable(conn, policy, homes).await?;
    }
    // Every home chosen is given at least one, so with less room than homes, the homes due
    // longest take it.
    homes.truncate(usize::try_from(room).unwrap_or(0));
    let mut taken: HashMap<Domain, Vec<Due>> = HashMap::new();
    // Each home's limit at the next read, for the homes that may have more due than they have
    // been given, in the order they were chosen in.
    let mut asking: Vec<(Domain, i64)> = homes
        .iter()
        .map(|home| (home.clone(), share_of(room, homes.len())))
        .collect();
    for _ in 0..SHARE_ROUNDS {
        if asking.is_empty() {
            break;
        }
        let (names, limits): (Vec<String>, Vec<i64>) = asking
            .iter()
            .map(|(home, limit)| (home.as_str().to_owned(), *limit))
            .unzip();
        let rows: Vec<DueRow> = diesel::sql_query(pool.users_sql())
            .bind::<Array<Text>, _>(&names)
            .bind::<Timestamptz, _>(due_before)
            .bind::<Array<BigInt>, _>(&limits)
            .load(conn)
            .await?;
        // Each read of a home reads its users afresh, from its first due, so what it returns
        // replaces what the home was given.
        let mut read: HashMap<Domain, Vec<Due>> = HashMap::new();
        for row in rows {
            let users = read.entry(row.home).or_default();
            if let Some(home_id) = row.home_id {
                users.push(Due {
                    id: UserId(row.id),
                    home_id,
                    bot: row.bot,
                    confirmed_at: row.home_confirmed_at,
                    session: pool == Pool::Session,
                });
            }
        }
        // A home that filled its limit may have more due; one that did not has none.
        asking.retain(|(home, limit)| {
            let users = read.remove(home).unwrap_or_default();
            let filled = i64::try_from(users.len()).unwrap_or(i64::MAX) >= *limit;
            taken.insert(home.clone(), users);
            filled
        });
        let used: i64 = taken
            .values()
            .map(|users| i64::try_from(users.len()).unwrap_or(i64::MAX))
            .sum();
        asking = hand_on(room - used, asking, |home| {
            taken
                .get(home)
                .map_or(0, |users| i64::try_from(users.len()).unwrap_or(i64::MAX))
        });
    }
    taken.retain(|_, users| !users.is_empty());
    Ok(taken)
}

/// Hands `left` of a pass's room on to `filled`, the homes that filled their limits, in the
/// order they were chosen in: each gets an even part, the first few one more for what does not
/// divide evenly, added to what it has (`has`). Returns those whose limit rose, with their new
/// limits; none when nothing is left.
fn hand_on(
    left: i64,
    filled: Vec<(Domain, i64)>,
    has: impl Fn(&Domain) -> i64,
) -> Vec<(Domain, i64)> {
    if left <= 0 || filled.is_empty() {
        return Vec::new();
    }
    let homes = i64::try_from(filled.len()).unwrap_or(i64::MAX);
    let (part, extra) = (left / homes, left % homes);
    filled
        .into_iter()
        .zip(0..)
        .map(|((home, _), i)| {
            let more = part + i64::from(i < extra);
            let limit = has(&home) + more;
            (home, limit, more)
        })
        .filter(|(_, _, more)| *more > 0)
        .map(|(home, limit, _)| (home, limit))
        .collect()
}

/// Those of `homes` this deployment would ask about their users: neither suspended nor shut
/// out by every immigration gate.
async fn askable(
    conn: &mut AsyncPgConnection,
    policy: &FederationPolicy,
    homes: Vec<Domain>,
) -> crate::Result<Vec<Domain>> {
    if homes.is_empty() {
        return Ok(homes);
    }
    let lists = lists_of(conn, &homes).await?;
    let suspended: Vec<Domain> = federated_deployment::table
        .select(federated_deployment::domain)
        .filter(federated_deployment::domain.eq_any(&homes))
        .filter(federated_deployment::offered_key.is_not_null())
        .load(conn)
        .await?;
    Ok(homes
        .into_iter()
        .filter(|home| {
            let on = lists.get(home).map(Vec::as_slice).unwrap_or_default();
            !suspended.contains(home)
                && [Subject::Users, Subject::Bots]
                    .into_iter()
                    .any(|subject| admits(policy, subject, Direction::Immigration, on))
        })
        .collect())
}

/// How many due users a pass takes of each of `homes` homes at first: an even share of `room`,
/// and at least one.
fn share_of(room: i64, homes: usize) -> i64 {
    (room / i64::try_from(homes.max(1)).unwrap_or(i64::MAX)).max(1)
}

/// What one pass knows of every home, read once for them all.
struct PassContext<'a> {
    state: &'a GlobalServerContext,
    here: Domain,
    key: SigningKey,
    policy: FederationPolicy,
    lists: HashMap<Domain, Vec<FederationList>>,
    /// Homes that presented a key nothing vouches for, refused until it is accepted.
    suspended: Vec<Domain>,
    /// When the pass stops asking (`CONFIRM_BUDGET` after it began).
    until: tokio::time::Instant,
}

/// Asks every home about its users here who are due, [`CONCURRENCY`] homes at a time, the homes
/// that answered last time first and those that keep failing left alone for a while.
async fn confirm_users(state: &GlobalServerContext, backoff: &mut Backoff) -> crate::Result<()> {
    let config = &state.config.federation;
    let Some(here) = own_domain(config) else {
        return Ok(());
    };
    let due_before = Utc::now()
        - Duration::seconds(i64::try_from(config.standing_interval_seconds).unwrap_or(i64::MAX));
    let policy = state.settings().federation;
    let mut conn = state.connection_pool.get().await?;
    let by_home = due_users(&mut conn, due_before, &policy).await?;
    if by_home.is_empty() {
        return Ok(());
    }
    let homes: Vec<Domain> = by_home.keys().cloned().collect();
    let lists = lists_of(&mut conn, &homes).await?;
    let suspended: Vec<Domain> = federated_deployment::table
        .select(federated_deployment::domain)
        .filter(federated_deployment::domain.eq_any(&homes))
        .filter(federated_deployment::offered_key.is_not_null())
        .load(&mut conn)
        .await?;
    let Some(key) = signing_key(&mut conn).await? else {
        return Ok(());
    };
    drop(conn);
    let context = PassContext {
        state,
        here,
        key,
        policy,
        lists,
        suspended,
        until: tokio::time::Instant::now() + CONFIRM_BUDGET,
    };
    let mut homes: Vec<(Domain, Vec<Due>, bool)> = by_home
        .into_iter()
        .map(|(home, users)| {
            let ready = backoff.ready(&home);
            (home, users, ready)
        })
        .collect();
    homes.sort_by_key(|(home, _, _)| backoff.failures(home));
    let context = &context;
    let reached: Vec<(Domain, Option<bool>)> = futures_util::stream::iter(homes)
        .map(|(home, users, ready)| async move {
            let reached = match confirm_home(context, &home, users, ready).await {
                Ok(reached) => reached,
                Err(error) => {
                    tracing::info!(%home, %error, "could not confirm a home's users");
                    Some(false)
                }
            };
            (home, reached)
        })
        .buffer_unordered(CONCURRENCY)
        .collect()
        .await;
    for (home, reached) in reached {
        if let Some(reached) = reached {
            backoff.record(&home, reached);
        }
    }
    Ok(())
}

/// Confirms `home`'s users here: those this deployment's own gate no longer admits, or all of
/// them when the home is suspended, have their sessions ended, if they have any, and are not
/// asked about; the rest are asked about when
/// `ask` says the home may be tried now, and are otherwise taken as unreached. Returns whether
/// the home answered, or `None` when it was not asked: it may not be tried yet, or the pass ran
/// out of time before its first request. No connection is held while the home is asked, nor for
/// longer than [`BUDGET`] in all.
async fn confirm_home(
    context: &PassContext<'_>,
    home: &Domain,
    users: Vec<Due>,
    ask_now: bool,
) -> crate::Result<Option<bool>> {
    let state = context.state;
    let on = context
        .lists
        .get(home)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let suspended = context.suspended.contains(home);
    // Those this deployment's own gate no longer admits are not asked about.
    let (admitted, closed): (Vec<Due>, Vec<Due>) = users.into_iter().partition(|due| {
        let subject = if due.bot {
            Subject::Bots
        } else {
            Subject::Users
        };
        !suspended && admits(&context.policy, subject, Direction::Immigration, on)
    });
    let closed: Vec<Due> = closed.into_iter().filter(|due| due.session).collect();
    if !closed.is_empty() {
        let mut conn = state.connection_pool.get().await?;
        for due in &closed {
            let id = due.id;
            conn.transaction(|conn| async move { end_stay(state, conn, id).await }.scope_boxed())
                .await?;
            tracing::info!(%home, user = %due.id.0, "ended the sessions of a user whose home this deployment no longer admits");
        }
    }
    if admitted.is_empty() {
        return Ok(None);
    }
    let mut reached = ask_now;
    let mut asked = false;
    let until = context.until.min(tokio::time::Instant::now() + HOME_BUDGET);
    for chunk in admitted.chunks(MAX_USERS) {
        // A pass, or a home, that has run long leaves the rest of the chunks due for the next
        // pass, rather than holding them against a home that was never asked.
        if tokio::time::Instant::now() >= until {
            break;
        }
        let answer = if reached {
            asked = true;
            let now = Utc::now();
            let request = context.key.sign(
                REQUEST_TYPE,
                &StandingRequest {
                    iss: context.here.clone(),
                    aud: home.clone(),
                    iat: now.timestamp(),
                    exp: (now + LIFETIME).timestamp(),
                    jti: Uuid::new_v4(),
                    users: chunk.iter().map(|due| due.home_id).collect(),
                },
            )?;
            // Each chunk has its own time to be answered in, so a home with many users here is
            // not taken as unreached for the time its earlier chunks took.
            match tokio::time::timeout(BUDGET, ask(state, home, request)).await {
                Ok(Ok(answer)) => Some(answer),
                Ok(Err(error)) => {
                    tracing::info!(%home, %error, "could not ask a home about its users");
                    None
                }
                Err(_) => {
                    tracing::info!(%home, "a home took too long to answer about its users");
                    None
                }
            }
        } else {
            None
        };
        let mut conn = state.connection_pool.get().await?;
        match answer {
            Some(answer) => apply(state, &mut conn, home, chunk, answer).await?,
            None => {
                // Once a home fails, the rest of its users are not asked about this pass.
                reached = false;
                let chunk: Vec<&Due> = chunk.iter().collect();
                unreached(state, &mut conn, home, &chunk).await?;
            }
        }
    }
    Ok(asked.then_some(reached))
}

/// Ends the sessions of those of `home`'s users with a session here who have gone unconfirmed
/// for longer than `standing_grace_seconds`, for a home that did not answer, was not asked, or
/// answered without naming them. Those without one have nothing to end, and stay due.
async fn unreached(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    home: &Domain,
    users: &[&Due],
) -> crate::Result<()> {
    let grace = Duration::seconds(
        i64::try_from(state.config.federation.standing_grace_seconds).unwrap_or(i64::MAX),
    );
    for due in users {
        if due.session && due.confirmed_at.is_none_or(|at| at < Utc::now() - grace) {
            let id = due.id;
            conn.transaction(|conn| async move { end_stay(state, conn, id).await }.scope_boxed())
                .await?;
            tracing::info!(%home, user = %due.id.0, "ended the sessions of a user whose home has gone unreached");
        }
    }
    Ok(())
}

/// Sends a request to `home` and verifies its answer.
async fn ask(
    state: &GlobalServerContext,
    home: &Domain,
    request: String,
) -> crate::Result<StandingAnswer> {
    #[derive(Deserialize)]
    struct Answer {
        standing: String,
    }
    let unreachable = || {
        crate::Error::DeploymentUnreachable(crate::t!("federationNoAnswer", domain = home.as_str()))
    };
    let response = state
        .federation_client
        .post(format!(
            "https://{home}{}{STANDING_PATH}",
            aspen_wire::API_PREFIX
        ))
        .json(&serde_json::json!({ "request": request }))
        .send()
        .await
        .map_err(|error| super::fetch::failure(home, &error))?;
    if !response.status().is_success() {
        return Err(unreachable());
    }
    let body = super::fetch::read_capped(home, response, MAX_ANSWER_BYTES)
        .await?
        .ok_or_else(unreachable)?;
    let Answer { standing } = serde_json::from_slice(&body).map_err(|_| unreachable())?;
    let Received { claims, from, .. } = receive::<StandingAnswer>(
        state,
        &standing,
        Senders::Admitted(&[Direction::Immigration]),
    )
    .await?;
    if from != *home {
        return Err(unreachable());
    }
    Ok(claims)
}

async fn apply(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    home: &Domain,
    asked: &[Due],
    answer: StandingAnswer,
) -> crate::Result<()> {
    let said: HashMap<Uuid, Standing> = answer.users.iter().map(|u| (u.sub, u.standing)).collect();
    // Those in good standing, and those refused who have no session to end, are recorded as
    // answered for together, in one statement.
    let answered: Vec<UserId> = asked
        .iter()
        .filter(|due| match said.get(&due.home_id) {
            Some(Standing::Good) => true,
            Some(Standing::Refused | Standing::Unknown) => !due.session,
            Some(Standing::Gone) | None => false,
        })
        .map(|due| due.id)
        .collect();
    if !answered.is_empty() {
        diesel::update(user::table.filter(user::id.eq_any(&answered)))
            .set(user::home_confirmed_at.eq(diesel::dsl::now))
            .execute(conn)
            .await?;
    }
    // A user the answer leaves out is no news of them, as when the home is not reached: they
    // stay due, and lose their sessions once unconfirmed for the grace. A home that leaves its
    // users out to keep them here therefore keeps them no longer than one that never answers,
    // and its share of a pass (`due_users`) keeps them from crowding out other homes' users.
    let omitted: Vec<&Due> = asked
        .iter()
        .filter(|due| !said.contains_key(&due.home_id))
        .collect();
    unreached(state, conn, home, &omitted).await?;
    for due in asked {
        let Some(standing) = said.get(&due.home_id).copied() else {
            continue;
        };
        match standing {
            Standing::Good => {}
            Standing::Gone => {
                let retired = conn
                    .transaction(|conn| crate::user::retire(state, conn, due.id).scope_boxed())
                    .await?;
                retired.finish(state).await;
                tracing::info!(%home, user = %due.id.0, "retired a user their home says is gone");
            }
            Standing::Refused | Standing::Unknown if due.session => {
                refuse(state, conn, due.id).await?;
                tracing::info!(%home, user = %due.id.0, "ended the sessions of a user their home no longer lets be here");
            }
            Standing::Refused | Standing::Unknown => {}
        }
    }
    Ok(())
}

/// Whom a sign-out of users from elsewhere covers (`jobs::JobKind::ShutOut`): those whose homes
/// the gates no longer admit, decided as each step runs, or everyone of one home.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShutOut {
    /// One home, suspended because it presented a key nothing vouches for; `None` for every
    /// home the gates no longer admit.
    pub home: Option<Domain>,
}

/// Starts ending the sessions of the users from elsewhere whose homes the gates no longer admit,
/// for a change to the gates or the lists they read, or, given `home`, of everyone of that home:
/// a job saved in the caller's transaction (`shutOut`, urgent, [`shut_out_step`]), so the change
/// commits at once and the sign-outs follow within seconds, a batch at a time.
pub async fn shut_out(conn: &mut AsyncPgConnection, home: Option<Domain>) -> crate::Result<()> {
    crate::jobs::enqueue(
        conn,
        crate::jobs::NewJob::new(
            crate::jobs::JobKind::ShutOut,
            crate::jobs::JobClass::Urgent,
            &ShutOut { home },
        )?,
    )
    .await?;
    Ok(())
}

/// How many users one step of a sign-out ends the sessions of.
const SHUT_OUT_BATCH: i64 = 100;

/// One step of signing out users from elsewhere: the homes not admitted are decided afresh, per
/// home rather than per user, from the gates as the settings' row holds them and the lists, and
/// a batch of those homes' users who still have a session here are signed out, each in a
/// transaction of its own. Those signed out have no session left, so each step reads only who
/// remains, and a second run finds nothing to do.
pub async fn shut_out_step(
    state: &GlobalServerContext,
    job: &crate::jobs::Claimed,
) -> crate::Result<crate::jobs::Outcome> {
    use crate::jobs::Outcome;
    let ShutOut { home } = job.payload()?;
    let mut conn = state.connection_pool.get().await?;
    // Which homes, and for which of people and bots, are shut out.
    let shut: Vec<(Domain, Option<bool>)> = match home {
        Some(home) => vec![(home, None)],
        None => {
            let homes: Vec<Domain> = user::table
                .select(user::home_domain.assume_not_null())
                .filter(user::home_domain.is_not_null())
                .filter(user::deleted_at.is_null())
                .distinct()
                .load(conn.as_mut())
                .await?;
            let lists = lists_of(conn.as_mut(), &homes).await?;
            // The gates as the row holds them, not this server's copy of them, which may not
            // yet have followed the change that queued this job.
            let policy = crate::deployment_settings::load(conn.as_mut())
                .await?
                .federation;
            homes
                .into_iter()
                .flat_map(|home| {
                    let on = lists.get(&home).cloned().unwrap_or_default();
                    [(Subject::Users, false), (Subject::Bots, true)]
                        .into_iter()
                        .filter(move |(subject, _)| {
                            !admits(&policy, *subject, Direction::Immigration, &on)
                        })
                        .map(move |(_, bot)| (home.clone(), Some(bot)))
                        .collect::<Vec<_>>()
                })
                .collect()
        }
    };
    let mut batch: Vec<UserId> = Vec::new();
    for (home, bot) in shut {
        let room = SHUT_OUT_BATCH - batch.len() as i64;
        if room <= 0 {
            break;
        }
        let mut found = user::table
            .select(user::id)
            .filter(user::home_domain.eq(home))
            .filter(user::deleted_at.is_null())
            .filter(diesel::dsl::exists(
                refresh_token::table
                    .filter(refresh_token::user.eq(user::id))
                    .filter(refresh_token::expires.gt(diesel::dsl::now)),
            ))
            .limit(room)
            .into_boxed();
        if let Some(bot) = bot {
            found = found.filter(user::bot.eq(bot));
        }
        batch.extend(found.load::<UserId>(conn.as_mut()).await?);
    }
    let more = batch.len() as i64 >= SHUT_OUT_BATCH;
    for id in batch {
        conn.transaction(|conn| async move { end_stay(state, conn, id).await }.scope_boxed())
            .await?;
        tracing::info!(user = %id.0, "ended the sessions of a user whose home this deployment no longer admits");
    }
    Ok(if more {
        Outcome::Progress(serde_json::Value::Null)
    } else {
        Outcome::Done
    })
}

/// Takes a foreign user's home at its word that they may no longer be here: ends their
/// sessions here ([`end_stay`]) and records the answer (`user.home_confirmed_at`, which orders
/// who is asked about next), in one transaction, so a failed announcement leaves them due as
/// they were. Their home signs them in here again only once it lets them be here. Those a pass
/// knew to have no session are recorded with the rest of its answers instead (`apply`).
pub(crate) async fn refuse(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    user: UserId,
) -> crate::Result<()> {
    conn.transaction(|conn| {
        async move {
            end_stay(state, conn, user).await?;
            diesel::update(user::table.find(user))
                .set(user::home_confirmed_at.eq(diesel::dsl::now))
                .execute(conn)
                .await?;
            Ok(())
        }
        .scope_boxed()
    })
    .await
}

/// Ends a foreign user's sessions here, closing their event streams, and takes them out of
/// their calls. Run inside a transaction: the revocation is announced to the open streams
/// before it commits, so a failed announcement rolls it back and the user stays due for the
/// next pass rather than being signed out with their streams never told.
async fn end_stay(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    user: UserId,
) -> crate::Result<()> {
    crate::login::revoke_all_sessions(state, conn, user).await?;
    if let Err(e) = crate::voice::kick_everywhere(state, conn, user).await {
        tracing::warn!(user = %user.0, error = %e, "could not take a user out of their calls");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FederationKeyId;
    use crate::federation::composite;

    /// The longest domain there can be: a 253-byte name and a five-digit port.
    fn longest_domain(first: char) -> Domain {
        let label = |c: char, n: usize| std::iter::repeat_n(c, n).collect::<String>();
        Domain::parse(&format!(
            "{}.{}.{}.{}:65535",
            label(first, 63),
            label('b', 63),
            label('c', 63),
            label('d', 61)
        ))
        .unwrap()
    }

    #[test]
    fn the_largest_request_and_answer_fit_in_a_statement() {
        let (_, key) = composite::KeyPair::generate().unwrap();
        let (asker, home) = (longest_domain('a'), longest_domain('e'));
        assert_eq!(asker.as_str().len(), 259);
        let users: Vec<Uuid> = (0..MAX_USERS).map(|_| Uuid::new_v4()).collect();
        let now = Utc::now();
        let request = jws::sign(
            REQUEST_TYPE,
            FederationKeyId::new(),
            &key,
            &StandingRequest {
                iss: asker.clone(),
                aud: home.clone(),
                iat: now.timestamp(),
                exp: (now + LIFETIME).timestamp(),
                jti: Uuid::new_v4(),
                users: users.clone(),
            },
        )
        .unwrap();
        let answer = jws::sign(
            ANSWER_TYPE,
            FederationKeyId::new(),
            &key,
            &StandingAnswer {
                iss: home,
                aud: asker,
                iat: now.timestamp(),
                exp: (now + LIFETIME).timestamp(),
                jti: Uuid::new_v4(),
                users: users
                    .into_iter()
                    .map(|sub| UserStanding {
                        sub,
                        standing: Standing::Refused,
                    })
                    .collect(),
            },
        )
        .unwrap();
        assert!(jws::parse(&request).is_ok(), "{} bytes", request.len());
        assert!(jws::parse(&answer).is_ok(), "{} bytes", answer.len());
        // Room to spare for standings with names up to 16 bytes longer.
        assert!(answer.len() + MAX_USERS * 16 * 4 / 3 <= jws::MAX_LENGTH);
        let body = serde_json::to_vec(&serde_json::json!({ "standing": answer })).unwrap();
        assert!(body.len() <= MAX_ANSWER_BYTES);
    }

    #[test]
    fn every_home_gets_a_share_of_a_pass() {
        assert_eq!(share_of(MAX_DUE_PER_PASS, 1), MAX_DUE_PER_PASS);
        assert_eq!(share_of(MAX_DUE_PER_PASS, 2), MAX_DUE_PER_PASS / 2);
        let most = usize::try_from(MAX_HOMES_PER_PASS).unwrap();
        assert!(share_of(MAX_DUE_PER_PASS, most) >= 1);
        assert!(share_of(MAX_DUE_PER_PASS, most) * MAX_HOMES_PER_PASS <= MAX_DUE_PER_PASS);
        assert_eq!(share_of(0, 3), 1);
    }

    #[test]
    fn what_is_left_is_handed_on_to_the_homes_that_filled_their_share() {
        let home = |name: &str| Domain::parse(name).unwrap();
        let (a, b, c) = (home("a.test"), home("b.test"), home("c.test"));
        let has = |domain: &Domain| if *domain == a { 10 } else { 20 };
        // Seven left among three: two each, and the first one more.
        let handed = hand_on(
            7,
            vec![(a.clone(), 10), (b.clone(), 20), (c.clone(), 20)],
            has,
        );
        assert_eq!(
            handed,
            vec![(a.clone(), 13), (b.clone(), 22), (c.clone(), 22)]
        );
        // Fewer left than homes: only the first get one more, and the rest are not read again.
        let handed = hand_on(2, vec![(a.clone(), 10), (b.clone(), 20), (c, 20)], has);
        assert_eq!(handed, vec![(a.clone(), 11), (b, 21)]);
        assert!(hand_on(0, vec![(a.clone(), 10)], has).is_empty());
        assert!(hand_on(-3, vec![(a.clone(), 10)], has).is_empty());
        assert!(hand_on(5, Vec::new(), has).is_empty());
    }

    /// A policy whose users' and bots' immigration gates are open.
    fn open_immigration() -> FederationPolicy {
        let open = crate::federation::MigrationRules {
            immigration: crate::federation::Gate::Open,
            ..Default::default()
        };
        FederationPolicy {
            users: open,
            bots: open,
        }
    }

    /// Runs against the database `DATABASE_URL` names, inside a transaction that is never
    /// committed; without one it checks nothing.
    #[tokio::test]
    async fn a_home_whose_users_stay_due_leaves_room_for_others() {
        use diesel_async::SimpleAsyncConnection;
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        conn.batch_execute(
            r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at, home_domain,
                 home_id, home_confirmed_at)
             SELECT gen_random_uuid(), 'h' || g, '', now(), now(), 'hostile.standing.test',
                 gen_random_uuid(), now() - interval '30 days'
             FROM generate_series(1, 6000) g;
             INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at, home_domain,
                 home_id, home_confirmed_at)
             SELECT gen_random_uuid(), 'k' || g, '', now(), now(), 'kind.standing.test',
                 gen_random_uuid(), now() - interval '2 days'
             FROM generate_series(1, 3) g;
             INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at, home_domain,
                 home_id, home_confirmed_at)
             VALUES (gen_random_uuid(), 'fresh', '', now(), now(), 'kind.standing.test',
                 gen_random_uuid(), now());
             INSERT INTO refresh_token (token, expires, "user", verified_at, method)
             SELECT 'standing-' || id, now() + interval '1 day', id, now(), 'password'
             FROM "user" WHERE home_domain LIKE '%.standing.test';"#,
        )
        .await
        .unwrap();
        let due = due_users(
            &mut conn,
            Utc::now() - Duration::hours(1),
            &open_immigration(),
        )
        .await
        .unwrap();
        let of = |home: &str| due.get(&Domain::parse(home).unwrap()).map_or(0, Vec::len);
        assert_eq!(of("kind.standing.test"), 3);
        // What the kind home left of its share is handed on, so the pass is full.
        assert_eq!(of("hostile.standing.test"), MAX_DUE_PER_PASS as usize - 3);
    }

    /// Runs against the database `DATABASE_URL` names, inside a transaction that is never
    /// committed; without one it checks nothing.
    #[tokio::test]
    async fn shares_are_handed_on_and_what_is_left_asks_about_users_without_a_session() {
        use diesel_async::SimpleAsyncConnection;
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        // Three homes with users signed in: one with few due, two with more than an even share
        // of a pass and less than the whole, and a fourth whose users have no session, some of
        // them confirmed too recently to be due. A home this deployment does not admit (on its
        // immigration block list) has users without a session too.
        conn.batch_execute(
            r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at, home_domain,
                 home_id, home_confirmed_at)
             SELECT gen_random_uuid(), d.prefix || g, '', now(), now(), d.domain,
                 gen_random_uuid(), now() - interval '2 days'
             FROM (VALUES ('few.share.test', 'f', 10), ('many.share.test', 'm', 2000),
                          ('more.share.test', 'o', 2600)) AS d(domain, prefix, n)
             CROSS JOIN LATERAL generate_series(1, d.n) g;
             INSERT INTO refresh_token (token, expires, "user", verified_at, method)
             SELECT 'share-' || id, now() + interval '1 day', id, now(), 'password'
             FROM "user" WHERE home_domain LIKE '%.share.test';
             INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at, home_domain,
                 home_id, home_confirmed_at)
             SELECT gen_random_uuid(), 's' || g, '', now(), now(), 'idle.share.test',
                 gen_random_uuid(),
                 CASE WHEN g <= 600 THEN now() - interval '3 days' ELSE now() END
             FROM generate_series(1, 700) g;
             INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at, home_domain,
                 home_id, home_confirmed_at)
             SELECT gen_random_uuid(), 'b' || g, '', now(), now(), 'blocked.share.test',
                 gen_random_uuid(), now() - interval '9 days'
             FROM generate_series(1, 50) g;
             INSERT INTO federated_deployment (domain, origin) VALUES ('blocked.share.test', 'administrator');
             INSERT INTO federation_list_entry (domain, list)
             VALUES ('blocked.share.test', 'usersImmigrationBlock'),
                    ('blocked.share.test', 'botsImmigrationBlock');"#,
        )
        .await
        .unwrap();
        let block = crate::federation::MigrationRules {
            immigration: crate::federation::Gate::BlockList,
            ..Default::default()
        };
        let policy = FederationPolicy {
            users: block,
            bots: block,
        };
        let due = due_users(&mut conn, Utc::now() - Duration::hours(1), &policy)
            .await
            .unwrap();
        let of = |home: &str| {
            due.get(&Domain::parse(home).unwrap())
                .map_or(0, |users| users.len())
        };
        // Every user with a session is due, 4,610 of them, and fits; the 390 left go to those
        // without one.
        assert_eq!(of("few.share.test"), 10);
        assert_eq!(of("many.share.test"), 2000);
        assert_eq!(of("more.share.test"), 2600);
        assert_eq!(of("idle.share.test"), 390);
        assert_eq!(of("blocked.share.test"), 0);
        let session = |home: &str| due[&Domain::parse(home).unwrap()].iter().all(|d| d.session);
        assert!(session("more.share.test"));
        assert!(
            !due[&Domain::parse("idle.share.test").unwrap()]
                .iter()
                .any(|d| d.session)
        );
    }

    /// Runs against the database `DATABASE_URL` names, inside a transaction that is never
    /// committed; without one it checks nothing.
    #[tokio::test]
    async fn a_home_refuses_the_banned_their_bots_those_who_left_and_those_shut_out() {
        use diesel_async::SimpleAsyncConnection;
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let [good, banned, bot, left, deleted, stranger, ended] =
            std::array::from_fn::<Uuid, 7, _>(|_| Uuid::new_v4());
        conn.batch_execute(&format!(
            r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at, banned_at,
                 banned_until, deleted_at) VALUES
                 ('{good}', 'stand-good', '', now(), now(), NULL, NULL, NULL),
                 ('{banned}', 'stand-banned', '', now(), now(), now(), NULL, NULL),
                 ('{left}', 'stand-left', '', now(), now(), NULL, NULL, NULL),
                 ('{deleted}', 'stand-deleted', '', now(), now(), NULL, NULL, now()),
                 ('{ended}', 'stand-ended', '', now(), now(), now() - interval '2 days',
                   now() - interval '1 day', NULL);
               INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at, bot,
                 bot_owner) VALUES ('{bot}', 'stand-bot', '', now(), now(), true, '{banned}');
               INSERT INTO user_foreign_deployment ("user", domain)
                 SELECT id, 'asker.stand.test' FROM "user"
                 WHERE id IN ('{good}', '{banned}', '{bot}', '{deleted}', '{ended}');"#
        ))
        .await
        .unwrap();
        let asker = Domain::parse("asker.stand.test").unwrap();
        let open = crate::federation::MigrationRules {
            emigration: crate::federation::Gate::Open,
            ..Default::default()
        };
        let policy = FederationPolicy {
            users: open,
            bots: open,
        };
        let asked = [good, banned, bot, left, deleted, stranger, ended];
        let said = standings_at(&mut conn, &policy, &asker, &[], &asked)
            .await
            .unwrap();
        use Standing::{Gone, Good, Refused};
        assert_eq!(
            said,
            vec![Good, Refused, Refused, Refused, Gone, Refused, Good]
        );
        // The gate closed to it for people refuses them, and not bots.
        let closed = FederationPolicy {
            users: crate::federation::MigrationRules::default(),
            bots: open,
        };
        let said = standings_at(&mut conn, &closed, &asker, &[], &[good, ended])
            .await
            .unwrap();
        assert_eq!(said, vec![Refused, Refused]);
    }

    #[test]
    fn a_standing_from_a_newer_home_reads_as_unknown() {
        let answer: StandingAnswer = serde_json::from_str(include_str!(
            "../../../../spec/fixtures/federation/standing-from-newer.json"
        ))
        .unwrap();
        assert_eq!(answer.users[0].standing, Standing::Good);
        assert_eq!(answer.users[1].standing, Standing::Unknown);
    }
}
