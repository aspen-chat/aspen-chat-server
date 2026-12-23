//! Signing in abroad. A user's home deployment signs a short-lived assertion naming them, how
//! they signed in, and their profile, for one other deployment ([`issue`]); that deployment
//! verifies it against the home's pinned key and signs them in as a foreign user, a local row
//! naming their home ([`sign_in`]).
//!
//! The home checks its emigration gate before signing, and the host its immigration gate
//! before contacting or believing anything. A host that requires two factors admits only
//! sign-ins that proved more than a password at home. Each assertion is used once. The profile
//! is the home's: it is written from each assertion, read-only here, and the avatar is copied
//! into this deployment's storage, fetched from the home itself ([`HOME_ICON_PATH`]).

use crate::context::GlobalServerContext;
use crate::federation::keys::signing_key;
use crate::federation::received::{Received, Senders, Statement, invalid, receive, refused};
use crate::federation::{Direction, Domain, Subject, admits, lists_of, own_domain};
use crate::login::{Session, SignInMethod, issue_session};
use crate::t;
use crate::two_factor::Caller;
use crate::user::UserPg;
use crate::{CommunityId, EventScope, IconId, UserId, publish_event};
use aspen_schema::{icon, user, user_foreign_deployment};
use aspen_wire::message_enum::request::UserUpdateRequest;
use aspen_wire::message_enum::server_event::{ServerEvent, UserEvent};
use chrono::{DateTime, Duration, Utc};
use diesel::prelude::*;
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use futures_util::StreamExt as _;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// The `typ` of an assertion.
const ASSERTION_TYPE: &str = "aspen-assertion+jwt";
/// How long an assertion this deployment signs lasts: long enough to hand to the other
/// deployment, and short enough that one intercepted is soon useless.
const ASSERTION_LIFETIME: Duration = Duration::minutes(2);
/// Where a home serves its users' avatars to the deployments they sign in to, under the API.
pub const HOME_ICON_PATH: &str = "/federation/icons";
/// The largest avatar copied from a home.
const MAX_AVATAR_BYTES: u64 = crate::icon::MAX_BYTES;

/// What a home says of one of its users to one other deployment.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Assertion {
    /// The home.
    iss: Domain,
    /// The one deployment it is for.
    aud: Domain,
    /// The user's id at home.
    sub: Uuid,
    /// When it was signed, in seconds since the Unix epoch.
    iat: i64,
    /// When it stops being taken, in seconds since the Unix epoch: two minutes after `iat`.
    // `ASSERTION_LIFETIME`.
    exp: i64,
    /// Its id, which the host remembers until it expires so it is used once.
    jti: Uuid,
    /// How the user signed in at home.
    method: AssertedMethod,
    /// The user's profile as their home keeps it, which the host copies.
    profile: Profile,
}

/// How a user signed in at home, as an assertion says. An identity provider's sign-in is said by
/// its strength, as a password or a second factor, so the protocol names no provider, and a host
/// never takes from another deployment a sign-in only its own providers make: an assertion
/// naming any other method does not parse, and is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AssertedMethod {
    Password,
    SecondFactor,
    Passkey,
    Token,
}

impl From<SignInMethod> for AssertedMethod {
    fn from(method: SignInMethod) -> Self {
        match method {
            SignInMethod::Password | SignInMethod::IdentityProvider => Self::Password,
            SignInMethod::SecondFactor | SignInMethod::IdentityProviderTwoFactor => {
                Self::SecondFactor
            }
            SignInMethod::Passkey => Self::Passkey,
            SignInMethod::Token => Self::Token,
        }
    }
}

impl From<AssertedMethod> for SignInMethod {
    fn from(method: AssertedMethod) -> Self {
        match method {
            AssertedMethod::Password => Self::Password,
            AssertedMethod::SecondFactor => Self::SecondFactor,
            AssertedMethod::Passkey => Self::Passkey,
            AssertedMethod::Token => Self::Token,
        }
    }
}

