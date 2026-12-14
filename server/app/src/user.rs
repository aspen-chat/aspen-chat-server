use crate::context::GlobalServerContext;
use crate::icon::Icon;
use crate::login::hash_password;
use crate::react::validate_emoji;
use crate::registration_invite;
use crate::t;
use crate::{IconId, Loadable, MaybeLoaded, UserId, publish_event};
use aspen_schema::{self as schema, bot_token, refresh_token, session, user};
use aspen_wire::message_enum;
use aspen_wire::message_enum::request::{UserCreateRequest, UserUpdateRequest};
use aspen_wire::message_enum::server_event::UserEvent;
use aspen_wire::user::UserOnlineStatus;
use chrono::Utc;
use diesel::prelude::*;
use diesel::{BoolExpressionMethods, ExpressionMethods, Queryable, Selectable};
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};

#[derive(Debug, Clone, Queryable, QueryableByName, Selectable, Insertable)]
#[diesel(table_name = user)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct UserPg {
    pub id: UserId,
    pub name: String,
    pub icon: Option<MaybeLoaded<Icon>>,
    pub password_hash: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub last_seen_at: chrono::DateTime<chrono::Utc>,
    pub deleted_at: Option<chrono::DateTime<chrono::Utc>>,
    pub display_name: Option<String>,
    pub pronouns: Option<String>,
    pub bio: Option<String>,
    pub status_text: Option<String>,
    pub status_emoji: Option<String>,
    /// Whether this is a bot, which signs in only with a token (`app::bot`).
    pub bot: bool,
    /// Whether this is the deployment's own account (`app::system_account`).
    pub system: bool,
    /// Who made the bot and manages it; `None` for a person, or a bot whose maker is gone.
    pub bot_owner: Option<UserId>,
    /// Whether anyone allowed to add bots to a community may add this one.
    pub bot_public: bool,
    /// For a foreign user, their home deployment and their id there; `None` for this
    /// deployment's own users (`app::federation::abroad`).
    pub home_domain: Option<crate::federation::Domain>,
    pub home_id: Option<uuid::Uuid>,
    /// For a foreign user, the home's id of the avatar `icon` is this deployment's copy of.
    pub home_icon: Option<uuid::Uuid>,
    /// The hue of the highest deployment role they hold that has one (`app::deployment_role`).
    pub name_hue: Option<i16>,
    /// For a plugin's principal, the plugin's id (`app::plugin::principal`).
    pub plugin: Option<String>,
    /// The email address the profile shows (`app::email::set_public_email`).
    pub public_email: Option<String>,
}

impl UserPg {
    /// Whether this is a user of another deployment.
    pub fn foreign(&self) -> bool {
        self.home_domain.is_some()
    }
}

#[derive(Debug, Clone)]
pub struct User {
    pub user_pg: UserPg,
    pub online_status: UserOnlineStatus,
}

#[derive(Debug, Clone, AsChangeset)]
#[diesel(table_name = user)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct UserChangeset {
    pub name: Option<String>,
    pub icon: Option<Option<IconId>>,
    pub password_hash: Option<String>,
    pub display_name: Option<Option<String>>,
    pub pronouns: Option<Option<String>>,
    pub bio: Option<Option<String>>,
    pub status_text: Option<Option<String>>,
    pub status_emoji: Option<Option<String>>,
}

impl UserChangeset {
    /// Whether it changes nothing, which Diesel cannot write as an update: a patch that is empty,
    /// or names only fields this server does not know, which it ignores.
    pub fn is_empty(&self) -> bool {
        let Self {
            name,
            icon,
            password_hash,
            display_name,
            pronouns,
            bio,
            status_text,
            status_emoji,
        } = self;
        name.is_none()
            && icon.is_none()
            && password_hash.is_none()
            && display_name.is_none()
            && pronouns.is_none()
            && bio.is_none()
            && status_text.is_none()
            && status_emoji.is_none()
    }
}

/// Loads the user with their presence answered as `offline`: who may learn it depends on who
/// asks (`app::user_status::statuses_for`), which loading by id does not know. `read_user`
/// gives it as the caller may see it.
impl Loadable for User {
    type Id = UserId;

    async fn load_from_db(state: &GlobalServerContext, id: Self::Id) -> crate::Result<Self> {
        let user_pg = user::table
            .select(UserPg::as_select())
            .filter(user::dsl::id.eq(id).and(user::dsl::deleted_at.is_null()))
            .first(&mut state.connection_pool.get().await?)
            .await?;
        Ok(User {
            user_pg,
            online_status: UserOnlineStatus::Offline,
        })
    }

    fn id(&self) -> &Self::Id {
        &self.user_pg.id
    }
}

