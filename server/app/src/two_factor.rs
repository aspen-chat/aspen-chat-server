//! Second factors and the rules around them.
//!
//! An account has two-factor sign-in on while it holds at least one second factor: a confirmed
//! authenticator app (TOTP, RFC 6238) or a passkey. While it is on, a password alone never
//! completes a sign-in, and the account holds single-use recovery codes that stand in for a lost
//! factor. The codes are made when the first factor is added, together with signing out every
//! other session, and dropped when the last one is removed.
//!
//! Changes to security settings need the session to have proved who its user is recently
//! (`Caller::ensure_recently_verified`): at sign-in, or again through `reauthenticate`. With
//! two-factor on, re-verifying takes a second factor, so a stolen session token cannot turn it
//! off. Wrong codes are counted per user (`MAX_FAILURES` within `FAILURE_WINDOW_SECONDS`), which
//! bounds guessing however many sign-in attempts an attacker who knows the password starts.

use crate::CHACHA_RNG;
use crate::UserId;
use crate::aspen_config::AuthConfig;
use crate::context::GlobalServerContext;
use crate::deployment_settings::DeploymentSettings;
use crate::email::outbox::{Factor, Mail};
use crate::t;
use aspen_schema::{passkey, recovery_code, refresh_token, totp_secret, user};
use chrono::{DateTime, Duration, Utc};
use data_encoding::BASE32_NOPAD;
use diesel::prelude::*;
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use hmac::{Hmac, Mac};
use rand::RngExt;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// How many recovery codes an account holds.
pub const RECOVERY_CODE_COUNT: usize = 10;
/// Wrong codes or passwords a user may enter within `FAILURE_WINDOW_SECONDS`.
const MAX_FAILURES: i64 = 10;
const FAILURE_WINDOW_SECONDS: i64 = 15 * 60;
/// Wrong codes or passwords a user may enter within `DAILY_WINDOW_SECONDS`, however the shorter
/// windows fall: without it, ten guesses every quarter hour would be nearly a thousand a day,
/// enough to find a six-digit code within months.
const DAILY_MAX_FAILURES: i64 = 20;
const DAILY_WINDOW_SECONDS: i64 = 24 * 60 * 60;
/// How far back a password reset by email reaches to remove second factors and recovery codes
/// (`remove_recent`).
pub const RESET_REACH: Duration = Duration::days(7);

/// RFC 6238 parameters every authenticator app supports: HMAC-SHA1, six digits, 30 seconds.
const TOTP_STEP_SECONDS: i64 = 30;
const TOTP_DIGITS: u32 = 6;
/// 160 bits, the HMAC-SHA1 block size RFC 4226 recommends.
const TOTP_SECRET_BYTES: usize = 20;

/// Crockford's base32 alphabet, lowercase: no `i`, `l`, `o`, or `u`, so a code read aloud or
/// copied by hand is hard to get wrong.
const RECOVERY_ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
/// Ten symbols, 50 bits, shown as two groups of five.
const RECOVERY_CODE_LENGTH: usize = 10;

/// The authenticated session a request arrived with, as the sign-in rules see it.
#[derive(Clone, Debug)]
pub struct Caller {
    pub user: UserId,
    /// The digest of the session's token (`login::token_digest`).
    pub session_digest: String,
    /// The digest of the refresh token the session was issued from; it stands for the sign-in.
    pub refresh_digest: String,
    /// When the sign-in last proved who its user is.
    pub verified_at: DateTime<Utc>,
    pub has_second_factor: bool,
    /// Whether the caller is a bot (`app::bot`). A bot has no password or second factor, and
    /// changes no security settings.
    pub bot: bool,
    /// How the sign-in proved who its user is.
    pub method: crate::login::SignInMethod,
    /// Whether the caller is a user of another deployment, whose sign-in and its security are
    /// their home's (`app::federation::abroad`).
    pub foreign: bool,
    /// Whether the account has an email address it has not verified (`app::email`).
    pub email_unverified: bool,
}

impl Caller {
    /// The sign-in the session belongs to (`login::sign_in_id`).
    pub fn sign_in(&self) -> String {
        crate::login::sign_in_id(&self.refresh_digest)
    }

    /// The sign-in the session belongs to, or `None` for a bot's token, which belongs to none.
    pub fn sign_in_held(&self) -> Option<String> {
        (!self.refresh_digest.is_empty()).then(|| self.sign_in())
    }

    /// Until when the session counts as recently verified.
    pub fn verified_until(&self, config: &AuthConfig) -> DateTime<Utc> {
        self.verified_at + reverify_window(config)
    }

    /// Refuses a bot what only a person's sign-in has: a password, second factors, and the
    /// verifications they give.
    pub fn ensure_person(&self) -> crate::Result<()> {
        if self.bot {
            Err(crate::Error::Forbidden(t!("botNoSignInSecurity")))
        } else if self.foreign {
            Err(crate::Error::Forbidden(t!("foreignNoSignInSecurity")))
        } else {
            Ok(())
        }
    }

    pub fn ensure_recently_verified(&self, config: &AuthConfig) -> crate::Result<()> {
        self.ensure_person()?;
        if Utc::now() < self.verified_until(config) {
            Ok(())
        } else {
            Err(crate::Error::ReauthenticationRequired)
        }
    }

    /// Whether `settings` require a second factor this account does not have yet. Such a
    /// session may only add one, or sign out.
    pub fn enrollment_required(&self, settings: &DeploymentSettings) -> bool {
        settings.require_two_factor && !self.bot && !self.foreign && !self.has_second_factor
    }

    /// Whether `settings` require a verified email address and this account's is not. Such a
    /// session may only verify, change, or resend it, or sign out.
    pub fn verification_required(&self, settings: &DeploymentSettings) -> bool {
        settings.email_verification_required && self.email_unverified
    }
}