impl Statement for Assertion {
    const TYPE: &'static str = ASSERTION_TYPE;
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

/// A user's profile as their home keeps it.
#[aspen_wire::sent]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    /// Their username at home.
    name: String,
    /// Their display name; `null` for none.
    display_name: Option<String>,
    /// Their pronouns; `null` for none.
    pronouns: Option<String>,
    /// What they say of themself; `null` for nothing.
    bio: Option<String>,
    /// The home's id of their avatar, served by the home at `/api/v1/federation/icons/{icon}`;
    /// `null` for none.
    // The path is [`HOME_ICON_PATH`].
    icon: Option<Uuid>,
    /// Whether they are a bot.
    bot: bool,
    /// The email address they show on their profile; `null` when they show none, and absent
    /// from a deployment that predates it.
    #[serde(default)]
    public_email: Option<String>,
}

/// An assertion this deployment signed, for its user to hand to `audience`.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Issued {
    /// The signed assertion, a JWT, to hand to `audience`.
    pub assertion: String,
    /// The deployment it is for.
    #[schema(value_type = String)]
    pub audience: Domain,
    /// When `audience` stops taking it.
    pub expires_at: DateTime<Utc>,
}

/// What signing an assertion records of the deployment it is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recording {
    /// The user chose to sign in there: it is listed as one they use, the first time told to
    /// their other devices (`foreignDeploymentsChanged`).
    Add,
    /// A device signs in there because the user uses it (following their other devices, at
    /// start, or for a session that ended): only while it is listed, which a leave ends, so
    /// nothing signed after the leave lists it again (`onlyWhileUsed`).
    OnlyWhileUsed,
}

/// What [`record_use`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recorded {
    Added,
    Refreshed,
}

/// Records that `user` uses `domain`, as `recording` says, in one statement, so a leave
/// (`forget_foreign_deployment`) runs wholly before or after it. Refused (`DeploymentLeft`) for
/// [`Recording::OnlyWhileUsed`] when it is not listed.
async fn record_use(
    conn: &mut AsyncPgConnection,
    user: UserId,
    domain: &Domain,
    recording: Recording,
) -> crate::Result<Recorded> {
    // Signed in there again, they are no longer refused there, so a later refusal tells it
    // again (`notices::queue_refused`).
    let used = (
        user_foreign_deployment::last_used_at.eq(diesel::dsl::now),
        user_foreign_deployment::refused_at.eq(None::<DateTime<Utc>>),
    );
    match recording {
        Recording::Add => {
            // A row it made has no deleting transaction (`xmax`) yet; one it updated has.
            let added: bool = diesel::insert_into(user_foreign_deployment::table)
                .values((
                    user_foreign_deployment::user.eq(user),
                    user_foreign_deployment::domain.eq(domain.as_str()),
                ))
                .on_conflict((
                    user_foreign_deployment::user,
                    user_foreign_deployment::domain,
                ))
                .do_update()
                .set(used)
                .returning(diesel::dsl::sql::<diesel::sql_types::Bool>("xmax = 0"))
                .get_result(conn)
                .await?;
            Ok(if added {
                Recorded::Added
            } else {
                Recorded::Refreshed
            })
        }
        Recording::OnlyWhileUsed => {
            let refreshed = diesel::update(
                user_foreign_deployment::table
                    .filter(user_foreign_deployment::user.eq(user))
                    .filter(user_foreign_deployment::domain.eq(domain.as_str())),
            )
            .set(used)
            .execute(conn)
            .await?;
            if refreshed == 0 {
                return Err(crate::Error::DeploymentLeft(t!(
                    "federationDeploymentLeft",
                    domain = domain.as_str()
                )));
            }
            Ok(Recorded::Refreshed)
        }
    }
}