/// Longest username accepted at registration.
pub const USERNAME_MAX_LENGTH: usize = aspen_wire::limits::LIMITS.username_chars as usize;
/// Profile bounds. A display name is shown wherever the username would be, so it shares the
/// username's limit; a status is one line; a bio is a short paragraph.
pub const DISPLAY_NAME_MAX_CHARS: usize = aspen_wire::limits::LIMITS.display_name_chars as usize;
pub const PRONOUNS_MAX_CHARS: usize = aspen_wire::limits::LIMITS.pronouns_chars as usize;
pub const BIO_MAX_CHARS: usize = aspen_wire::limits::LIMITS.bio_chars as usize;
pub const STATUS_MAX_CHARS: usize = aspen_wire::limits::LIMITS.status_chars as usize;

/// Checks a profile field that must be non-blank and short enough when set; `None` clears it.
fn validate_profile_text(
    value: Option<&str>,
    max: usize,
    error: &'static str,
) -> Result<(), crate::Error> {
    if let Some(text) = value
        && (text.trim().is_empty() || text.chars().count() > max)
    {
        return Err(crate::Error::Validation(t!(error, max = max)));
    }
    Ok(())
}

/// Checks the profile fields of an update. Absent fields are unchanged and need no check.
pub fn validate_profile(command: &UserUpdateRequest) -> Result<(), crate::Error> {
    if let Some(display_name) = &command.display_name {
        validate_profile_text(
            display_name.as_deref(),
            DISPLAY_NAME_MAX_CHARS,
            "displayNameLength",
        )?;
    }
    if let Some(pronouns) = &command.pronouns {
        validate_profile_text(pronouns.as_deref(), PRONOUNS_MAX_CHARS, "pronounsLength")?;
    }
    if let Some(bio) = &command.bio {
        validate_profile_text(bio.as_deref(), BIO_MAX_CHARS, "bioLength")?;
    }
    if let Some(Some(status)) = &command.status {
        validate_profile_text(Some(&status.text), STATUS_MAX_CHARS, "statusLength")?;
        if let Some(emoji) = &status.emoji {
            validate_emoji(emoji)?;
        }
    }
    Ok(())
}

diesel::define_sql_function! {
    /// PostgreSQL's `lower`, by which `user_name_key` keeps usernames unique.
    fn lower(text: diesel::sql_types::Text) -> diesel::sql_types::Text;
}

/// The one user of this deployment named `username`, in whatever case it is written: the account
/// a sign-in or an operator command names. Its terms match `user_name_key`, so the index answers
/// it. Bots are among them; the system account and deleted users are not.
#[diesel::dsl::auto_type]
pub fn named(username: String) -> _ {
    lower(user::name)
        .eq(lower(username))
        .and(user::home_domain.is_null())
        .and(diesel::dsl::not(user::system))
        .and(user::deleted_at.is_null())
}

/// The format characters (Unicode general category Cf, as of Unicode 16.0): invisible marks
/// that change how text around them reads, such as zero-width spaces and joiners and the
/// marks that set text's direction, by which two names that look alike could differ.
const FORMAT_CHARACTERS: &[(char, char)] = &[
    ('\u{00AD}', '\u{00AD}'),
    ('\u{0600}', '\u{0605}'),
    ('\u{061C}', '\u{061C}'),
    ('\u{06DD}', '\u{06DD}'),
    ('\u{070F}', '\u{070F}'),
    ('\u{0890}', '\u{0891}'),
    ('\u{08E2}', '\u{08E2}'),
    ('\u{180E}', '\u{180E}'),
    ('\u{200B}', '\u{200F}'),
    ('\u{202A}', '\u{202E}'),
    ('\u{2060}', '\u{2064}'),
    ('\u{2066}', '\u{206F}'),
    ('\u{FEFF}', '\u{FEFF}'),
    ('\u{FFF9}', '\u{FFFB}'),
    ('\u{110BD}', '\u{110BD}'),
    ('\u{110CD}', '\u{110CD}'),
    ('\u{13430}', '\u{1343F}'),
    ('\u{1BCA0}', '\u{1BCA3}'),
    ('\u{1D173}', '\u{1D17A}'),
    ('\u{E0001}', '\u{E0001}'),
    ('\u{E0020}', '\u{E007F}'),
];

/// Whether a username may hold `c`: not `@`, which sets a tag apart, nor whitespace (which
/// takes in the line and paragraph separators, Zl and Zp), a control character (Cc), or a
/// format character (Cf). Letters and marks of every script, digits, and punctuation are
/// welcome.
fn username_char(c: char) -> bool {
    c != '@'
        && !c.is_whitespace()
        && !c.is_control()
        && !FORMAT_CHARACTERS
            .iter()
            .any(|&(first, last)| (first..=last).contains(&c))
}

