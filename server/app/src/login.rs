use argon2::{
    PasswordHash, PasswordVerifier as _,
    password_hash::{Salt, SaltString},
};
use base64::{Engine, prelude::BASE64_STANDARD};
use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use diesel::{BoolExpressionMethods, ExpressionMethods as _, QueryDsl, SelectableHelper};
use diesel_async::{
    AsyncConnection, AsyncPgConnection, RunQueryDsl, scoped_futures::ScopedFutureExt,
};
use rand::RngExt;
use tracing::error;

use crate::PasswordRequirement;
use crate::context::GlobalServerContext;
use crate::ephemeral_token;
use crate::events::Publishing;
use crate::two_factor::{self, SecondFactor, SecondFactorMethods};
use crate::user::UserPg;
use crate::{CHACHA_RNG, UserId};
use aspen_schema as schema;
use aspen_wire::message_enum::server_event::ServerEvent;
use diesel::OptionalExtension;
use serde::{Deserialize, Serialize};

const REFRESH_TOKEN_LIFETIME: Duration = Duration::weeks(52);
const SESSION_TOKEN_LIFETIME: Duration = Duration::hours(3);
pub const PASSWORD_MIN_LENGTH: usize = aspen_wire::limits::LIMITS.password_min_bytes as usize;
/// The longest password, in bytes of UTF-8, that may be set. Far beyond any passphrase, and it
/// bounds what each password's work reads.
pub const PASSWORD_MAX_BYTES: usize = aspen_wire::limits::LIMITS.password_max_bytes as usize;

/// Whether `password` may be set as a new password: the rule registration, changing a password,
/// and resetting one share.
pub fn check_new_password(password: &str) -> Result<(), PasswordRequirement> {
    if password.len() < PASSWORD_MIN_LENGTH {
        Err(PasswordRequirement::Length)
    } else if password.len() > PASSWORD_MAX_BYTES {
        Err(PasswordRequirement::MaxLength)
    } else {
        Ok(())
    }
}

/// How a sign-in proved who its user is. A foreign user's sign-in records what their home
/// deployment said of theirs (`app::federation::abroad`).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    utoipa::ToSchema,
    schemars::JsonSchema,
    diesel::FromSqlRow,
    diesel::AsExpression,
)]
#[serde(rename_all = "camelCase")]
#[diesel(sql_type = diesel::sql_types::Text)]
pub enum SignInMethod {
    /// A password alone.
    Password,
    /// A password and a second factor.
    SecondFactor,
    /// A passkey, which proves possession and the person's presence on its own.
    Passkey,
    /// A bot's token.
    Token,
    /// An identity provider's sign-in that reported no second factor (`app::identity_provider`).
    IdentityProvider,
    /// An identity provider's sign-in that counts as two factors: its `amr` claim names a second
    /// factor, or the provider is trusted to enforce one.
    IdentityProviderTwoFactor,
}

crate::wire_name_traits!(SignInMethod);
crate::text_sql_traits!(SignInMethod);

impl SignInMethod {
    /// Whether it proved more than a password does, as a deployment that requires two factors
    /// asks of everyone.
    pub fn strong(self) -> bool {
        matches!(
            self,
            Self::SecondFactor | Self::Passkey | Self::IdentityProviderTwoFactor
        )
    }
}

/// The identity provider a sign-in was made through (`app::identity_provider`), and the
/// provider's own session id for it (`sid`) when it sent one, which its back-channel logout
/// names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderSignIn {
    pub provider: crate::IdentityProviderId,
    pub session: Option<String>,
}

/// Credentials issued by a completed sign-in.
pub struct Session {
    pub user_id: UserId,
    pub refresh_token: String,
    pub session_token: String,
    pub session_token_expires: DateTime<Utc>,
    /// The server requires a second factor this account does not have yet; until it adds one,
    /// the session may do nothing else.
    pub enrollment_required: bool,
}

pub enum LoginOutcome {
    SignedIn(Session),
    /// The password was right and the account has two-factor sign-in on. `ticket` stands for
    /// the half-finished sign-in in `complete_second_factor` or a passkey sign-in.
    SecondFactorRequired {
        ticket: String,
        methods: SecondFactorMethods,
    },
    InvalidCredentials,
}

/// A sign-in waiting for its second factor.
#[derive(Serialize, Deserialize)]
struct Ticket {
    user: UserId,
    /// Set when the first factor was an identity provider's sign-in, which the finished sign-in
    /// records so the provider's logout ends it too.
    #[serde(default)]
    provider: Option<ProviderSignIn>,
}

const TICKET_PREFIX: &str = "auth:ticket";

/// Names a waiting sign-in without being usable as its ticket: the Valkey key it waits under,
/// which holds a digest of the ticket. What waits on a ticket elsewhere in Valkey (a passkey
/// ceremony that is its second factor) keeps this rather than the ticket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketKey(String);

impl TicketKey {
    pub fn of(ticket: &str) -> Self {
        Self(ephemeral_token::token_key(TICKET_PREFIX, ticket))
    }
}
/// Long enough to find a phone and open an authenticator app.
const TICKET_LIFETIME_SECONDS: i64 = 5 * 60;