fn reverify_window(config: &AuthConfig) -> Duration {
    Duration::seconds(i64::try_from(config.reverify_seconds).unwrap_or(i64::MAX / 1000))
}

/// Which second factors an account can use to finish signing in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SecondFactorMethods {
    pub totp: bool,
    pub passkey: bool,
    pub recovery_code: bool,
}

impl SecondFactorMethods {
    pub fn any_factor(self) -> bool {
        self.totp || self.passkey
    }
}

/// A second factor presented as text.
#[derive(Clone, Debug)]
pub enum SecondFactor {
    Totp(String),
    RecoveryCode(String),
}

pub async fn methods(
    conn: &mut AsyncPgConnection,
    user_id: UserId,
) -> crate::Result<SecondFactorMethods> {
    let totp = diesel::select(diesel::dsl::exists(
        totp_secret::table
            .filter(totp_secret::user.eq(user_id))
            .filter(totp_secret::confirmed_at.is_not_null()),
    ))
    .get_result::<bool>(conn)
    .await?;
    let passkey = diesel::select(diesel::dsl::exists(
        passkey::table.filter(passkey::user.eq(user_id)),
    ))
    .get_result::<bool>(conn)
    .await?;
    let recovery_code = diesel::select(diesel::dsl::exists(
        recovery_code::table
            .filter(recovery_code::user.eq(user_id))
            .filter(recovery_code::used_at.is_null()),
    ))
    .get_result::<bool>(conn)
    .await?;
    Ok(SecondFactorMethods {
        totp,
        passkey,
        recovery_code,
    })
}

/// The SQL condition that the `user` row in a query has an email address it has not verified,
/// answered in the per-request session lookup as [`HAS_SECOND_FACTOR_SQL`] is.
pub const EMAIL_UNVERIFIED_SQL: &str = "EXISTS (SELECT 1 FROM user_email e \
     WHERE e.\"user\" = \"user\".id AND e.verified_at IS NULL)";

/// SQL that is true when the row of `"user"` in scope holds a second factor. Kept as one
/// fragment so the per-request session lookup answers it in the same query.
pub const HAS_SECOND_FACTOR_SQL: &str = "(EXISTS (SELECT 1 FROM totp_secret t \
     WHERE t.\"user\" = \"user\".id AND t.confirmed_at IS NOT NULL) \
     OR EXISTS (SELECT 1 FROM passkey p WHERE p.\"user\" = \"user\".id))";

// ---------------------------------------------------------------------------------------------
// Failure counting
// ---------------------------------------------------------------------------------------------

/// Runs `check`, which answers whether a presented secret was right, under the failure limits:
/// refused outright once either is reached, a wrong answer counted, a right one clearing the
/// quarter hour's count. When a wrong answer reaches the daily limit, the account's address is
/// told (`outbox::Mail::SignInLocked`), once. The counts are in PostgreSQL
/// (`app::attempt_count`), so no restart lifts them.
pub async fn limited<F>(
    state: &GlobalServerContext,
    user_id: UserId,
    check: F,
) -> crate::Result<bool>
where
    F: AsyncFnOnce() -> crate::Result<bool>,
{
    match limited_in(&state.connection_pool, user_id, check).await? {
        Attempt::Checked(right) => Ok(right),
        Attempt::Refused { locked_now } => {
            if locked_now {
                tracing::warn!(user = %user_id.0, "a day's worth of wrong codes or passwords; refusing them for a day");
                let mut conn = state.connection_pool.get().await?;
                crate::email::outbox::notify(state, &mut conn, user_id, &Mail::SignInLocked)
                    .await?;
            }
            Err(crate::Error::TooManyAttempts)
        }
    }
}

enum Attempt {
    /// Checked, and whether it was right.
    Checked(bool),
    /// Refused unchecked, a limit having been reached; `locked_now` when this attempt is the
    /// first the daily limit refuses.
    Refused { locked_now: bool },
}

/// Counts one attempt at the count `key`, whose window of `window_seconds` starts with its first
/// attempt, and answers how many the window holds now. Counting before checking, as every guess
/// of a secret here does, means attempts sent all at once are checked no more often than the
/// limit allows. The count and its expiry are set together, so a lost connection never leaves a
/// count that does not expire. Used for counts that live and die with a short-lived record of
/// their own in Valkey (a password reset's misses, an address's verification tries); an
/// account's own limits are `attempt_count`'s.
pub async fn count_attempt(
    ephemeral: &aspen_ephemeral::Ephemeral,
    key: &str,
    window_seconds: i64,
) -> crate::Result<i64> {
    Ok(ephemeral.count_attempt(key, window_seconds).await?)
}