/// Rejects usernames that are blank or too long, that hold `@`, whitespace, or control or
/// format characters ([`username_char`]), or that are not in NFC, so one name is spelled one
/// way. A bot's name follows the same rules, and so does a foreign user's, as their home gives
/// it. Names taken before these rules stand as they are; a rename follows them.
pub fn validate_username(name: &str) -> Result<(), crate::Error> {
    if name.is_empty() || name.trim() != name {
        return Err(crate::Error::Validation(t!("usernameBlankOrPadded")));
    }
    if name.chars().count() > USERNAME_MAX_LENGTH {
        return Err(crate::Error::Validation(t!(
            "usernameTooLong",
            max = USERNAME_MAX_LENGTH
        )));
    }
    if !name.chars().all(username_char) {
        return Err(crate::Error::Validation(t!("usernameCharacters")));
    }
    if !unicode_normalization::is_nfc(name) {
        return Err(crate::Error::Validation(t!("usernameNotNfc")));
    }
    Ok(())
}

/// How a name looks, for telling names that look alike from different ones: its UTS #39
/// confusable skeleton, taken of the name in compatibility form (NFKC, which makes fullwidth
/// and styled letters plain), in two foldings, since lowering a letter can change what it is
/// confusable with (Greek `Ε` with Latin `E`, its lower case `ε` with neither): the skeleton
/// lowered and taken again, and the skeleton of the name lowered first.
fn looks(name: &str) -> [String; 2] {
    use unicode_normalization::UnicodeNormalization;
    let skeleton = |text: &str| -> String { unicode_security::skeleton(text).collect() };
    let plain: String = name.nfkc().collect();
    [
        skeleton(&skeleton(&plain).to_lowercase()),
        skeleton(&skeleton(&plain.to_lowercase()).to_lowercase()),
    ]
}

/// Whether `name` looks like `other` in either folding of [`looks`], so `SYSTEM`, `ＳＹＳＴＥＭ`,
/// `ѕуѕtеm` (with Cyrillic letters), `SYSTΕM` (with a Greek one), and `systern` all look like
/// `system`.
fn looks_like(name: &str, other: &str) -> bool {
    let (name, other) = (looks(name), looks(other));
    name.iter().any(|form| other.contains(form))
}

/// Rejects what [`validate_username`] does, and the names no one may take for an account of
/// their own: the system account's (`app::system_account::USERNAME`), or any name that looks
/// like it ([`looks_like`]), which would pass for the deployment speaking. For registration,
/// renames, bots, and foreign users' names.
pub fn validate_new_username(name: &str) -> Result<(), crate::Error> {
    validate_username(name)?;
    if looks_like(name, crate::system_account::USERNAME) {
        return Err(crate::Error::Validation(t!(
            "usernameReserved",
            name = name
        )));
    }
    Ok(())
}

/// Rejects a bad username, a password `app::login::check_new_password` refuses, and a profile
/// `update_user` would refuse.
fn validate_registration(command: &UserCreateRequest) -> Result<(), crate::Error> {
    validate_new_username(&command.name)?;
    crate::login::check_new_password(&command.password)
        .map_err(crate::Error::PasswordRequirement)?;
    validate_profile(&UserUpdateRequest {
        display_name: Some(command.display_name.clone()),
        pronouns: Some(command.pronouns.clone()),
        bio: Some(command.bio.clone()),
        status: Some(command.status.clone()),
        ..Default::default()
    })?;
    // A picture must be one the account uploaded itself (`app::icon::require_own`), and an
    // account being made has uploaded none.
    if command.icon.is_some() {
        return Err(crate::Error::Validation(t!("iconMissing")));
    }
    Ok(())
}

pub async fn create_user(
    state: GlobalServerContext,
    command: &UserCreateRequest,
) -> Result<UserId, crate::Error> {
    validate_registration(command)?;
    let email = crate::email::check_registration(&state, command.email.as_deref())?;
    let invite_required = state.settings().registration_invite_required;
    let invite_code = command
        .invite_code
        .as_deref()
        .map(str::trim)
        .filter(|code| !code.is_empty());
    // Refused before the password is hashed, which is the expensive part.
    if invite_required && invite_code.is_none() {
        return Err(crate::Error::RegistrationInviteRequired);
    }
    // The connection is taken once the password is hashed (see `hash_password`).
    let password_hash = hash_password(command.password.to_string()).await?;
    let mut conn = state.connection_pool.get().await?;
    let state = &state;
    let account = NewAccount {
        name: command.name.clone(),
        password_hash,
        display_name: command.display_name.clone(),
        pronouns: command.pronouns.clone(),
        bio: command.bio.clone(),
        status: command.status.clone(),
        email: email.map(|address| NewEmail {
            address,
            verified: false,
            newsletter: command.newsletter.unwrap_or(false),
        }),
        invite_code: invite_code.map(str::to_string),
        invite_required,
    };
    let (new_user_id, joined) = conn
        .transaction(|conn| create_account(state, conn.as_mut(), account).scope_boxed())
        .await?;
    after_account_created(state, joined).await;
    Ok(new_user_id)
}