/// The server's allowance for password work: Argon2 takes a large block of memory and most of a
/// core for a noticeable time per hash, so it runs on a fixed number of blocking threads and
/// work beyond them queues for a bounded time. A burst of sign-ins (everyone reconnecting after
/// a restart) then costs a known amount of memory and leaves the rest of the server its CPU,
/// and the requests that cannot be served soon are refused with `serverBusy` rather than all
/// slowing down together.
struct PasswordWork {
    permits: tokio::sync::Semaphore,
    wait: std::time::Duration,
}

static PASSWORD_WORK: std::sync::OnceLock<PasswordWork> = std::sync::OnceLock::new();

/// The blocking threads password work gets when nothing configured them: one per logical CPU.
pub fn default_password_hashing_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Sets the password work allowance; the first call wins. Called once at startup from `[auth]`;
/// a process that never calls it (an operator command) gets one thread per CPU and a ten
/// second queue.
pub fn configure_password_work(threads: usize, wait: std::time::Duration) {
    let _ = PASSWORD_WORK.set(PasswordWork {
        permits: tokio::sync::Semaphore::new(threads.max(1)),
        wait,
    });
}

/// Runs `work` on a blocking thread once the allowance has room, or fails with `Busy` if it
/// has none within the wait.
async fn password_work<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> crate::Result<T> {
    let allowance = PASSWORD_WORK.get_or_init(|| PasswordWork {
        permits: tokio::sync::Semaphore::new(default_password_hashing_threads()),
        wait: std::time::Duration::from_secs(10),
    });
    allowance.run(work).await
}

impl PasswordWork {
    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> crate::Result<T> {
        let _permit = tokio::time::timeout(self.wait, self.permits.acquire())
            .await
            .map_err(|_| crate::Error::Busy)?
            .map_err(|_| crate::Error::Busy)?;
        Ok(tokio::task::spawn_blocking(work).await?)
    }
}

/// An Argon2id hash, with the parameters `argon2::Argon2::default()` hashes with, of a password
/// nobody is given. Checking a password against it costs what checking one against a real
/// account's hash does, for sign-ins naming no account that has a password.
const UNMATCHABLE_PASSWORD_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$YXNwZW5zYWx0YXNwZW5zYWx0$/6zVLI+Zwo33wUxGeAqFH9OoZU4amh95DyO/q9vpmQ0";

/// Hashes a new password. It waits on the server's password work allowance and then takes a
/// blocking thread for a noticeable time, so callers hold no database connection across it:
/// a burst of password work would otherwise hold the pool's connections idle and refuse every
/// other request with `serverBusy`.
pub async fn hash_password(password: String) -> crate::Result<String> {
    password_work(|| {
        let argon2 = argon2::Argon2::default();
        CHACHA_RNG.with(|rng| {
            let bytes = rng.borrow_mut().random::<[u8; Salt::RECOMMENDED_LENGTH]>();
            SaltString::encode_b64(&bytes).and_then(|salt| {
                PasswordHash::generate(argon2, password, &salt).map(|h| h.to_string())
            })
        })
    })
    .await?
    .map_err(Into::into)
}

/// Whether `password` matches `entry_password_hash`. Like `hash_password`, callers hold no
/// database connection across it.
pub async fn check_password(password: String, entry_password_hash: String) -> crate::Result<bool> {
    // An account without a password (a bot's, or one made through an identity provider) keeps
    // an empty hash. It is checked against one no password matches, so the answer takes as long
    // as a wrong password and tells nothing of which accounts have one.
    let has_password = !entry_password_hash.is_empty();
    let entry_password_hash = if has_password {
        entry_password_hash
    } else {
        UNMATCHABLE_PASSWORD_HASH.to_string()
    };
    let matched = password_work(move || {
        let argon2 = argon2::Argon2::default();
        let entry_hash = match PasswordHash::try_from(entry_password_hash.as_str()) {
            Ok(v) => v,
            Err(e) => {
                error!("user entry password hash malformed in database {e}");
                return false;
            }
        };
        argon2
            .verify_password(password.as_bytes(), &entry_hash)
            .is_ok()
    })
    .await?;
    Ok(matched && has_password)
}

fn make_token() -> String {
    BASE64_STANDARD.encode(CHACHA_RNG.with(|rng| rng.borrow_mut().random::<[u8; 32]>()))
}

pub enum TokenRefreshOutcome {
    Ok {
        session_token: String,
        session_token_expires: DateTime<Utc>,
    },
    InvalidToken,
}

/// The account a password sign-in names: the user of this deployment `username` answers to in
/// any case (`user::named`), unless it is a bot.
pub async fn password_account(
    state: &GlobalServerContext,
    username: &str,
) -> crate::Result<Option<UserPg>> {
    use schema::user::dsl::*;

    let mut conn = state.connection_pool.get().await?;
    // A bot has no password; it signs in only with its token.
    Ok(user
        .select(UserPg::as_select())
        .filter(crate::user::named(username.to_owned()))
        .first(conn.as_mut())
        .await
        .optional()?
        .filter(|u: &UserPg| !u.bot))
}