/// `limited` on `user`'s counts. The attempt is counted before `check` runs, so however many
/// arrive at once, no more than `MAX_FAILURES` are checked in a quarter hour, or
/// `DAILY_MAX_FAILURES` in a day, without one succeeding. A right answer clears the quarter
/// hour's count and is taken off the day's, which keeps its wrong ones; an attempt that could
/// not be checked (an error, not a wrong answer) is taken back off both. No connection is held
/// while `check` runs, which may need one of its own.
async fn limited_in<F>(
    pool: &crate::database::Pool,
    user: UserId,
    check: F,
) -> crate::Result<Attempt>
where
    F: AsyncFnOnce() -> crate::Result<bool>,
{
    use crate::attempt_count::{self, Kind};
    let [short, daily] = attempt_count::add(
        pool.get().await?.as_mut(),
        user,
        [
            (Kind::SignInFailures, FAILURE_WINDOW_SECONDS),
            (Kind::SignInFailuresDaily, DAILY_WINDOW_SECONDS),
        ],
    )
    .await?;
    if short > MAX_FAILURES || daily > DAILY_MAX_FAILURES {
        return Ok(Attempt::Refused {
            locked_now: daily == DAILY_MAX_FAILURES + 1,
        });
    }
    match check().await {
        Ok(true) => {
            let mut conn = pool.get().await?;
            attempt_count::clear(conn.as_mut(), user, Kind::SignInFailures).await?;
            attempt_count::take_back(conn.as_mut(), user, &[Kind::SignInFailuresDaily]).await?;
            Ok(Attempt::Checked(true))
        }
        Ok(false) => Ok(Attempt::Checked(false)),
        Err(e) => {
            attempt_count::take_back(
                pool.get().await?.as_mut(),
                user,
                &[Kind::SignInFailures, Kind::SignInFailuresDaily],
            )
            .await?;
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------------------------
// TOTP
// ---------------------------------------------------------------------------------------------

/// The HOTP value (RFC 4226) of `secret` at counter `step`, as the zero-padded digits an
/// authenticator app shows.
fn hotp(secret: &[u8], step: u64) -> String {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("HMAC accepts keys of any length");
    mac.update(&step.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest[digest.len() - 1] & 0x0f);
    let binary = u32::from_be_bytes([
        digest[offset] & 0x7f,
        digest[offset + 1],
        digest[offset + 2],
        digest[offset + 3],
    ]);
    format!(
        "{:0width$}",
        binary % 10u32.pow(TOTP_DIGITS),
        width = TOTP_DIGITS as usize
    )
}

/// The time step a code shown at Unix time `unix_seconds` belongs to.
fn totp_step(unix_seconds: i64) -> i64 {
    unix_seconds.div_euclid(TOTP_STEP_SECONDS)
}

/// The step `code` is valid for, allowing one step of clock drift either way and refusing any
/// step at or before `last_used_step`, so a code is accepted once. Spaces in the code are
/// ignored, as apps often show it in two groups.
fn match_totp(
    secret: &[u8],
    code: &str,
    now_step: i64,
    last_used_step: Option<i64>,
) -> Option<i64> {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if code.len() != TOTP_DIGITS as usize || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut found = None;
    // Every candidate is computed and compared, so timing does not reveal which one matched.
    for step in [now_step - 1, now_step, now_step + 1] {
        let Ok(counter) = u64::try_from(step) else {
            continue;
        };
        let matches: bool = hotp(secret, counter)
            .as_bytes()
            .ct_eq(code.as_bytes())
            .into();
        let fresh = last_used_step.is_none_or(|last| step > last);
        if matches && fresh && found.is_none() {
            found = Some(step);
        }
    }
    found
}

/// The Key URI an authenticator app reads. Its label is one path segment, `issuer:account`,
/// which apps split at the first colon, encoded or not, so an issuer holding a colon is left
/// out of the label and named by the `issuer` parameter alone.
fn otpauth_uri(secret: &[u8], issuer: &str, account: &str) -> String {
    let mut uri = url::Url::parse("otpauth://totp/").expect("static URL parses");
    let label = if issuer.contains(':') {
        account.to_owned()
    } else {
        format!("{issuer}:{account}")
    };
    uri.path_segments_mut()
        .expect("the URL has a host, so a path of segments")
        .pop_if_empty()
        .push(&label);
    uri.query_pairs_mut()
        .append_pair("secret", &BASE32_NOPAD.encode(secret))
        .append_pair("issuer", issuer)
        .append_pair("algorithm", "SHA1")
        .append_pair("digits", &TOTP_DIGITS.to_string())
        .append_pair("period", &TOTP_STEP_SECONDS.to_string());
    uri.to_string()
}

/// A new authenticator app secret, not yet a factor.
pub struct TotpEnrollment {
    /// The secret in base32, for typing into an app by hand.
    pub secret: String,
    /// The `otpauth://` URI an app reads from a QR code.
    pub uri: String,
}

/// Makes a new authenticator app secret for the caller, replacing any that was never
/// confirmed. It becomes a factor when `confirm_totp` sees a correct code from it.
pub async fn begin_totp(
    state: &GlobalServerContext,
    caller: &Caller,
) -> crate::Result<TotpEnrollment> {
    caller.ensure_recently_verified(&state.config.auth)?;
    let mut conn = state.connection_pool.get().await?;
    let secret = CHACHA_RNG.with(|rng| rng.borrow_mut().random::<[u8; TOTP_SECRET_BYTES]>());
    let user_id = caller.user;
    let name = conn
        .transaction(|conn| {
            async move {
                let confirmed = diesel::select(diesel::dsl::exists(
                    totp_secret::table
                        .filter(totp_secret::user.eq(user_id))
                        .filter(totp_secret::confirmed_at.is_not_null()),
                ))
                .get_result::<bool>(conn)
                .await?;
                if confirmed {
                    return Err(crate::Error::Conflict(t!("totpAlreadyEnabled")));
                }
                diesel::insert_into(totp_secret::table)
                    .values((
                        totp_secret::user.eq(user_id),
                        totp_secret::secret.eq(secret.as_slice()),
                    ))
                    .on_conflict(totp_secret::user)
                    .do_update()
                    .set((
                        totp_secret::secret.eq(secret.as_slice()),
                        totp_secret::created_at.eq(diesel::dsl::now),
                    ))
                    .execute(conn)
                    .await?;
                user::table
                    .select(user::name)
                    .filter(user::id.eq(user_id))
                    .first::<String>(conn)
                    .await
                    .map_err(crate::Error::from)
            }
            .scope_boxed()
        })
        .await?;
    Ok(TotpEnrollment {
        secret: BASE32_NOPAD.encode(&secret),
        uri: otpauth_uri(&secret, state.settings().name(), &name),
    })
}

/// Confirms the caller's pending authenticator app with a code from it, making it a factor.
/// Returns fresh recovery codes when this turned two-factor sign-in on.
pub async fn confirm_totp(
    state: &GlobalServerContext,
    caller: &Caller,
    code: &str,
) -> crate::Result<Option<Vec<String>>> {
    caller.ensure_recently_verified(&state.config.auth)?;
    let user_id = caller.user;
    let secret: Vec<u8> = {
        let mut conn = state.connection_pool.get().await?;
        totp_secret::table
            .select(totp_secret::secret)
            .filter(totp_secret::user.eq(user_id))
            .filter(totp_secret::confirmed_at.is_null())
            .first(&mut conn)
            .await?
    };
    let step = match_totp(&secret, code, totp_step(Utc::now().timestamp()), None);
    let ok = limited(state, user_id, async || Ok(step.is_some())).await?;
    let Some(step) = step.filter(|_| ok) else {
        return Err(crate::Error::VerificationFailed);
    };
    let mut conn = state.connection_pool.get().await?;
    let sign_in = caller.sign_in();
    conn.transaction(|conn| {
        async move {
            let first = !methods(conn, user_id).await?.any_factor();
            let confirmed = diesel::update(
                totp_secret::table
                    .filter(totp_secret::user.eq(user_id))
                    .filter(totp_secret::secret.eq(&secret))
                    .filter(totp_secret::confirmed_at.is_null()),
            )
            .set((
                totp_secret::confirmed_at.eq(diesel::dsl::now),
                totp_secret::last_used_step.eq(step),
            ))
            .execute(conn)
            .await?;
            if confirmed == 0 {
                // Replaced or confirmed by another request since it was read.
                return Err(crate::Error::Diesel(diesel::result::Error::NotFound));
            }
            factor_added(
                state,
                conn,
                user_id,
                &sign_in,
                first,
                Factor::AuthenticatorApp,
            )
            .await
        }
        .scope_boxed()
    })
    .await
}

/// Removes the caller's authenticator app.
pub async fn remove_totp(state: &GlobalServerContext, caller: &Caller) -> crate::Result<()> {
    caller.ensure_recently_verified(&state.config.auth)?;
    let user_id = caller.user;
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let confirmed: Option<DateTime<Utc>> =
                diesel::delete(totp_secret::table.filter(totp_secret::user.eq(user_id)))
                    .returning(totp_secret::confirmed_at)
                    .get_result(conn)
                    .await?;
            // One never confirmed was not a factor.
            if confirmed.is_none() {
                return Ok(());
            }
            factor_removed(state, conn, user_id, Factor::AuthenticatorApp).await
        }
        .scope_boxed()
    })
    .await
}