/// An account about to be made: by registration, or by a first sign-in through an identity
/// provider (`app::identity_provider`). Its name and profile are already checked.
pub struct NewAccount {
    pub name: String,
    /// Empty for an account without a password.
    pub password_hash: String,
    pub display_name: Option<String>,
    pub pronouns: Option<String>,
    pub bio: Option<String>,
    pub status: Option<aspen_wire::user::CustomStatus>,
    pub email: Option<NewEmail>,
    /// A registration invite; with `invite_required`, one that works must be given, and
    /// otherwise one that no longer works is ignored.
    pub invite_code: Option<String>,
    pub invite_required: bool,
}

/// A new account's email address.
pub struct NewEmail {
    pub address: String,
    /// Already verified by someone this deployment trusts (an identity provider), so no code is
    /// sent.
    pub verified: bool,
    pub newsletter: bool,
}

/// Makes `account` inside the caller's transaction, using its invite there, so an invite with one
/// use left makes one account however many register with it at once. Returns the account and
/// the community a dual invite joined it to; the caller passes that to
/// [`after_account_created`] once the transaction commits.
pub async fn create_account(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    account: NewAccount,
) -> crate::Result<(UserId, Option<crate::CommunityId>)> {
    let new_user_id = UserId::new();
    let now = chrono::Utc::now();
    let (registered_with, community_invite) = match account.invite_code.as_deref() {
        Some(code) => match registration_invite::redeem(conn, code).await {
            Ok(community_invite) => (Some(code.to_string()), community_invite),
            Err(crate::Error::RegistrationInviteInvalid) if !account.invite_required => {
                (None, None)
            }
            Err(e) => return Err(e),
        },
        None if account.invite_required => return Err(crate::Error::RegistrationInviteRequired),
        None => (None, None),
    };
    diesel::insert_into(user::table)
        .values(UserPg {
            id: new_user_id,
            name: account.name,
            icon: None,
            password_hash: account.password_hash,
            created_at: now,
            last_seen_at: now,
            deleted_at: None,
            display_name: account.display_name,
            pronouns: account.pronouns,
            bio: account.bio,
            status_text: account.status.as_ref().map(|s| s.text.clone()),
            status_emoji: account.status.as_ref().and_then(|s| s.emoji.clone()),
            name_hue: None,
            bot: false,
            system: false,
            bot_owner: None,
            bot_public: false,
            home_domain: None,
            home_id: None,
            home_icon: None,
            plugin: None,
            public_email: None,
        })
        .execute(conn)
        .await?;
    if let Some(email) = &account.email {
        if email.verified {
            crate::email::register_verified(
                state,
                conn,
                new_user_id,
                &email.address,
                email.newsletter,
            )
            .await?;
        } else {
            crate::email::register(state, conn, new_user_id, &email.address, email.newsletter)
                .await?;
        }
    }
    if registered_with.is_some() {
        diesel::update(user::table.filter(user::id.eq(new_user_id)))
            .set(user::registered_with.eq(registered_with))
            .execute(conn)
            .await?;
    }
    let joined = match community_invite {
        Some(community_invite) => {
            registration_invite::join_invited(state, conn, new_user_id, &community_invite).await?
        }
        None => None,
    };
    Ok((new_user_id, joined))
}

/// What follows a new account's commit: the everyone limit of the community a dual invite
/// joined, and the mail it queued.
pub async fn after_account_created(
    state: &GlobalServerContext,
    joined: Option<crate::CommunityId>,
) {
    if let Some(community) = joined {
        crate::large_community::after_join(state, community).await;
    }
    crate::email::wake(state).await;
}

/// A live user, with their presence as `viewer` may learn it.
pub async fn read_user(
    state: &GlobalServerContext,
    viewer: UserId,
    id: UserId,
) -> crate::Result<User> {
    let user = User::load_from_db(state, id).await?;
    let mut conn = state.connection_pool.get().await?;
    Ok(
        with_online_status(state, conn.as_mut(), viewer, vec![user.user_pg])
            .await?
            .remove(0),
    )
}

/// Loads every live user among `ids`, in no particular order, with their presence as `viewer`
/// may learn it. Ids of deleted or unknown users are skipped rather than reported, because
/// callers use this to sideload the authors of records that may outlive their accounts.
pub async fn read_users(
    state: &GlobalServerContext,
    viewer: UserId,
    ids: &[UserId],
) -> crate::Result<Vec<User>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut conn = state.connection_pool.get().await?;
    let users: Vec<UserPg> = user::table
        .select(UserPg::as_select())
        .filter(user::id.eq_any(ids).and(user::deleted_at.is_null()))
        .load(conn.as_mut())
        .await?;
    with_online_status(state, conn.as_mut(), viewer, users).await
}

/// Pairs each row with its online status as `viewer` may learn it
/// (`app::user_status::statuses_for`).
pub async fn with_online_status(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    viewer: UserId,
    users: Vec<UserPg>,
) -> crate::Result<Vec<User>> {
    let online_status =
        crate::user_status::statuses_for(state, conn, viewer, users.iter().map(|u| u.id).collect())
            .await?;
    Ok(users
        .into_iter()
        .zip(online_status)
        .map(|(user_pg, (_id, online_status))| User {
            user_pg,
            online_status,
        })
        .collect())
}