/// Checks `password` against `account`, as `password_account` found it. No account is checked
/// against a hash no password matches, so the answer takes as long as a wrong password for a
/// real account and does not tell which names exist.
pub async fn try_password(
    state: &GlobalServerContext,
    account: Option<UserPg>,
    password: &str,
) -> Result<LoginOutcome, crate::Error> {
    let hash = account.as_ref().map_or_else(
        || UNMATCHABLE_PASSWORD_HASH.to_string(),
        |u| u.password_hash.clone(),
    );
    // No database connection is held while the hash is checked (see `check_password`).
    let right = check_password(password.to_string(), hash).await?;
    let Some(u) = account.filter(|_| right) else {
        return Ok(LoginOutcome::InvalidCredentials);
    };
    let mut conn = state.connection_pool.get().await?;
    let conn = conn.as_mut();
    first_factor_proved(state, conn, u.id, SignInMethod::Password, Utc::now(), None).await
}

/// Finishes a sign-in whose first factor, `method`, is proved: asks for a second factor when it
/// counts as one factor and the account holds one, and otherwise issues the session, counted as
/// verified at `verified_at` (when the person last proved who they are: now for a password, the
/// provider's `auth_time` for a provider's sign-in, which may have been made silently from an old
/// session there). A second factor asked for is proved now, so the session it gives is verified
/// now. A banned account learns so here, before a second factor is asked for that could not be
/// used.
pub async fn first_factor_proved(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    user: UserId,
    method: SignInMethod,
    verified_at: DateTime<Utc>,
    provider: Option<ProviderSignIn>,
) -> crate::Result<LoginOutcome> {
    crate::user_ban::check_not_banned(conn, user).await?;
    let methods = two_factor::methods(conn, user).await?;
    if methods.any_factor() && !method.strong() {
        let ticket = make_token();
        ephemeral_token::put_token(
            state,
            TICKET_PREFIX,
            &ticket,
            &Ticket { user, provider },
            TICKET_LIFETIME_SECONDS,
        )
        .await?;
        return Ok(LoginOutcome::SecondFactorRequired { ticket, methods });
    }
    Ok(LoginOutcome::SignedIn(
        issue(state, conn, user, method, false, verified_at, provider).await?,
    ))
}

/// Starts a sign-in for `user_id`, made by `method`: a refresh token, verified now, and its first
/// session token. A `foreign` user's sign-in abroad owes this deployment no second factor: it
/// was admitted only if it proved enough at home. Every sign-in passes through here, so an
/// account banned from the deployment is refused here (`app::user_ban`).
pub async fn issue_session(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    user_id: UserId,
    method: SignInMethod,
    foreign: bool,
) -> crate::Result<Session> {
    issue(state, conn, user_id, method, foreign, Utc::now(), None).await
}

/// Starts a sign-in given by another of the user's sign-ins (`app::device_link`), the one named
/// `giver` (`sign_in_id`): it proved what that one did, `method`, was last verified when that one
/// was, and was made through the same identity provider, if any, so a device signed in this way
/// is no stronger than the one that gave it, makes no security change without verifying again,
/// and ends with the provider's logout as the giver does.
pub async fn issue_linked_session(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    user_id: UserId,
    method: SignInMethod,
    verified_at: DateTime<Utc>,
    giver: &str,
) -> crate::Result<Session> {
    use schema::refresh_token;
    let provider: Option<(Option<crate::IdentityProviderId>, Option<String>)> =
        refresh_token::table
            .select((
                refresh_token::identity_provider,
                refresh_token::identity_provider_session,
            ))
            .filter(refresh_token::user.eq(user_id))
            .filter(
                diesel::dsl::sql::<diesel::sql_types::Bool>(SIGN_IN_ID_IS_SQL)
                    .bind::<diesel::sql_types::Text, _>(giver),
            )
            .first(conn)
            .await
            .optional()?;
    let provider = provider.and_then(|(provider, session)| {
        provider.map(|provider| ProviderSignIn { provider, session })
    });
    issue(state, conn, user_id, method, false, verified_at, provider).await
}