/// Signs an assertion for `caller`, who is `user`, to sign in at `audience`, and records that
/// they use it as `recording` says.
pub async fn issue(
    state: &GlobalServerContext,
    caller: &Caller,
    user: &UserPg,
    audience: &Domain,
    recording: Recording,
) -> crate::Result<Issued> {
    let config = &state.config.federation;
    let home = own_domain(config).ok_or(crate::Error::FederationRefused(t!("federationOff")))?;
    if user.foreign() {
        return Err(crate::Error::FederationRefused(t!("federationNotYourHome")));
    }
    if *audience == home {
        return Err(crate::Error::Validation(t!("federationOwnDomain")));
    }
    let mut conn = state.connection_pool.get().await?;
    let lists = lists_of(&mut conn, std::slice::from_ref(audience))
        .await?
        .remove(audience)
        .unwrap_or_default();
    let subject = if user.bot {
        Subject::Bots
    } else {
        Subject::Users
    };
    if !admits(
        &state.settings().federation,
        subject,
        Direction::Emigration,
        &lists,
    ) {
        return Err(crate::Error::FederationRefused(t!(
            "federationEmigrationClosed",
            domain = audience.as_str()
        )));
    }
    let key = signing_key(&mut conn)
        .await?
        .ok_or(crate::Error::FederationRefused(t!("federationOff")))?;
    let now = Utc::now();
    let expires_at = now + ASSERTION_LIFETIME;
    let assertion = key.sign(
        ASSERTION_TYPE,
        &Assertion {
            iss: home,
            aud: audience.clone(),
            sub: user.id.0,
            iat: now.timestamp(),
            exp: expires_at.timestamp(),
            jti: Uuid::new_v4(),
            method: caller.method.into(),
            profile: Profile {
                name: user.name.clone(),
                display_name: user.display_name.clone(),
                pronouns: user.pronouns.clone(),
                bio: user.bio.clone(),
                icon: user.icon.as_ref().map(|icon| icon.id().0),
                bot: user.bot,
                public_email: user.public_email.clone(),
            },
        },
    )?;
    conn.transaction(|conn| {
        async move {
            if record_use(conn.as_mut(), user.id, audience, recording).await? == Recorded::Added {
                publish_event(
                    state,
                    conn.as_mut(),
                    EventScope::User(user.id),
                    &ServerEvent::ForeignDeploymentsChanged {
                        domain: audience.to_string(),
                        used: true,
                    },
                )
                .await?;
            }
            Ok::<_, crate::Error>(())
        }
        .scope_boxed()
    })
    .await?;
    Ok(Issued {
        assertion,
        audience: audience.clone(),
        expires_at,
    })
}

/// Another deployment this deployment's user has signed in to.
#[derive(Debug, Serialize, ToSchema, Queryable)]
#[serde(rename_all = "camelCase")]
pub struct ForeignDeployment {
    /// Its domain.
    pub domain: String,
    /// When the user first signed in there.
    pub first_used_at: DateTime<Utc>,
    /// When the user last signed in there.
    pub last_used_at: DateTime<Utc>,
}

/// The other deployments `user` has signed in to, the most recently used first.
pub async fn foreign_deployments(
    state: &GlobalServerContext,
    user_id: UserId,
) -> crate::Result<Vec<ForeignDeployment>> {
    Ok(user_foreign_deployment::table
        .select((
            user_foreign_deployment::domain,
            user_foreign_deployment::first_used_at,
            user_foreign_deployment::last_used_at,
        ))
        .filter(user_foreign_deployment::user.eq(user_id))
        .order(user_foreign_deployment::last_used_at.desc())
        .load(&mut state.connection_pool.get().await?)
        .await?)
}

/// Forgets that `user_id` uses `domain`, telling their other devices
/// (`foreignDeploymentsChanged`) so they sign out there, and `domain` that they are refused
/// there (`notices::queue_left`), so their sessions there end too. Their account there is
/// untouched. Forgetting one they never used is not an error, and tells nobody.
pub async fn forget_foreign_deployment(
    state: &GlobalServerContext,
    user_id: UserId,
    domain: &Domain,
) -> crate::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let gone: Option<Option<DateTime<Utc>>> = diesel::delete(
                user_foreign_deployment::table
                    .filter(user_foreign_deployment::user.eq(user_id))
                    .filter(user_foreign_deployment::domain.eq(domain.as_str())),
            )
            .returning(user_foreign_deployment::refused_at)
            .get_result(conn.as_mut())
            .await
            .optional()?;
            if let Some(told_at) = gone {
                crate::federation::notices::queue_left(conn.as_mut(), user_id, domain, told_at)
                    .await?;
                publish_event(
                    state,
                    conn.as_mut(),
                    EventScope::User(user_id),
                    &ServerEvent::ForeignDeploymentsChanged {
                        domain: domain.to_string(),
                        used: false,
                    },
                )
                .await?;
            }
            Ok(())
        }
        .scope_boxed()
    })
    .await
}