pub async fn read_user_communities(
    state: GlobalServerContext,
    user_id: UserId,
) -> Result<Vec<crate::community::Community>, crate::Error> {
    use aspen_schema::{community, community_user};

    let mut conn = state.connection_pool.get().await?;
    let communities = community_user::table
        .inner_join(community::table)
        .select(crate::community::Community::as_select())
        .filter(
            community_user::user
                .eq(user_id)
                .and(community::deleted_at.is_null()),
        )
        .order_by(community::name.asc())
        .load(conn.as_mut())
        .await?;
    Ok(communities)
}

pub async fn update_user(
    state: GlobalServerContext,
    requesting_user: UserId,
    id: UserId,
    command: UserUpdateRequest,
) -> Result<User, crate::Error> {
    let mut conn = state.connection_pool.get().await?;
    // A bot's profile is its owner's to change too.
    if requesting_user != id && !crate::bot::owns(conn.as_mut(), requesting_user, id).await? {
        return Err(crate::Error::Unauthorized);
    }
    validate_profile(&command)?;
    // A foreign user's profile is their home's, written from each sign-in; only their status
    // is this deployment's.
    let (foreign, current_icon): (bool, Option<IconId>) = user::table
        .select((user::home_domain.is_not_null(), user::icon))
        .filter(user::id.eq(id))
        .first(conn.as_mut())
        .await?;
    if foreign
        && (command.icon.is_some()
            || command.display_name.is_some()
            || command.pronouns.is_some()
            || command.bio.is_some())
    {
        return Err(crate::Error::Forbidden(t!("foreignProfileAtHome")));
    }
    // A new picture must be one the caller uploaded: their own, or for a bot, its owner's.
    if let Some(Some(icon)) = command.icon
        && Some(icon) != current_icon
    {
        crate::icon::require_own(conn.as_mut(), requesting_user, icon, t!("iconMissing")).await?;
    }
    drop(conn);
    let updated = apply_profile_update(state.clone(), id, command, None).await?;
    let mut conn = state.connection_pool.get().await?;
    Ok(with_online_status(
        &state,
        conn.as_mut(),
        requesting_user,
        vec![updated.user_pg],
    )
    .await?
    .remove(0))
}

/// Writes a checked profile update to `id`'s account and announces it to everyone who shares a
/// community with them: the owner's own update, or a moderator's reset (`app::report`), which
/// alone may give a new username (`rename`); nobody changes their own.
pub async fn apply_profile_update(
    state: GlobalServerContext,
    id: UserId,
    command: UserUpdateRequest,
    rename: Option<String>,
) -> Result<User, crate::Error> {
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            // A status is stored as its two columns; setting or clearing it writes both.
            let (status_text, status_emoji) = match &command.status {
                None => (None, None),
                Some(None) => (Some(None), Some(None)),
                Some(Some(status)) => (Some(Some(status.text.clone())), Some(status.emoji.clone())),
            };
            let changes = UserChangeset {
                name: rename.clone(),
                icon: command.icon,
                password_hash: None,
                display_name: command.display_name.clone(),
                pronouns: command.pronouns.clone(),
                bio: command.bio.clone(),
                status_text,
                status_emoji,
            };
            let live = user::id.eq(id).and(user::deleted_at.is_null());
            if changes.is_empty() {
                return Ok(User {
                    user_pg: user::table
                        .select(UserPg::as_select())
                        .filter(live)
                        .first(conn.as_mut())
                        .await?,
                    online_status: UserOnlineStatus::Offline,
                });
            }
            let Some(user_pg) = diesel::update(user::table)
                .set(changes)
                .filter(live)
                .returning(UserPg::as_select())
                .load(conn.as_mut())
                .await?
                .into_iter()
                .next()
            else {
                return Err(crate::Error::Diesel(diesel::result::Error::NotFound));
            };
            publish_event(
                &state,
                conn.as_mut(),
                crate::EventScope::UserEverywhere(id),
                &message_enum::server_event::ServerEvent::User(UserEvent::Update {
                    id,
                    name: rename,
                    icon: command.icon,
                    display_name: command.display_name,
                    pronouns: command.pronouns,
                    bio: command.bio,
                    status: command.status,
                    bot_owner: None,
                    bot_public: None,
                    name_hue: None,
                    public_email: None,
                }),
            )
            .await?;
            // Presence is the caller's to fill in, as whoever reads it may learn it.
            Ok(User {
                user_pg,
                online_status: UserOnlineStatus::Offline,
            })
        }
        .scope_boxed()
    })
    .await
}