async fn issue(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    user_id: UserId,
    method: SignInMethod,
    foreign: bool,
    verified_at: DateTime<Utc>,
    provider: Option<ProviderSignIn>,
) -> crate::Result<Session> {
    use aspen_schema::{refresh_token, session};
    let now = Utc::now();
    let session_token_expires = now + SESSION_TOKEN_LIFETIME;
    let session_token = crate::signed_token::session_token(&state.token_key, session_token_expires);
    let refresh_token = make_token();
    conn.transaction(|conn| {
        let (refresh_token, session_token) =
            (token_digest(&refresh_token), token_digest(&session_token));
        let (provider, provider_session) = provider
            .map(|p| (Some(p.provider), p.session))
            .unwrap_or_default();
        async move {
            crate::user_ban::admit_sign_in(conn, user_id).await?;
            diesel::insert_into(refresh_token::table)
                .values((
                    refresh_token::dsl::token.eq(&refresh_token),
                    refresh_token::dsl::user.eq(user_id),
                    refresh_token::dsl::expires.eq((now + REFRESH_TOKEN_LIFETIME).naive_utc()),
                    refresh_token::dsl::verified_at.eq(verified_at),
                    refresh_token::dsl::method.eq(method),
                    refresh_token::dsl::identity_provider.eq(provider),
                    refresh_token::dsl::identity_provider_session.eq(provider_session),
                ))
                .execute(conn)
                .await?;
            diesel::insert_into(session::table)
                .values((
                    session::dsl::token.eq(session_token),
                    session::dsl::refresh_token.eq(&refresh_token),
                    session::dsl::expires.eq(session_token_expires.naive_utc()),
                ))
                .execute(conn)
                .await?;
            crate::Result::Ok(())
        }
        .scope_boxed()
    })
    .await?;
    Ok(Session {
        user_id,
        refresh_token,
        session_token,
        session_token_expires,
        enrollment_required: state.settings().require_two_factor
            && !method.strong()
            && method != SignInMethod::Token
            && !foreign,
    })
}

pub enum SecondFactorOutcome {
    SignedIn(Session),
    /// The ticket is unknown, expired, or already used.
    InvalidTicket,
    /// The code was wrong or already used.
    Rejected,
}

/// Finishes a sign-in that `try_password` left waiting for a second factor.
pub async fn complete_second_factor(
    state: &GlobalServerContext,
    ticket: &str,
    factor: &SecondFactor,
) -> crate::Result<SecondFactorOutcome> {
    let ticket = TicketKey::of(ticket);
    let Some(user) = ticket_user(state, &ticket).await? else {
        return Ok(SecondFactorOutcome::InvalidTicket);
    };
    if !two_factor::verify(state, user, factor).await? {
        return Ok(SecondFactorOutcome::Rejected);
    }
    finish_ticket(state, &ticket, Some(user))
        .await
        .map(|session| {
            session.map_or(
                SecondFactorOutcome::InvalidTicket,
                SecondFactorOutcome::SignedIn,
            )
        })
}

/// The user a waiting sign-in belongs to, without using it up.
pub async fn ticket_user(
    state: &GlobalServerContext,
    ticket: &TicketKey,
) -> crate::Result<Option<UserId>> {
    Ok(
        ephemeral_token::get_at::<Ticket>(state, ticket.0.clone(), false)
            .await?
            .map(|waiting| waiting.user),
    )
}

/// Uses up a waiting sign-in whose second factor has been verified and issues its session.
/// `None` when the ticket was used or expired meanwhile, or belongs to someone other than
/// `expected_user`.
pub async fn finish_ticket(
    state: &GlobalServerContext,
    ticket: &TicketKey,
    expected_user: Option<UserId>,
) -> crate::Result<Option<Session>> {
    let Some(waiting) = ephemeral_token::get_at::<Ticket>(state, ticket.0.clone(), true).await?
    else {
        return Ok(None);
    };
    if expected_user.is_some_and(|expected| expected != waiting.user) {
        return Ok(None);
    }
    let mut conn = state.connection_pool.get().await?;
    Ok(Some(
        issue(
            state,
            &mut conn,
            waiting.user,
            SignInMethod::SecondFactor,
            false,
            Utc::now(),
            waiting.provider,
        )
        .await?,
    ))
}

/// Issues a new session token from a live refresh token. A sign-in of an account that has been
/// deleted, or is banned from the deployment, gets none: its refresh token answers as invalid,
/// so the app signs out, and signing in again tells of the ban.
pub async fn try_token_refresh(
    state: &GlobalServerContext,
    mut conn: impl AsMut<AsyncPgConnection>,
    refresh_token_value: &str,
) -> Result<TokenRefreshOutcome, crate::Error> {
    use schema::{refresh_token, session, user};
    let conn = conn.as_mut();
    let refresh_digest = token_digest(refresh_token_value);
    let found: Option<(NaiveDateTime, UserId)> = refresh_token::table
        .inner_join(user::table)
        .select((refresh_token::expires, refresh_token::user))
        .filter(refresh_token::dsl::token.eq(&refresh_digest))
        .filter(user::deleted_at.is_null())
        .first(conn)
        .await
        .optional()?;
    let Some((expires, owner)) = found else {
        return Ok(TokenRefreshOutcome::InvalidToken);
    };
    if expires.and_utc() < Utc::now() {
        return Ok(TokenRefreshOutcome::InvalidToken);
    }
    let session_token_expires = Utc::now() + SESSION_TOKEN_LIFETIME;
    let new_token = crate::signed_token::session_token(&state.token_key, session_token_expires);
    let admitted = conn
        .transaction(|conn| {
            let (new_digest, refresh_digest) = (token_digest(&new_token), &refresh_digest);
            async move {
                match crate::user_ban::admit_sign_in(conn, owner).await {
                    Ok(()) => {}
                    Err(crate::Error::DeploymentBanned { .. }) => return Ok(false),
                    Err(e) => return Err(e),
                }
                diesel::insert_into(session::table)
                    .values((
                        session::dsl::token.eq(new_digest),
                        session::dsl::expires.eq(session_token_expires.naive_utc()),
                        session::dsl::refresh_token.eq(refresh_digest),
                    ))
                    .execute(conn)
                    .await?;
                crate::Result::Ok(true)
            }
            .scope_boxed()
        })
        .await?;
    if !admitted {
        return Ok(TokenRefreshOutcome::InvalidToken);
    }
    Ok(TokenRefreshOutcome::Ok {
        session_token: new_token,
        session_token_expires,
    })
}