/// Checks a code against the user's confirmed authenticator app and, when it is right, records
/// its step so it cannot be used again.
async fn use_totp(
    conn: &mut AsyncPgConnection,
    user_id: UserId,
    code: &str,
) -> crate::Result<bool> {
    let code = code.to_string();
    conn.transaction(|conn| {
        async move {
            let row: Option<(Vec<u8>, Option<i64>)> = totp_secret::table
                .select((totp_secret::secret, totp_secret::last_used_step))
                .filter(totp_secret::user.eq(user_id))
                .filter(totp_secret::confirmed_at.is_not_null())
                .for_update()
                .first(conn)
                .await
                .optional()?;
            let Some((secret, last_used_step)) = row else {
                return Ok(false);
            };
            let Some(step) = match_totp(
                &secret,
                &code,
                totp_step(Utc::now().timestamp()),
                last_used_step,
            ) else {
                return Ok(false);
            };
            diesel::update(totp_secret::table.filter(totp_secret::user.eq(user_id)))
                .set(totp_secret::last_used_step.eq(step))
                .execute(conn)
                .await?;
            Ok(true)
        }
        .scope_boxed()
    })
    .await
}

// ---------------------------------------------------------------------------------------------
// Recovery codes
// ---------------------------------------------------------------------------------------------

fn new_recovery_code() -> String {
    let symbols: [u8; RECOVERY_CODE_LENGTH] = CHACHA_RNG.with(|rng| {
        let mut rng = rng.borrow_mut();
        std::array::from_fn(|_| RECOVERY_ALPHABET[rng.random_range(0..RECOVERY_ALPHABET.len())])
    });
    let (first, second) = symbols.split_at(RECOVERY_CODE_LENGTH / 2);
    format!(
        "{}-{}",
        std::str::from_utf8(first).expect("alphabet is ASCII"),
        std::str::from_utf8(second).expect("alphabet is ASCII")
    )
}

/// The code as stored: lowercase, separators dropped, and the letters Crockford's base32 reads
/// as digits (`i`, `l` as 1, `o` as 0) mapped to them.
fn normalize_recovery_code(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| match c.to_ascii_lowercase() {
            'i' | 'l' => '1',
            'o' => '0',
            other => other,
        })
        .collect()
}

fn recovery_code_digest(code: &str) -> Vec<u8> {
    Sha256::digest(normalize_recovery_code(code).as_bytes()).to_vec()
}

async fn replace_recovery_codes(
    conn: &mut AsyncPgConnection,
    user_id: UserId,
) -> crate::Result<Vec<String>> {
    diesel::delete(recovery_code::table.filter(recovery_code::user.eq(user_id)))
        .execute(conn)
        .await?;
    let codes: Vec<String> = (0..RECOVERY_CODE_COUNT)
        .map(|_| new_recovery_code())
        .collect();
    let rows: Vec<_> = codes
        .iter()
        .map(|code| {
            (
                recovery_code::user.eq(user_id),
                recovery_code::code_hash.eq(recovery_code_digest(code)),
            )
        })
        .collect();
    diesel::insert_into(recovery_code::table)
        .values(rows)
        .execute(conn)
        .await?;
    Ok(codes)
}