/// Signs in the foreign user `token` asserts, making their local row the first time.
/// `invite_code` is a registration invite, which a first arrival needs when
/// `immigration_invite_required` says so.
pub async fn sign_in(
    state: &GlobalServerContext,
    token: &str,
    invite_code: Option<&str>,
) -> crate::Result<Session> {
    let settings = state.settings();
    let policy = &settings.federation;
    let Received {
        claims,
        from: home,
        lists,
        ..
    } = receive::<Assertion>(state, token, Senders::Admitted(&[Direction::Immigration])).await?;
    let subject = if claims.profile.bot {
        Subject::Bots
    } else {
        Subject::Users
    };
    if !admits(policy, subject, Direction::Immigration, &lists) {
        return Err(refused(&home, Direction::Immigration));
    }
    // A bot has no second factor anywhere; a person must have proved more than a password.
    let proved = if claims.profile.bot {
        claims.method == AssertedMethod::Token
    } else {
        claims.method != AssertedMethod::Token
    };
    if !proved {
        return Err(invalid(
            Some(&home),
            t!("statementInconsistent", domain = home.as_str()),
        ));
    }
    if settings.require_two_factor
        && !claims.profile.bot
        && !SignInMethod::from(claims.method).strong()
    {
        return Err(crate::Error::StrongerSignInRequired);
    }
    check_profile(&claims.profile).map_err(|error| profile_refused(&home, error))?;
    let rules = policy.rules(subject);
    let mut conn = state.connection_pool.get().await?;
    let (user, previous_icon, joined) = arrive(
        state,
        &mut conn,
        &home,
        &claims,
        rules.immigration_invite_required,
        invite_code,
    )
    .await?;
    if let Some(community) = joined {
        crate::large_community::after_join(state, community).await;
    }
    let session = issue_session(state, &mut conn, user, claims.method.into(), true).await?;
    if claims.profile.icon != previous_icon {
        let state = state.clone();
        let icon = claims.profile.icon;
        tokio::spawn(async move {
            if let Err(error) = copy_avatar(&state, user, &home, icon).await {
                tracing::warn!(%home, %error, "could not copy a foreign user's avatar");
            }
        });
    }
    Ok(session)
}

/// Counts a first arrival from `home` toward today's (UTC) share of
/// `[federation] max_arrivals_per_home_per_day`, refusing it once that is spent. The count is
/// kept in Valkey, shared by every server, for two days; an arrival refused later still counts,
/// which errs toward fewer.
async fn count_arrival(state: &GlobalServerContext, home: &Domain) -> crate::Result<()> {
    let max = state.config.federation.max_arrivals_per_home_per_day;
    let key = format!(
        "federation:arrivals:{home}:{}",
        Utc::now().format("%Y-%m-%d")
    );
    let arrived: u64 = state.ephemeral.incr(&key).await?;
    state.ephemeral.expire(&key, ARRIVALS_KEPT_SECONDS).await?;
    if arrived > max {
        tracing::warn!(%home, max, "refused a first arrival over the day's limit for its home");
        return Err(crate::Error::FederationRefused(t!(
            "federationArrivalsLimit",
            domain = home.as_str(),
            max = max
        )));
    }
    Ok(())
}

/// How long a day's count of first arrivals is kept: past the end of the day it counts, in any
/// time zone.
const ARRIVALS_KEPT_SECONDS: i64 = 2 * 24 * 60 * 60;