/// The form refresh and session tokens are kept in: the SHA-256 of the token, in hex. The
/// database holds no token itself, so a copy of it (a backup, a leaked dump) signs no one in;
/// a presented token is looked up by its digest. The tokens are 256 random bits, so an
/// unsalted, fast digest gives nothing to guess from.
pub fn token_digest(token: &str) -> String {
    use sha2::Digest;
    hex(&sha2::Sha256::digest(token.as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Names a sign-in (a refresh token and the sessions issued from it) without revealing it: the
/// first half of its refresh token's digest (`token_digest`), from that digest. Event streams
/// know which sign-in they belong to by it, `signInsEnded` events name the sign-ins that ended
/// by it, and what waits in Valkey to act on a sign-in (a passkey ceremony, a device link)
/// keeps it rather than the sign-in's tokens.
pub fn sign_in_id(refresh_digest: &str) -> String {
    refresh_digest
        .get(..32)
        .unwrap_or(refresh_digest)
        .to_string()
}

/// `sign_in_id` of the `refresh_token` row in scope, in SQL, compared with the bound value that
/// follows it.
pub const SIGN_IN_ID_IS_SQL: &str = "substr(refresh_token.token, 1, 32) = ";

/// Whether `user`'s sign-in named `sign_in` (`sign_in_id`) is live: its refresh token has not
/// expired or been revoked.
pub async fn sign_in_live(
    conn: &mut AsyncPgConnection,
    user: UserId,
    sign_in: &str,
) -> crate::Result<bool> {
    use schema::refresh_token;
    Ok(diesel::select(diesel::dsl::exists(
        refresh_token::table
            .filter(refresh_token::user.eq(user))
            .filter(refresh_token::expires.gt(Utc::now().naive_utc()))
            .filter(
                diesel::dsl::sql::<diesel::sql_types::Bool>(SIGN_IN_ID_IS_SQL)
                    .bind::<diesel::sql_types::Text, _>(sign_in),
            ),
    ))
    .get_result(conn)
    .await?)
}

/// Tells `user`'s event streams that sign-ins ended: `ended` alone, or without it every one but
/// `kept`. The streams of those sign-ins close.
async fn announce_ended(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    user: UserId,
    ended: Option<String>,
    kept: Option<String>,
) -> crate::Result<()> {
    let at = database_clock(conn).await?;
    crate::publish_event(
        state,
        conn,
        crate::EventScope::User(user),
        &ServerEvent::SignInsEnded { ended, kept, at },
    )
    .await
}

/// The database's clock as it reads now, which a sign-in's `refresh_token.created_at` is set
/// by. Read after a transaction's changes, it is later than the start of every transaction they
/// saw committed, so every sign-in an end of sign-ins or a ban covered began before it.
pub async fn database_clock(conn: &mut AsyncPgConnection) -> crate::Result<DateTime<Utc>> {
    Ok(
        diesel::select(diesel::dsl::sql::<diesel::sql_types::Timestamptz>(
            "clock_timestamp()",
        ))
        .get_result(conn)
        .await?,
    )
}

/// Revokes a refresh token and all sessions issued from it, closing their event streams.
/// Returns whether a refresh token was actually removed; callers treat an unknown token as
/// already revoked.
pub async fn try_logout(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    refresh_token_value: &str,
) -> Result<bool, crate::Error> {
    use schema::{refresh_token, session};
    let refresh_digest = token_digest(refresh_token_value);
    conn.transaction(|conn| {
        async move {
            diesel::delete(session::table)
                .filter(session::dsl::refresh_token.eq(&refresh_digest))
                .execute(conn)
                .await?;
            let owner: Option<UserId> = diesel::delete(refresh_token::table)
                .filter(refresh_token::dsl::token.eq(&refresh_digest))
                .returning(refresh_token::user)
                .get_result(conn)
                .await
                .optional()?;
            if let Some(user) = owner {
                let ended = Some(sign_in_id(&refresh_digest));
                announce_ended(state, conn, user, ended, None).await?;
            }
            Ok(owner.is_some())
        }
        .scope_boxed()
    })
    .await
}

pub enum ChangePasswordOutcome {
    Ok,
    OldPasswordIncorrect,
    RequirementNotMet(PasswordRequirement),
}

/// Changes the caller's password and expires every other session and refresh token belonging
/// to them, and every plugin capability URL of theirs (`app::plugin::capability::revoke_all`), so
/// a stolen credential stops working the moment the owner rotates their password, and tells the
/// account's verified address. The session performing the change stays valid. The old password
/// proves who the caller is for an account without two-factor sign-in; one with it also needs a
/// recent verification. A wrong old password counts toward the user's failure limit
/// (`two_factor::limited`), as one given to re-verify does, so a stolen session cannot guess it.
/// An account without a password (one made through an identity provider) sets its first with a
/// recent verification alone, and `old_password` is not looked at.
pub async fn try_change_password(
    state: &GlobalServerContext,
    caller: &two_factor::Caller,
    config: &crate::aspen_config::AuthConfig,
    old_password: Option<&str>,
    new_password: &str,
) -> Result<ChangePasswordOutcome, crate::Error> {
    caller.ensure_person()?;
    if caller.has_second_factor {
        caller.ensure_recently_verified(config)?;
    }
    let user_id = caller.user;
    let current_session = caller.session_digest.as_str();
    let sign_in = caller.sign_in();
    if let Err(requirement) = check_new_password(new_password) {
        // Refused before the old password is tried, so a password that cannot be set costs no
        // attempt.
        return Ok(ChangePasswordOutcome::RequirementNotMet(requirement));
    }
    // The connection goes back to the pool before the password work, and another is taken
    // after it (see `hash_password`).
    let entry_password_hash: String = {
        let mut conn = state.connection_pool.get().await?;
        schema::user::table
            .select(schema::user::password_hash)
            .filter(
                schema::user::id
                    .eq(&user_id.0)
                    .and(schema::user::deleted_at.is_null()),
            )
            .first(conn.as_mut())
            .await?
    };
    if entry_password_hash.is_empty() {
        caller.ensure_recently_verified(config)?;
    } else {
        let Some(old_password) = old_password.map(str::to_string) else {
            return Ok(ChangePasswordOutcome::OldPasswordIncorrect);
        };
        let right = two_factor::limited(state, user_id, async || {
            check_password(old_password, entry_password_hash).await
        })
        .await?;
        if !right {
            return Ok(ChangePasswordOutcome::OldPasswordIncorrect);
        }
    }
    let new_password_hash = hash_password(new_password.to_string()).await?;
    let current_session = current_session.to_string();
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            diesel::update(
                schema::user::table.filter(
                    schema::user::id
                        .eq(&user_id)
                        .and(schema::user::deleted_at.is_null()),
                ),
            )
            .set(schema::user::password_hash.eq(new_password_hash))
            .execute(conn)
            .await?;
            revoke_other_sessions(state, conn, user_id, &current_session, &sign_in).await?;
            crate::plugin::capability::revoke_all(conn, user_id).await?;
            two_factor::announce(state, conn, user_id).await?;
            crate::email::outbox::notify(
                state,
                conn,
                user_id,
                &crate::email::outbox::Mail::PasswordChanged,
            )
            .await
        }
        .scope_boxed()
    })
    .await?;

    Ok(ChangePasswordOutcome::Ok)
}