/// Deletes the caller's account, which is a change to security settings and so needs a recent
/// verification. Its credentials go with it.
pub async fn delete_user(
    state: GlobalServerContext,
    caller: &crate::two_factor::Caller,
    id: UserId,
) -> Result<(), crate::Error> {
    if caller.user != id {
        return Err(crate::Error::Unauthorized);
    }
    caller.ensure_recently_verified(&state.config.auth)?;
    let mut conn = state.connection_pool.get().await?;
    let retired = conn
        .transaction(|conn| retire(&state, conn.as_mut(), id).scope_boxed())
        .await?;
    drop(conn);
    retired.finish(&state).await;
    Ok(())
}

/// Deletes an account inside the caller's transaction: marks it deleted, ends its sign-ins and
/// takes its credentials and any bot token, hands each community it owned to the member ranked
/// highest there (`successor`), saves the job that takes a bot out of its communities
/// (`bot_retirement`), leaves the bots it owned working but ownerless, queues the notices that
/// tell the other deployments one of this deployment's own used (`federation::notices`), and
/// says it is gone. What is left to do once the transaction commits is returned, for
/// `Retired::finish`.
pub async fn retire(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    id: UserId,
) -> Result<Retired, crate::Error> {
    /// What of the account its retirement needs.
    #[derive(Queryable)]
    struct Retiring {
        name: String,
        display_name: Option<String>,
        bot: bool,
        bot_owner: Option<UserId>,
        /// Whether its home is another deployment, which hears of the deletion from there.
        foreign: bool,
    }
    let retired: Option<Retiring> = diesel::update(user::table)
        .set(user::deleted_at.eq(diesel::dsl::now))
        .filter(user::id.eq(id).and(user::deleted_at.is_null()))
        .returning((
            user::name,
            user::display_name,
            user::bot,
            user::bot_owner,
            user::home_domain.is_not_null(),
        ))
        .get_result(conn)
        .await
        .optional()?;
    let Some(Retiring {
        name,
        display_name,
        bot,
        bot_owner,
        foreign,
    }) = retired
    else {
        return Err(crate::Error::Diesel(diesel::result::Error::NotFound));
    };
    // A person's deletion is announced in each of their communities, at most the cap on
    // memberships. A bot's is announced to its own subject now and to each of its communities
    // as it leaves them, a batch at a time, by a job (`bot_retirement`), since it may be in any
    // number.
    let communities = if bot {
        crate::bot_retirement::enqueue(conn, id).await?;
        Vec::new()
    } else {
        crate::events::memberships(conn, id).await?
    };
    let mut handovers = Vec::new();
    let owned: Vec<(crate::CommunityId, String)> = schema::community::table
        .select((schema::community::id, schema::community::name))
        .filter(
            schema::community::owner
                .eq(Some(id))
                .and(schema::community::deleted_at.is_null()),
        )
        .load(conn)
        .await?;
    for (community, community_name) in owned {
        let next = successor(conn, community, id).await?;
        crate::role::set_owner(state, conn, community, next).await?;
        if let Some(next) = next {
            handovers.push((community_name, next));
        }
    }
    crate::login::revoke_all_sessions(state, conn, id).await?;
    crate::message::held::drop_held_by(conn, id, crate::message::held::HeldScope::Everywhere)
        .await?;
    crate::two_factor::remove_all(conn, id).await?;
    // Their identities at providers are let go, so each may make a new account; one account
    // holds at most one per provider.
    diesel::delete(schema::user_identity::table.filter(schema::user_identity::user.eq(id)))
        .execute(conn)
        .await?;
    crate::bot::orphan_bots_of(state, conn, id).await?;
    // Their address and the mail waiting for it go with them.
    crate::email::outbox::forget_queued(conn, id, false).await?;
    diesel::delete(schema::user_email::table.filter(schema::user_email::user.eq(id)))
        .execute(conn)
        .await?;
    // So does what they chose to show of their presence.
    diesel::update(user::table.filter(user::id.eq(id)))
        .set((
            user::public_email.eq(None::<String>),
            user::presence_override.eq(None::<crate::presence_override::PresenceOverride>),
            user::presence_override_until.eq(None::<chrono::DateTime<Utc>>),
        ))
        .execute(conn)
        .await?;
    // Its copy is no use to anyone once they are gone; should the deletion roll back, the next
    // time they come online copies it again.
    let _ = state
        .ephemeral
        .del(crate::presence_override::override_key(id))
        .await;
    // What plugins kept about them goes with them.
    crate::plugin::storage::forget(conn, crate::plugin::storage::Scope::User(id)).await?;
    diesel::delete(bot_token::table.filter(bot_token::bot.eq(id)))
        .execute(conn)
        .await?;
    if !foreign {
        crate::federation::notices::queue_deleted(state, conn, id).await?;
    }
    publish_event(
        state,
        conn,
        crate::EventScope::UserIn {
            user: id,
            communities,
        },
        &message_enum::server_event::ServerEvent::User(UserEvent::Delete { id }),
    )
    .await?;
    // A bot's owner need share no community with it; their other devices list it from the
    // records they hold and drop it from this copy, published to them alone.
    if let Some(owner) = bot_owner {
        publish_event(
            state,
            conn,
            crate::EventScope::UserIn {
                user: owner,
                communities: Vec::new(),
            },
            &message_enum::server_event::ServerEvent::User(UserEvent::Delete { id }),
        )
        .await?;
    }
    Ok(Retired {
        name: display_name.unwrap_or(name),
        handovers,
    })
}