/// The refusal of a profile `home` sent that does not fit here, saying what is wrong with it.
fn profile_refused(home: &Domain, error: crate::Error) -> crate::Error {
    let detail = match error {
        crate::Error::Validation(reason) => reason,
        other => other.to_string().into(),
    };
    invalid(
        Some(home),
        t!("statementProfile", domain = home.as_str(), detail = detail),
    )
}

/// The same checks a profile edited here passes, but for its name, which [`arrive`] checks: a
/// first arrival's must be one a new account here could take, and a later name that could not
/// leaves the name held here as it is.
fn check_profile(profile: &Profile) -> crate::Result<()> {
    crate::user::validate_profile(&UserUpdateRequest {
        display_name: Some(profile.display_name.clone()),
        pronouns: Some(profile.pronouns.clone()),
        bio: Some(profile.bio.clone()),
        ..UserUpdateRequest::default()
    })?;
    if let Some(address) = &profile.public_email {
        crate::email::parse_address(address)?;
    }
    Ok(())
}

/// The foreign user `claims` names, made on their first arrival and otherwise brought up to
/// date with their profile, the home avatar their local one copies, and the community a first
/// arrival with a dual invite joined.
async fn arrive(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    home: &Domain,
    claims: &Assertion,
    invite_required: bool,
    invite_code: Option<&str>,
) -> crate::Result<(UserId, Option<Uuid>, Option<CommunityId>)> {
    let invite_code = invite_code.map(str::trim).filter(|code| !code.is_empty());
    conn.transaction(|conn| {
        async move {
            // Two first sign-ins of one user at once make one row: the second waits here and
            // then finds it.
            diesel::sql_query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                .bind::<diesel::sql_types::Text, _>(format!(
                    "federation:user:{home}:{}",
                    claims.sub
                ))
                .execute(conn)
                .await?;
            let existing: Option<UserPg> = user::table
                .select(UserPg::as_select())
                .filter(user::home_domain.eq(home))
                .filter(user::home_id.eq(claims.sub))
                .for_update()
                .first(conn)
                .await
                .optional()?;
            let profile = &claims.profile;
            let Some(existing) = existing else {
                // A name no account made here could take, such as one that looks like the
                // system account's, makes no account here either.
                crate::user::validate_new_username(&profile.name)
                    .map_err(|error| profile_refused(home, error))?;
                if invite_required && invite_code.is_none() {
                    return Err(crate::Error::RegistrationInviteRequired);
                }
                count_arrival(state, home).await?;
                // As at registration, an invite that works is recorded, and where invites are
                // optional one that does not is ignored.
                let (registered_with, community_invite) = match invite_code {
                    Some(code) => match crate::registration_invite::redeem(conn, code).await {
                        Ok(community_invite) => (Some(code.to_string()), community_invite),
                        Err(crate::Error::RegistrationInviteInvalid) if !invite_required => {
                            (None, None)
                        }
                        Err(e) => return Err(e),
                    },
                    None => (None, None),
                };
                let id = UserId::new();
                let now = Utc::now();
                diesel::insert_into(user::table)
                    .values(UserPg {
                        id,
                        name: profile.name.clone(),
                        icon: None,
                        // No password verifies against an empty hash, and sign-in by password
                        // looks only at this deployment's own users.
                        password_hash: String::new(),
                        created_at: now,
                        last_seen_at: now,
                        deleted_at: None,
                        display_name: profile.display_name.clone(),
                        pronouns: profile.pronouns.clone(),
                        bio: profile.bio.clone(),
                        status_text: None,
                        status_emoji: None,
                        bot: profile.bot,
                        system: false,
                        bot_owner: None,
                        bot_public: false,
                        name_hue: None,
                        home_domain: Some(home.clone()),
                        home_id: Some(claims.sub),
                        home_icon: None,
                        plugin: None,
                        public_email: profile.public_email.clone(),
                    })
                    .execute(conn)
                    .await?;
                diesel::update(user::table.find(id))
                    .set((
                        user::registered_with.eq(registered_with),
                        user::home_confirmed_at.eq(diesel::dsl::now),
                    ))
                    .execute(conn)
                    .await?;
                let joined = match community_invite {
                    Some(community_invite) => {
                        crate::registration_invite::join_invited(state, conn, id, &community_invite)
                            .await?
                    }
                    None => None,
                };
                tracing::info!(%home, user = %id.0, "a foreign user arrived");
                return Ok((id, None, joined));
            };
            if existing.deleted_at.is_some() {
                return Err(crate::Error::FederationRefused(t!(
                    "federationAccountClosed"
                )));
            }
            // The gate checked was the one for the kind of account the assertion claims, and
            // an account is a bot or a person for good.
            if existing.bot != profile.bot {
                return Err(invalid(
                    Some(home),
                    t!("statementInconsistent", domain = home.as_str()),
                ));
            }
            let banned: bool = user::table
                .select(crate::user_ban::banned())
                .find(existing.id)
                .first(conn)
                .await?;
            if banned {
                return Err(crate::Error::FederationRefused(t!("federationBanned")));
            }
            diesel::update(user::table.find(existing.id))
                .set(user::home_confirmed_at.eq(diesel::dsl::now))
                .execute(conn)
                .await?;
            // A name the home changed to that no account made here could take is not taken:
            // the one held here stays, and the rest of the profile is still brought up to date.
            let name = match crate::user::validate_new_username(&profile.name) {
                Ok(()) => &profile.name,
                Err(error) => {
                    if profile.name != existing.name {
                        tracing::info!(%home, user = %existing.id.0, %error, "kept a foreign user's name, since the one their home gave breaks this deployment's rule");
                    }
                    &existing.name
                }
            };
            let changed =
                |now: &Option<String>, then: &Option<String>| (now != then).then(|| now.clone());
            let event = UserEvent::Update {
                id: existing.id,
                name: (*name != existing.name).then(|| name.clone()),
                icon: None,
                display_name: changed(&profile.display_name, &existing.display_name),
                pronouns: changed(&profile.pronouns, &existing.pronouns),
                bio: changed(&profile.bio, &existing.bio),
                status: None,
                bot_owner: None,
                bot_public: None,
                name_hue: None,
                public_email: (profile.public_email != existing.public_email)
                    .then(|| profile.public_email.clone()),
            };
            if let UserEvent::Update {
                name: None,
                display_name: None,
                pronouns: None,
                bio: None,
                public_email: None,
                ..
            } = event
            {
                return Ok((existing.id, existing.home_icon, None));
            }
            diesel::update(user::table.find(existing.id))
                .set((
                    user::name.eq(name),
                    user::display_name.eq(&profile.display_name),
                    user::pronouns.eq(&profile.pronouns),
                    user::bio.eq(&profile.bio),
                    user::public_email.eq(&profile.public_email),
                ))
                .execute(conn)
                .await?;
            publish_event(
                state,
                conn,
                EventScope::UserEverywhere(existing.id),
                &ServerEvent::User(event),
            )
            .await?;
            Ok((existing.id, existing.home_icon, None))
        }
        .scope_boxed()
    })
    .await
}