/// Expires every session and sign-in of `user_id`, closing their event streams, as when their
/// home withdraws them from this deployment, its moderators ban them, or the account ends.
/// Their phones are no longer woken (`app::push`), which goes by live sign-ins.
pub async fn revoke_all_sessions(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    user_id: UserId,
) -> crate::Result<()> {
    use schema::refresh_token;
    diesel::update(
        refresh_token::table
            .filter(refresh_token::user.eq(user_id))
            .filter(refresh_token::expires.gt(diesel::dsl::now)),
    )
    .set(refresh_token::expires.eq(diesel::dsl::now))
    .execute(conn)
    .await?;
    announce_ended(state, conn, user_id, None, None).await
}

/// Ends every sign-in of the caller but their own, and every plugin capability URL of theirs, as
/// signing out everywhere else does, so whatever a stolen credential opened stops working. It
/// needs a recently verified session, so a stolen session cannot sign the owner out.
pub async fn end_other_sign_ins(
    state: &GlobalServerContext,
    caller: &two_factor::Caller,
) -> crate::Result<()> {
    caller.ensure_recently_verified(&state.config.auth)?;
    let user_id = caller.user;
    let kept = caller.sign_in();
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            revoke_other_sign_ins(state, conn, user_id, &kept).await?;
            crate::plugin::capability::revoke_all(conn, user_id).await
        }
        .scope_boxed()
    })
    .await
}

/// Which of an identity provider's sign-ins its logout ends.
pub enum ProviderSignIns {
    /// Those it made with its session id `sid`, and of `user` when the logout named one too.
    Session { sid: String, user: Option<UserId> },
    /// Every one it made of `user`.
    User(UserId),
}