/// Who a community goes to when its owner's account is deleted: the member whose highest role
/// ranks highest, the earliest to join among equals, leaving out bots, the system account, and
/// anyone deleted or banned from the deployment. `None` when nobody is left.
async fn successor(
    conn: &mut AsyncPgConnection,
    community: crate::CommunityId,
    leaving: UserId,
) -> crate::Result<Option<UserId>> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Uuid)]
        user: UserId,
    }
    let query = format!(
        r#"
        SELECT cu."user" AS "user"
        FROM community_user cu
        JOIN "user" ON "user".id = cu."user"
        LEFT JOIN community_member_role cmr
            ON cmr.community = cu.community AND cmr."user" = cu."user"
        LEFT JOIN community_role r ON r.id = cmr.role AND r.deleted_at IS NULL
        WHERE cu.community = $1
          AND cu."user" <> $2
          AND "user".deleted_at IS NULL
          AND NOT "user".bot
          AND NOT "user".system
          AND NOT {banned}
        GROUP BY cu."user", cu.joined_at
        ORDER BY COALESCE(MAX(r.position), 0) DESC, cu.joined_at, cu."user"
        LIMIT 1
        "#,
        banned = crate::user_ban::BANNED_SQL,
    );
    let row: Option<Row> = diesel::sql_query(query)
        .bind::<diesel::sql_types::Uuid, _>(community.0)
        .bind::<diesel::sql_types::Uuid, _>(leaving.0)
        .get_result(conn)
        .await
        .optional()?;
    Ok(row.map(|row| row.user))
}

/// What retiring an account leaves to do once its transaction has committed.
#[must_use = "a retired account's new owners wait on `finish`"]
pub struct Retired {
    /// The name the account went by, for the notices.
    name: String,
    /// Each community handed on, by name, and who it went to.
    handovers: Vec<(String, UserId)>,
}

impl Retired {
    /// Tells each new owner by the system account what they now own. The account is gone
    /// either way, so failures are logged. Its calls end as its deletion settles
    /// (`app::events::rechecks_of`).
    pub async fn finish(self, state: &GlobalServerContext) {
        for (community, owner) in self.handovers {
            let notice = crate::t!(
                "ownershipInheritedNotice",
                previous = self.name.as_str(),
                community = community.as_str()
            );
            if let Err(e) = crate::system_account::notify(state, owner, notice.to_string()).await {
                tracing::warn!(owner = %owner.0, error = %e, "could not tell a new owner of their community");
            }
        }
    }
}

/// When the caller's sign-in began and when it ends by itself.
pub struct SignInTimes {
    /// For closing what it holds open then (an event stream). A bot's token, which has no
    /// refresh token, never expires: `None`. A sign-in that is gone already ends now.
    pub expires: Option<chrono::DateTime<Utc>>,
    /// `refresh_token.created_at`, or for a bot the making of its current token; `None` when
    /// gone.
    pub began: Option<chrono::DateTime<Utc>>,
}

/// When `caller`'s sign-in began and when it ends by itself.
pub async fn sign_in_times(
    state: &GlobalServerContext,
    caller: &crate::two_factor::Caller,
) -> crate::Result<SignInTimes> {
    let mut conn = state.connection_pool.get().await?;
    if caller.refresh_digest.is_empty() {
        let began = schema::bot_token::table
            .select(schema::bot_token::created_at)
            .filter(schema::bot_token::bot.eq(caller.user))
            .first(conn.as_mut())
            .await
            .optional()?;
        return Ok(SignInTimes {
            expires: None,
            began,
        });
    }
    let found: Option<(chrono::NaiveDateTime, chrono::DateTime<Utc>)> = refresh_token::table
        .select((refresh_token::expires, refresh_token::created_at))
        .filter(refresh_token::token.eq(&caller.refresh_digest))
        .first(conn.as_mut())
        .await
        .optional()?;
    Ok(SignInTimes {
        expires: Some(found.map_or_else(Utc::now, |(expires, _)| expires.and_utc())),
        began: found.map(|(_, began)| began),
    })
}