async fn use_recovery_code(
    conn: &mut AsyncPgConnection,
    user_id: UserId,
    code: &str,
) -> crate::Result<bool> {
    let used = diesel::update(
        recovery_code::table
            .filter(recovery_code::user.eq(user_id))
            .filter(recovery_code::code_hash.eq(recovery_code_digest(code)))
            .filter(recovery_code::used_at.is_null()),
    )
    .set(recovery_code::used_at.eq(diesel::dsl::now))
    .execute(conn)
    .await?;
    Ok(used == 1)
}

/// Replaces the caller's recovery codes with a new set, which is returned once and never
/// again.
pub async fn regenerate_recovery_codes(
    state: &GlobalServerContext,
    caller: &Caller,
) -> crate::Result<Vec<String>> {
    caller.ensure_recently_verified(&state.config.auth)?;
    let user_id = caller.user;
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            if !methods(conn, user_id).await?.any_factor() {
                return Err(crate::Error::Conflict(t!("twoFactorNotEnabled")));
            }
            let codes = replace_recovery_codes(conn, user_id).await?;
            announce(state, conn, user_id).await?;
            Ok(codes)
        }
        .scope_boxed()
    })
    .await
}

// ---------------------------------------------------------------------------------------------
// Adding and removing factors
// ---------------------------------------------------------------------------------------------

/// Tells the user's devices that something their security settings show changed
/// (`SecurityChanged`), for whichever shows them to read them again. Called inside the
/// transaction of every write to what [`overview`] reads, but for an account's deletion, which
/// ends its streams.
pub async fn announce(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    user: UserId,
) -> crate::Result<()> {
    crate::publish_event(
        state,
        conn,
        crate::EventScope::User(user),
        &aspen_wire::message_enum::server_event::ServerEvent::SecurityChanged { user },
    )
    .await
}

/// Called in the transaction that added `factor`, by the sign-in named `sign_in`
/// (`login::sign_in_id`). `first` says whether the account had none before it; if so,
/// two-factor sign-in has just turned on, so the account gets recovery codes and every other
/// sign-in is signed out. The account's address is told either way.
pub async fn factor_added(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    user_id: UserId,
    sign_in: &str,
    first: bool,
    factor: Factor,
) -> crate::Result<Option<Vec<String>>> {
    crate::email::outbox::notify(state, conn, user_id, &Mail::SecondFactorAdded { factor }).await?;
    announce(state, conn, user_id).await?;
    if !first {
        return Ok(None);
    }
    let codes = replace_recovery_codes(conn, user_id).await?;
    crate::login::revoke_other_sign_ins(state, conn, user_id, sign_in).await?;
    Ok(Some(codes))
}

/// Called in the transaction that removed `factor`, telling the account's address. When it was
/// the last, two-factor sign-in is off and the recovery codes go with it, unless the server
/// requires a second factor, in which case the removal is refused and the transaction rolls
/// back.
pub async fn factor_removed(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    user_id: UserId,
    factor: Factor,
) -> crate::Result<()> {
    if !methods(conn, user_id).await?.any_factor() {
        if state.settings().require_two_factor {
            return Err(crate::Error::LastSecondFactor);
        }
        diesel::delete(recovery_code::table.filter(recovery_code::user.eq(user_id)))
            .execute(conn)
            .await?;
    }
    announce(state, conn, user_id).await?;
    crate::email::outbox::notify(state, conn, user_id, &Mail::SecondFactorRemoved { factor }).await
}

/// What a password reset took from an account (`remove_recent`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemovedRecent {
    /// How many second factors went.
    pub factors: u32,
    /// Whether the account keeps second factors but was left no recovery codes, all of them
    /// having been issued within [`RESET_REACH`]: its owner signs in with a factor and makes
    /// new ones.
    pub recovery_codes_gone: bool,
}

/// Removes the second factors added to `user_id`'s account within [`RESET_REACH`], and the
/// recovery codes issued within it, as a password reset by email does, answering what went. Someone who took over the account (its password and a session) can add a
/// factor of their own, and with the account's first factor receive its recovery codes; a
/// reset by its owner takes those away, while the factors the owner held before keep it
/// asking for one of theirs. Codes issued with or after a recent factor are as suspect as the
/// factor, so they go too; when no factor is left, so do the rest, as removing the last one
/// does, and the owner adds one again (being asked to, where the deployment requires one).
/// No codes are made in place of those removed: mailing them would hand a second factor to
/// whoever holds the mailbox, the one thing a reset proves, so the owner is told instead.
pub async fn remove_recent(
    conn: &mut AsyncPgConnection,
    user_id: UserId,
) -> crate::Result<RemovedRecent> {
    let since = Utc::now() - RESET_REACH;
    let apps = diesel::delete(
        totp_secret::table
            .filter(totp_secret::user.eq(user_id))
            .filter(totp_secret::confirmed_at.ge(since)),
    )
    .execute(conn)
    .await?;
    let passkeys = diesel::delete(
        passkey::table
            .filter(passkey::user.eq(user_id))
            .filter(passkey::created_at.ge(since)),
    )
    .execute(conn)
    .await?;
    let codes = recovery_code::table.filter(recovery_code::user.eq(user_id));
    let mut recovery_codes_gone = false;
    if methods(conn, user_id).await?.any_factor() {
        let removed = diesel::delete(codes.filter(recovery_code::created_at.ge(since)))
            .execute(conn)
            .await?;
        if removed > 0 {
            let left: i64 = codes.count().get_result(conn).await?;
            recovery_codes_gone = left == 0;
        }
    } else {
        diesel::delete(codes).execute(conn).await?;
    }
    Ok(RemovedRecent {
        factors: u32::try_from(apps + passkeys).unwrap_or(u32::MAX),
        recovery_codes_gone,
    })
}