/// Expires the sign-ins `provider` made that `which` names, and their sessions, closing their
/// event streams; returns how many ended. Sign-ins made another way stay. A device link copies
/// its giver's provider and session id (`issue_linked_session`), so those go with it.
pub async fn end_provider_sign_ins(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    provider: crate::IdentityProviderId,
    which: ProviderSignIns,
) -> crate::Result<usize> {
    use schema::{refresh_token, session};
    let live = refresh_token::table
        .filter(refresh_token::identity_provider.eq(Some(provider)))
        .filter(refresh_token::expires.gt(diesel::dsl::now))
        .into_boxed();
    let live = match &which {
        ProviderSignIns::Session { sid, user } => {
            let live = live.filter(refresh_token::identity_provider_session.eq(Some(sid.clone())));
            match user {
                Some(user) => live.filter(refresh_token::user.eq(*user)),
                None => live,
            }
        }
        ProviderSignIns::User(user) => live.filter(refresh_token::user.eq(*user)),
    };
    let ended: Vec<(String, UserId)> = live
        .select((refresh_token::token, refresh_token::user))
        .load(conn)
        .await?;
    if ended.is_empty() {
        return Ok(0);
    }
    let tokens: Vec<&String> = ended.iter().map(|(token, _)| token).collect();
    diesel::update(refresh_token::table.filter(refresh_token::token.eq_any(&tokens)))
        .set(refresh_token::expires.eq(diesel::dsl::now))
        .execute(conn)
        .await?;
    diesel::update(
        session::table
            .filter(session::refresh_token.eq_any(&tokens))
            .filter(session::expires.gt(diesel::dsl::now)),
    )
    .set(session::expires.eq(diesel::dsl::now))
    .execute(conn)
    .await?;
    for (token, user) in &ended {
        announce_ended(state, conn, *user, Some(sign_in_id(token)), None).await?;
    }
    Ok(ended.len())
}

/// Expires every sign-in of `user_id` and its sessions except the sign-in named `kept`
/// (`sign_in_id`), as adding a first second factor and signing out everywhere else do, so a
/// stolen credential stops working once its owner secures the account.
pub async fn revoke_other_sign_ins(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    user_id: UserId,
    kept: &str,
) -> crate::Result<()> {
    let other = format!("NOT ({SIGN_IN_ID_IS_SQL}$1)");
    diesel::sql_query(format!(
        "
        UPDATE session
        SET expires = now()
        FROM refresh_token
        WHERE refresh_token.token = session.refresh_token
            AND refresh_token.user = $2
            AND session.expires > now()
            AND {other};
    "
    ))
    .bind::<diesel::sql_types::Text, _>(kept)
    .bind::<diesel::sql_types::Uuid, _>(&user_id)
    .execute(conn)
    .await?;
    diesel::sql_query(format!(
        "
        UPDATE refresh_token
        SET expires = now()
        WHERE refresh_token.user = $2
            AND refresh_token.expires > now()
            AND {other};
    "
    ))
    .bind::<diesel::sql_types::Text, _>(kept)
    .bind::<diesel::sql_types::Uuid, _>(&user_id)
    .execute(conn)
    .await?;
    announce_ended(state, conn, user_id, None, Some(kept.to_string())).await
}

/// Expires every session of `user_id` except the one whose digest is `current_session`
/// (`token_digest`), and every sign-in except `kept` (`sign_in_id`), the one that session
/// belongs to, so a stolen credential stops working once its owner secures the account.
pub async fn revoke_other_sessions(
    state: &impl Publishing,
    conn: &mut AsyncPgConnection,
    user_id: UserId,
    current_session: &str,
    kept: &str,
) -> crate::Result<()> {
    expire_other_sessions(conn, user_id, current_session, kept).await?;
    announce_ended(state, conn, user_id, None, Some(kept.to_string())).await
}