/// Makes `user`'s avatar a copy of `home`'s icon `home_icon`, stored as every icon is
/// (`icon::as_stored`), or takes it away with `None`. The copy it replaces is deleted once
/// nothing uses it, so a home that changes its user's avatar at every sign-in leaves one copy
/// here, not one for each.
async fn copy_avatar(
    state: &GlobalServerContext,
    user_id: UserId,
    home: &Domain,
    home_icon: Option<Uuid>,
) -> crate::Result<()> {
    // Another sign-in may have copied it since this one read the user.
    let copied_already: Option<Uuid> = user::table
        .select(user::home_icon)
        .find(user_id)
        .first(state.connection_pool.get().await?.as_mut())
        .await?;
    if copied_already == home_icon {
        return Ok(());
    }
    let copied = match home_icon {
        Some(home_icon) => Some(fetch_avatar(state, home, home_icon).await?),
        None => None,
    };
    // A picture of more pixels than an icon may have, or none its header gives, is not copied:
    // the user goes without an avatar here until their home gives them another.
    let copied = copied
        .filter(|(bytes, _)| crate::icon::size_within(bytes, crate::icon::MAX_PIXELS).is_some());
    let local = match copied {
        Some((bytes, mime_type)) => {
            let id = IconId::new();
            let key = crate::icon::storage_key(id);
            let crate::icon::Stored {
                bytes,
                mime_type,
                fitted: _,
            } = crate::icon::as_stored(bytes, mime_type).await;
            state.media_store.put_bytes(&key, bytes, &mime_type).await?;
            Some(crate::icon::Icon {
                id,
                mime_type,
                timestamp: Utc::now(),
                storage_key: key,
                ready_at: Some(Utc::now()),
            })
        }
        None => None,
    };
    let mut conn = state.connection_pool.get().await?;
    let replaced = conn
        .transaction(|conn| {
            let local = &local;
            async move {
                let replaced: Option<IconId> = user::table
                    .select(user::icon)
                    .find(user_id)
                    .for_update()
                    .first(conn)
                    .await?;
                if let Some(local) = local {
                    diesel::insert_into(icon::table)
                        .values(local)
                        .execute(conn)
                        .await?;
                }
                let icon_id = local.as_ref().map(|local| local.id);
                diesel::update(user::table.find(user_id))
                    .set((user::icon.eq(icon_id), user::home_icon.eq(home_icon)))
                    .execute(conn)
                    .await?;
                publish_event(
                    state,
                    conn,
                    EventScope::UserEverywhere(user_id),
                    &ServerEvent::User(UserEvent::Update {
                        id: user_id,
                        name: None,
                        icon: Some(icon_id),
                        display_name: None,
                        pronouns: None,
                        bio: None,
                        status: None,
                        bot_owner: None,
                        bot_public: None,
                        name_hue: None,
                        public_email: None,
                    }),
                )
                .await?;
                Ok::<_, crate::Error>(replaced)
            }
            .scope_boxed()
        })
        .await;
    drop(conn);
    let replaced = match replaced {
        Ok(replaced) => replaced,
        Err(error) => {
            // The copy stored for a change that did not happen is nobody's.
            if let Some(local) = &local
                && let Err(e) = state.media_store.delete_upload(&local.storage_key).await
            {
                tracing::warn!(key = local.storage_key, error = %e, "could not delete an avatar copy no one uses");
            }
            return Err(error);
        }
    };
    // A report or a warning may keep the replaced copy as part of the profile it records.
    if let Some(replaced) = replaced
        && Some(replaced) != local.as_ref().map(|local| local.id)
        && let Err(error) = crate::icon::delete_if_unused(state, replaced).await
    {
        tracing::warn!(icon = %replaced.0, %error, "could not delete a replaced avatar copy");
    }
    Ok(())
}