/// Resolves a session token, or a bot's token, to its user and the sign-in it belongs to.
/// `None` means the token is unknown, expired, or belongs to a deleted or banned user. One this
/// deployment did not sign, or that has expired, is refused without a lookup, as is one a lookup
/// has rejected before (`signed_token`).
pub async fn user_for_token(
    state: &GlobalServerContext,
    token: &str,
) -> crate::Result<Option<(UserPg, crate::two_factor::Caller)>> {
    if crate::bot::is_bot_token(token) {
        return crate::bot::user_for_token(state, token).await;
    }
    if !crate::signed_token::session_token_checks_out(&state.token_key, token, Utc::now()) {
        return Ok(None);
    }
    let digest = crate::login::token_digest(token);
    if state.rejected_tokens.contains(&digest) {
        return Ok(None);
    }
    let mut conn = state.connection_pool.get().await?;
    let now = Utc::now().naive_utc();
    let found = schema::user::table
        .inner_join(refresh_token::table.inner_join(session::table))
        .select((
            UserPg::as_select(),
            refresh_token::token,
            refresh_token::verified_at,
            refresh_token::method,
            diesel::dsl::sql::<diesel::sql_types::Bool>(crate::two_factor::HAS_SECOND_FACTOR_SQL),
            diesel::dsl::sql::<diesel::sql_types::Bool>(crate::two_factor::EMAIL_UNVERIFIED_SQL),
        ))
        .filter(
            session::dsl::token
                .eq(&digest)
                .and(session::dsl::expires.ge(now))
                .and(refresh_token::dsl::expires.ge(now))
                .and(schema::user::deleted_at.is_null())
                .and(diesel::dsl::not(crate::user_ban::banned())),
        )
        .first::<(
            UserPg,
            String,
            chrono::DateTime<Utc>,
            crate::login::SignInMethod,
            bool,
            bool,
        )>(conn.as_mut())
        .await
        .optional()?;
    if found.is_none() {
        state.rejected_tokens.insert(digest.clone());
    }
    Ok(found.map(
        |(user, refresh_digest, verified_at, method, has_second_factor, email_unverified)| {
            let caller = crate::two_factor::Caller {
                user: user.id,
                session_digest: digest,
                refresh_digest,
                verified_at,
                has_second_factor,
                // A bot holds a session only abroad, from its home's assertion.
                bot: user.bot,
                method,
                foreign: user.foreign(),
                email_unverified,
            };
            (user, caller)
        },
    ))
}

impl From<User> for aspen_wire::message_enum::User {
    fn from(user: User) -> Self {
        aspen_wire::message_enum::User {
            id: user.user_pg.id,
            name: user.user_pg.name,
            icon: user.user_pg.icon.map(|i| *i.id()),
            online_status: user.online_status,
            display_name: user.user_pg.display_name,
            pronouns: user.user_pg.pronouns,
            bio: user.user_pg.bio,
            status: user
                .user_pg
                .status_text
                .map(|text| aspen_wire::user::CustomStatus {
                    text,
                    emoji: user.user_pg.status_emoji,
                }),
            bot: user.user_pg.bot,
            system: user.user_pg.system,
            bot_owner: user.user_pg.bot_owner,
            bot_public: user.user_pg.bot_public,
            home_domain: user.user_pg.home_domain.map(String::from),
            home_id: user.user_pg.home_id,
            name_hue: user.user_pg.name_hue,
            plugin: user.user_pg.plugin,
            public_email: user.user_pg.public_email,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_accounts_name_is_reserved_in_any_case() {
        for name in ["system", "System", "SYSTEM"] {
            assert!(matches!(
                validate_new_username(name),
                Err(crate::Error::Validation(_))
            ));
        }
        assert!(validate_new_username("systems").is_ok());
        assert!(validate_username("system").is_ok());
    }

    #[test]
    fn names_that_look_like_the_system_accounts_are_reserved() {
        // Cyrillic ѕ, у, and е; "rn" for "m"; and the fullwidth forms.
        for name in ["ѕуѕtеm", "systern", "ＳＹＳＴＥＭ", "SYSTΕM"] {
            assert!(
                matches!(
                    validate_new_username(name),
                    Err(crate::Error::Validation(_))
                ),
                "{name}"
            );
        }
        assert!(validate_new_username("sistema").is_ok());
    }

    #[test]
    fn usernames_take_every_script_but_no_invisible_or_separating_characters() {
        for name in [
            "kate",
            "Ŝoso",
            "李小龍",
            "ऋषि",
            "مريم",
            "dot.dash-under_score",
            "😀",
        ] {
            assert!(validate_username(name).is_ok(), "{name}");
        }
        for name in [
            "a@b",
            "two words",
            "tab\tbed",
            "line\u{2028}break",
            "para\u{2029}graph",
            "zero\u{200B}width",
            "join\u{200D}er",
            "right\u{202E}left",
            "isolate\u{2067}d",
            "soft\u{00AD}hyphen",
            "bom\u{FEFF}",
            "tag\u{E0041}",
            "bell\u{7}",
        ] {
            assert!(
                matches!(validate_username(name), Err(crate::Error::Validation(_))),
                "{name:?}"
            );
        }
    }

    #[test]
    fn usernames_are_in_nfc() {
        assert!(validate_username("caf\u{E9}").is_ok());
        assert!(matches!(
            validate_username("cafe\u{301}"),
            Err(crate::Error::Validation(_))
        ));
    }
}