/// The writes of [`revoke_other_sessions`]. The sign-in kept is the one the caller's session
/// was authenticated as part of, never looked up from the session's row: a row gone by now
/// (the sign-in signed out meanwhile) keeps nothing, where a lookup finding none would
/// compare every sign-in with `NULL` and end none.
async fn expire_other_sessions(
    conn: &mut AsyncPgConnection,
    user_id: UserId,
    current_session: &str,
    kept: &str,
) -> crate::Result<()> {
    diesel::sql_query(
        "
        UPDATE session
        SET expires = now()
        FROM refresh_token
        WHERE refresh_token.token = session.refresh_token
            AND session.token != $1
            AND refresh_token.user = $2
            AND session.expires > now();
    ",
    )
    .bind::<diesel::sql_types::Text, _>(current_session)
    .bind::<diesel::sql_types::Uuid, _>(&user_id)
    .execute(conn)
    .await?;
    diesel::sql_query(format!(
        "
        UPDATE refresh_token
        SET expires = now()
        WHERE refresh_token.user = $2
            AND refresh_token.expires > now()
            AND NOT ({SIGN_IN_ID_IS_SQL}$1);
    "
    ))
    .bind::<diesel::sql_types::Text, _>(kept)
    .bind::<diesel::sql_types::Uuid, _>(&user_id)
    .execute(conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod token_tests {
    use super::*;

    #[test]
    fn a_sign_in_id_is_the_first_half_of_its_refresh_tokens_digest() {
        let digest = token_digest("abc");
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sign_in_id(&digest), "ba7816bf8f01cfea414140de5dae2223");
    }
}

#[cfg(test)]
mod revocation_tests {
    use super::*;
    use diesel::QueryableByName;
    use diesel_async::SimpleAsyncConnection;
    use uuid::Uuid;

    #[derive(QueryableByName)]
    struct Live {
        #[diesel(sql_type = diesel::sql_types::Text)]
        token: String,
    }

    async fn live(conn: &mut AsyncPgConnection, table: &str, user: Uuid) -> Vec<String> {
        let owner = match table {
            "session" => "refresh_token IN (SELECT token FROM refresh_token WHERE \"user\" = $1)",
            _ => "\"user\" = $1",
        };
        diesel::sql_query(format!(
            "SELECT token FROM {table} WHERE {owner} AND expires > now() ORDER BY token"
        ))
        .bind::<diesel::sql_types::Uuid, _>(user)
        .load::<Live>(conn)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.token)
        .collect()
    }

    /// Runs against the database `DATABASE_URL` names, inside a transaction that is never
    /// committed; without one it checks nothing.
    #[tokio::test]
    async fn a_password_change_keeps_the_callers_sign_in_and_no_other() {
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let user = Uuid::now_v7();
        let (mine, theirs) = (token_digest("mine"), token_digest("theirs"));
        conn.batch_execute(&format!(
            r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at)
                   VALUES ('{user}', '{user}', '', now(), now());
               INSERT INTO refresh_token (token, expires, "user", method) VALUES
                   ('{mine}', now() + interval '1 day', '{user}', 'password'),
                   ('{theirs}', now() + interval '1 day', '{user}', 'password');
               INSERT INTO session (token, expires, refresh_token) VALUES
                   ('current', now() + interval '1 hour', '{mine}'),
                   ('earlier', now() + interval '1 hour', '{mine}'),
                   ('stolen', now() + interval '1 hour', '{theirs}');"#
        ))
        .await
        .unwrap();
        // With the caller's session row gone, as when its sign-in is signed out while the
        // password is hashed, every other sign-in still ends.
        conn.batch_execute("SAVEPOINT before").await.unwrap();
        conn.batch_execute(&format!(
            "DELETE FROM session WHERE refresh_token = '{mine}';
             DELETE FROM refresh_token WHERE token = '{mine}'"
        ))
        .await
        .unwrap();
        expire_other_sessions(&mut conn, UserId(user), "current", &sign_in_id(&mine))
            .await
            .unwrap();
        assert!(live(&mut conn, "session", user).await.is_empty());
        assert!(live(&mut conn, "refresh_token", user).await.is_empty());
        conn.batch_execute("ROLLBACK TO SAVEPOINT before")
            .await
            .unwrap();

        expire_other_sessions(&mut conn, UserId(user), "current", &sign_in_id(&mine))
            .await
            .unwrap();
        assert_eq!(live(&mut conn, "session", user).await, ["current"]);
        assert_eq!(live(&mut conn, "refresh_token", user).await, [mine]);
    }
}

#[cfg(test)]
mod password_work_tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn work_beyond_the_allowance_waits_and_then_is_refused() {
        let allowance = std::sync::Arc::new(PasswordWork {
            permits: tokio::sync::Semaphore::new(1),
            wait: Duration::from_millis(100),
        });
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let holder = tokio::spawn({
            let allowance = allowance.clone();
            async move {
                allowance
                    .run(move || {
                        let _ = started_tx.send(());
                        let _ = release_rx.recv();
                    })
                    .await
            }
        });
        started_rx.await.unwrap();
        assert!(matches!(
            allowance.run(|| ()).await,
            Err(crate::Error::Busy)
        ));
        release_tx.send(()).unwrap();
        holder.await.unwrap().unwrap();
        assert_eq!(allowance.run(|| 7).await.unwrap(), 7);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stand-in hash costs what a real one does: it parses, and has the parameters new
    /// hashes are made with.
    #[test]
    fn unmatchable_hash_has_default_parameters() {
        let hash = PasswordHash::new(UNMATCHABLE_PASSWORD_HASH).unwrap();
        let defaults = argon2::Params::default();
        let params = argon2::Params::try_from(&hash).unwrap();
        assert_eq!(hash.algorithm, argon2::Algorithm::Argon2id.ident());
        assert_eq!(params.m_cost(), defaults.m_cost());
        assert_eq!(params.t_cost(), defaults.t_cost());
        assert_eq!(params.p_cost(), defaults.p_cost());
    }

    #[test]
    fn new_password_lengths() {
        assert_eq!(
            check_new_password("short"),
            Err(PasswordRequirement::Length)
        );
        assert_eq!(check_new_password("long enough"), Ok(()));
        assert_eq!(check_new_password(&"x".repeat(PASSWORD_MAX_BYTES)), Ok(()));
        assert_eq!(
            check_new_password(&"x".repeat(PASSWORD_MAX_BYTES + 1)),
            Err(PasswordRequirement::MaxLength)
        );
    }
}