/// The avatar `icon` of one of this deployment's own users, with its type, for a deployment
/// they sign in to: nothing else is served this way, and only a picture of one of
/// [`app::icon::IMAGE_TYPES`].
pub async fn home_avatar(
    state: &GlobalServerContext,
    icon: IconId,
) -> crate::Result<(Vec<u8>, String)> {
    let mut conn = state.connection_pool.get().await?;
    let row: crate::icon::Icon = icon::table
        .select(crate::icon::Icon::as_select())
        .filter(icon::id.eq(icon))
        .filter(icon::ready_at.is_not_null())
        .filter(icon::icon_mime_type.eq_any(crate::icon::IMAGE_TYPES))
        .filter(diesel::dsl::exists(
            user::table.filter(
                user::icon
                    .eq(icon)
                    .and(user::home_domain.is_null())
                    .and(user::deleted_at.is_null()),
            ),
        ))
        .first(&mut conn)
        .await?;
    drop(conn);
    let bytes = state
        .media_store
        .get_bytes(&row.storage_key, crate::icon::MAX_BYTES)
        .await?
        .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))?;
    Ok((bytes, row.mime_type))
}

/// An avatar's bytes and type, as its home serves them; only a picture of one of
/// [`app::icon::IMAGE_TYPES`] is taken.
async fn fetch_avatar(
    state: &GlobalServerContext,
    home: &Domain,
    icon: Uuid,
) -> crate::Result<(Vec<u8>, String)> {
    let unreachable =
        || crate::Error::DeploymentUnreachable(t!("federationNoAnswer", domain = home.as_str()));
    let response = state
        .federation_client
        .get(format!(
            "https://{home}{}{HOME_ICON_PATH}/{icon}",
            aspen_wire::API_PREFIX
        ))
        .send()
        .await
        .map_err(|error| super::fetch::failure(home, &error))?;
    let mime_type = crate::attachment::essence(
        response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default(),
    );
    if !response.status().is_success() || !crate::icon::IMAGE_TYPES.contains(&mime_type.as_str()) {
        return Err(unreachable());
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| unreachable())?;
        if (bytes.len() + chunk.len()) as u64 > MAX_AVATAR_BYTES {
            return Err(unreachable());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((bytes, mime_type))
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel_async::SimpleAsyncConnection;

    /// Each listing of `user`'s, as (domain, whether a refusal was told there).
    async fn listed(conn: &mut AsyncPgConnection, user: Uuid) -> Vec<(String, bool)> {
        user_foreign_deployment::table
            .filter(user_foreign_deployment::user.eq(UserId(user)))
            .select((
                user_foreign_deployment::domain,
                user_foreign_deployment::refused_at.is_not_null(),
            ))
            .order(user_foreign_deployment::domain)
            .load(conn)
            .await
            .unwrap()
    }

    /// Runs against the database `DATABASE_URL` names, inside a transaction that is never
    /// committed; without one it checks nothing.
    #[tokio::test]
    async fn only_while_used_refreshes_a_listing_and_never_makes_one() {
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let person = Uuid::new_v4();
        conn.batch_execute(&format!(
            r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at)
                 VALUES ('{person}', 'while-used-person', '', now(), now());
               INSERT INTO user_foreign_deployment ("user", domain, refused_at)
                 VALUES ('{person}', 'refused.while-used.test', now());"#
        ))
        .await
        .unwrap();
        let (user, left, refused) = (
            UserId(person),
            Domain::parse("left.while-used.test").unwrap(),
            Domain::parse("refused.while-used.test").unwrap(),
        );

        // One not listed, as one left is: refused, and not listed by asking.
        let asked = record_use(&mut conn, user, &left, Recording::OnlyWhileUsed).await;
        assert!(
            matches!(asked, Err(crate::Error::DeploymentLeft(_))),
            "{asked:?}"
        );
        assert_eq!(
            listed(&mut conn, person).await,
            [("refused.while-used.test".to_owned(), true)]
        );

        // One listed is refreshed, its refusal forgotten as a sign-in there does.
        assert_eq!(
            record_use(&mut conn, user, &refused, Recording::OnlyWhileUsed)
                .await
                .unwrap(),
            Recorded::Refreshed
        );
        assert_eq!(
            listed(&mut conn, person).await,
            [("refused.while-used.test".to_owned(), false)]
        );

        // The user's own choice lists it, the first time only.
        assert_eq!(
            record_use(&mut conn, user, &left, Recording::Add)
                .await
                .unwrap(),
            Recorded::Added
        );
        assert_eq!(
            record_use(&mut conn, user, &left, Recording::Add)
                .await
                .unwrap(),
            Recorded::Refreshed
        );
        assert_eq!(
            listed(&mut conn, person).await,
            [
                ("left.while-used.test".to_owned(), false),
                ("refused.while-used.test".to_owned(), false),
            ]
        );
        // And once listed, asking only while used refreshes it.
        assert_eq!(
            record_use(&mut conn, user, &left, Recording::OnlyWhileUsed)
                .await
                .unwrap(),
            Recorded::Refreshed
        );
    }
}