/// Removes every credential of a user whose account is being deleted.
pub async fn remove_all(conn: &mut AsyncPgConnection, user_id: UserId) -> crate::Result<()> {
    diesel::delete(recovery_code::table.filter(recovery_code::user.eq(user_id)))
        .execute(conn)
        .await?;
    diesel::delete(totp_secret::table.filter(totp_secret::user.eq(user_id)))
        .execute(conn)
        .await?;
    diesel::delete(passkey::table.filter(passkey::user.eq(user_id)))
        .execute(conn)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Verifying
// ---------------------------------------------------------------------------------------------

/// Checks a second factor presented as text: an authenticator code under the failure limits, a
/// recovery code outside them. A recovery code is 50 random bits, one of ten, beyond guessing at
/// any pace the endpoints allow, and leaving it outside the limits means someone who knows the
/// password and keeps them reached with wrong authenticator codes cannot lock the owner out of
/// the codes that are their way back in.
pub async fn verify(
    state: &GlobalServerContext,
    user_id: UserId,
    factor: &SecondFactor,
) -> crate::Result<bool> {
    match factor {
        SecondFactor::Totp(code) => {
            limited(state, user_id, async || {
                let mut conn = state.connection_pool.get().await?;
                use_totp(&mut conn, user_id, code).await
            })
            .await
        }
        SecondFactor::RecoveryCode(code) => {
            let mut conn = state.connection_pool.get().await?;
            conn.transaction(|conn| {
                async move {
                    let used = use_recovery_code(conn, user_id, code).await?;
                    if used {
                        announce(state, conn, user_id).await?;
                    }
                    Ok(used)
                }
                .scope_boxed()
            })
            .await
        }
    }
}

/// Records that `user_id`'s live sign-in named `sign_in` (`login::sign_in_id`) has just proved
/// who its user is. Returns until when the session counts as recently verified, or
/// `Unauthenticated` when that sign-in has ended.
pub async fn mark_verified(
    conn: &mut AsyncPgConnection,
    user_id: UserId,
    sign_in: &str,
    config: &AuthConfig,
) -> crate::Result<DateTime<Utc>> {
    let now = Utc::now();
    let marked = diesel::update(
        refresh_token::table
            .filter(refresh_token::user.eq(user_id))
            .filter(refresh_token::expires.gt(now.naive_utc()))
            .filter(
                diesel::dsl::sql::<diesel::sql_types::Bool>(crate::login::SIGN_IN_ID_IS_SQL)
                    .bind::<diesel::sql_types::Text, _>(sign_in),
            ),
    )
    .set(refresh_token::verified_at.eq(now))
    .execute(conn)
    .await?;
    if marked == 0 {
        return Err(crate::Error::Unauthenticated);
    }
    Ok(now + reverify_window(config))
}

/// What a session presents to prove again who its user is.
pub enum Proof {
    Password(String),
    SecondFactor(SecondFactor),
}

/// Re-verifies the caller. An account with two-factor sign-in on must present a second factor
/// (or a passkey, through `app::passkey`); one without presents its password. Returns until when
/// the session counts as recently verified.
pub async fn reauthenticate(
    state: &GlobalServerContext,
    caller: &Caller,
    proof: Proof,
) -> crate::Result<DateTime<Utc>> {
    caller.ensure_person()?;
    let user_id = caller.user;
    let ok = match proof {
        Proof::SecondFactor(factor) => {
            if !caller.has_second_factor {
                return Err(crate::Error::Validation(t!("twoFactorNotEnabled")));
            }
            verify(state, user_id, &factor).await?
        }
        Proof::Password(password) => {
            if caller.has_second_factor {
                return Err(crate::Error::Validation(t!(
                    "reauthenticateWithSecondFactor"
                )));
            }
            // The connection goes back to the pool before the password work
            // (`app::login::hash_password`).
            let hash: String = {
                let mut conn = state.connection_pool.get().await?;
                user::table
                    .select(user::password_hash)
                    .filter(user::id.eq(user_id))
                    .filter(user::deleted_at.is_null())
                    .first(&mut conn)
                    .await?
            };
            // An account made through an identity provider has none until it sets one; it
            // verifies again there (`app::identity_provider::flow`).
            if hash.is_empty() {
                return Err(crate::Error::Validation(t!("reauthenticateNoPassword")));
            }
            limited(state, user_id, async || {
                crate::login::check_password(password, hash).await
            })
            .await?
        }
    };
    if !ok {
        return Err(crate::Error::VerificationFailed);
    }
    let mut conn = state.connection_pool.get().await?;
    mark_verified(&mut conn, user_id, &caller.sign_in(), &state.config.auth).await
}

/// A passkey as its owner sees it.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct PasskeySummary {
    pub id: crate::PasskeyId,
    /// The WebAuthn credential id, which the Signals API names the passkey by.
    pub credential_id: Vec<u8>,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

/// Everything the caller's security settings show.
pub struct SecurityOverview {
    /// Whether sign-in asks the account for a second factor
    /// ([`SecondFactorMethods::any_factor`]).
    pub two_factor_enabled: bool,
    pub totp: bool,
    pub passkeys: Vec<PasskeySummary>,
    pub recovery_codes_remaining: i64,
    pub required: bool,
    pub verified_until: DateTime<Utc>,
    /// Whether the account has a password; one made through an identity provider has none
    /// until it sets one.
    pub has_password: bool,
    pub identities: Vec<crate::identity_provider::identity::IdentitySummary>,
}

pub async fn overview(
    state: &GlobalServerContext,
    caller: &Caller,
) -> crate::Result<SecurityOverview> {
    let user_id = caller.user;
    let mut conn = state.connection_pool.get().await?;
    let found = methods(&mut conn, user_id).await?;
    let passkeys = crate::passkey::list(&mut conn, user_id).await?;
    let recovery_codes_remaining = recovery_code::table
        .filter(recovery_code::user.eq(user_id))
        .filter(recovery_code::used_at.is_null())
        .count()
        .get_result::<i64>(&mut conn)
        .await?;
    let has_password = user::table
        .select(user::password_hash.ne(""))
        .filter(user::id.eq(user_id))
        .first::<bool>(&mut conn)
        .await?;
    let identities = crate::identity_provider::identity::list(&mut conn, user_id).await?;
    Ok(SecurityOverview {
        two_factor_enabled: found.any_factor(),
        totp: found.totp,
        passkeys,
        recovery_codes_remaining,
        required: state.settings().require_two_factor,
        verified_until: caller.verified_until(&state.config.auth),
        has_password,
        identities,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pool on the database `DATABASE_URL` names and a user made in it for the test, which
    /// `forget` deletes with its counts; none without a database, and the test checks nothing.
    async fn test_user() -> Option<(crate::database::Pool, UserId)> {
        let url = crate::database::test_database_url()?;
        let database: crate::database::Database = url.parse().unwrap();
        let pool = database.pool(Some(40), None).unwrap();
        let user = UserId(uuid::Uuid::now_v7());
        diesel::sql_query(
            r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at)
               VALUES ($1, $2, '', now(), now())"#,
        )
        .bind::<diesel::sql_types::Uuid, _>(user.0)
        .bind::<diesel::sql_types::Text, _>(format!("attempts-{}", user.0.simple()))
        .execute(pool.get().await.unwrap().as_mut())
        .await
        .unwrap();
        Some((pool, user))
    }

    async fn forget(pool: &crate::database::Pool, user: UserId) {
        diesel::delete(user::table.find(user.0))
            .execute(pool.get().await.unwrap().as_mut())
            .await
            .unwrap();
    }

    async fn count(
        pool: &crate::database::Pool,
        user: UserId,
        kind: crate::attempt_count::Kind,
    ) -> i64 {
        crate::attempt_count::read(pool.get().await.unwrap().as_mut(), user, kind)
            .await
            .unwrap()
    }

    /// What `limited` answers for an attempt.
    fn answer(attempt: crate::Result<Attempt>) -> crate::Result<bool> {
        match attempt? {
            Attempt::Checked(right) => Ok(right),
            Attempt::Refused { .. } => Err(crate::Error::TooManyAttempts),
        }
    }

    #[tokio::test]
    async fn attempts_arriving_at_once_are_checked_no_more_than_the_limit_allows() {
        use crate::attempt_count::Kind;
        let Some((pool, user)) = test_user().await else {
            return;
        };
        let checked = std::sync::atomic::AtomicI64::new(0);
        let attempts = (0..3 * MAX_FAILURES).map(|_| async {
            answer(
                limited_in(&pool, user, async || {
                    checked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    Ok(false)
                })
                .await,
            )
        });
        let results = futures_util::future::join_all(attempts).await;
        let refused = results
            .iter()
            .filter(|r| matches!(r, Err(crate::Error::TooManyAttempts)))
            .count();
        assert_eq!(
            std::sync::atomic::AtomicI64::load(&checked, std::sync::atomic::Ordering::SeqCst),
            MAX_FAILURES
        );
        assert_eq!(refused as i64, 2 * MAX_FAILURES);
        assert_eq!(
            count(&pool, user, Kind::SignInFailures).await,
            3 * MAX_FAILURES
        );
        assert_eq!(
            count(&pool, user, Kind::SignInFailuresDaily).await,
            3 * MAX_FAILURES
        );
        #[derive(diesel::QueryableByName)]
        struct Left {
            #[diesel(sql_type = diesel::sql_types::Double)]
            seconds: f64,
        }
        let left: Vec<Left> = diesel::sql_query(
            r#"SELECT extract(epoch FROM until - now())::float8 AS seconds FROM attempt_count
               WHERE "user" = $1 ORDER BY kind"#,
        )
        .bind::<diesel::sql_types::Uuid, _>(user.0)
        .load(pool.get().await.unwrap().as_mut())
        .await
        .unwrap();
        // signInFailures, then signInFailuresDaily.
        assert!(left[0].seconds > 0.0 && left[0].seconds <= FAILURE_WINDOW_SECONDS as f64);
        assert!(
            left[1].seconds > FAILURE_WINDOW_SECONDS as f64
                && left[1].seconds <= DAILY_WINDOW_SECONDS as f64
        );
        forget(&pool, user).await;
    }

    #[tokio::test]
    async fn a_right_answer_clears_the_count_and_an_error_is_not_counted() {
        use crate::attempt_count::Kind;
        let Some((pool, user)) = test_user().await else {
            return;
        };
        let attempt = async |right: crate::Result<bool>| {
            answer(limited_in(&pool, user, async || right).await)
        };
        assert!(!attempt(Ok(false)).await.unwrap());
        assert!(attempt(Err(crate::Error::Busy)).await.is_err());
        assert_eq!(count(&pool, user, Kind::SignInFailures).await, 1);
        assert!(attempt(Ok(true)).await.unwrap());
        assert_eq!(count(&pool, user, Kind::SignInFailures).await, 0);
        // The day keeps its wrong answer, and not the right one.
        assert_eq!(count(&pool, user, Kind::SignInFailuresDaily).await, 1);
        forget(&pool, user).await;
    }

    #[tokio::test]
    async fn the_daily_limit_holds_however_the_quarter_hours_fall() {
        use crate::attempt_count::Kind;
        let Some((pool, user)) = test_user().await else {
            return;
        };
        let mut locks = 0;
        for _ in 0..DAILY_MAX_FAILURES + 5 {
            // A new quarter hour each time.
            crate::attempt_count::clear(
                pool.get().await.unwrap().as_mut(),
                user,
                Kind::SignInFailures,
            )
            .await
            .unwrap();
            match limited_in(&pool, user, async || Ok(false)).await.unwrap() {
                Attempt::Checked(right) => assert!(!right),
                Attempt::Refused { locked_now } => locks += i32::from(locked_now),
            }
        }
        assert_eq!(
            count(&pool, user, Kind::SignInFailuresDaily).await,
            DAILY_MAX_FAILURES + 5
        );
        assert_eq!(locks, 1);
        forget(&pool, user).await;
    }

    #[tokio::test]
    async fn a_window_that_has_ended_starts_again() {
        use crate::attempt_count::Kind;
        let Some((pool, user)) = test_user().await else {
            return;
        };
        for _ in 0..MAX_FAILURES + 1 {
            let _ = limited_in(&pool, user, async || Ok(false)).await.unwrap();
        }
        assert!(matches!(
            limited_in(&pool, user, async || Ok(false)).await.unwrap(),
            Attempt::Refused { .. }
        ));
        // The quarter hour ends, though the sweep has not deleted its row.
        diesel::sql_query(
            r#"UPDATE attempt_count SET until = now() - interval '1 second'
               WHERE "user" = $1 AND kind = 'signInFailures'"#,
        )
        .bind::<diesel::sql_types::Uuid, _>(user.0)
        .execute(pool.get().await.unwrap().as_mut())
        .await
        .unwrap();
        assert_eq!(count(&pool, user, Kind::SignInFailures).await, 0);
        assert!(matches!(
            limited_in(&pool, user, async || Ok(false)).await.unwrap(),
            Attempt::Checked(false)
        ));
        assert_eq!(count(&pool, user, Kind::SignInFailures).await, 1);
        forget(&pool, user).await;
    }

    /// RFC 6238 appendix B, SHA-1 rows, truncated to six digits.
    #[test]
    fn totp_matches_rfc_6238_vectors() {
        let secret = b"12345678901234567890";
        for (time, expected) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(hotp(secret, totp_step(time) as u64), expected, "at {time}");
        }
    }

    #[test]
    fn totp_allows_one_step_of_drift_and_refuses_replays() {
        let secret = b"12345678901234567890";
        let now = totp_step(1_111_111_111);
        let current = hotp(secret, now as u64);
        let previous = hotp(secret, (now - 1) as u64);
        let stale = hotp(secret, (now - 2) as u64);
        assert_eq!(match_totp(secret, &current, now, None), Some(now));
        assert_eq!(match_totp(secret, &previous, now, None), Some(now - 1));
        assert_eq!(match_totp(secret, &stale, now, None), None);
        assert_eq!(match_totp(secret, &current, now, Some(now)), None);
        assert_eq!(match_totp(secret, &current, now, Some(now - 1)), Some(now));
    }

    #[test]
    fn totp_ignores_spaces_and_refuses_malformed_codes() {
        let secret = b"12345678901234567890";
        let now = totp_step(59);
        assert_eq!(match_totp(secret, "287 082", now, None), Some(now));
        assert_eq!(match_totp(secret, "28708", now, None), None);
        assert_eq!(match_totp(secret, "28708a", now, None), None);
    }

    #[test]
    fn recovery_codes_normalize_as_crockford_base32() {
        let code = new_recovery_code();
        assert_eq!(code.len(), RECOVERY_CODE_LENGTH + 1);
        assert_eq!(
            recovery_code_digest(&code),
            recovery_code_digest(&code.to_uppercase())
        );
        assert_eq!(
            recovery_code_digest(&code),
            recovery_code_digest(&code.replace('-', " "))
        );
        assert_eq!(normalize_recovery_code("Il0O-abc"), "1100abc");
    }

    #[test]
    fn otpauth_uri_names_the_issuer_and_account() {
        let uri = otpauth_uri(b"12345678901234567890", "Aspen", "kate");
        assert!(uri.starts_with("otpauth://totp/Aspen:kate?"), "{uri}");
        assert!(
            uri.contains("secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"),
            "{uri}"
        );
        assert!(uri.contains("issuer=Aspen"), "{uri}");
    }

    #[test]
    fn otpauth_label_is_one_segment_split_at_its_first_colon() {
        let label = |issuer, account| {
            let uri = url::Url::parse(&otpauth_uri(b"secret", issuer, account)).unwrap();
            let issuer_parameter = uri
                .query_pairs()
                .find(|(name, _)| name == "issuer")
                .map(|(_, value)| value.into_owned());
            assert_eq!(issuer_parameter.as_deref(), Some(issuer));
            let mut segments = uri.path_segments().unwrap();
            let label = segments.next().unwrap().to_owned();
            assert_eq!(segments.next(), None, "{uri}");
            label
        };
        assert_eq!(
            label("A/B Chat?#%", "ka/te"),
            "A%2FB%20Chat%3F%23%25:ka%2Fte"
        );
        assert_eq!(label("Aspen", "a:b"), "Aspen:a:b");
        assert_eq!(label("Aspen: Dev", "kate"), "kate");
    }
}
