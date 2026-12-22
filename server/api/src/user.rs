use crate::auth::SessionUser;
use crate::bot::UserList;
use crate::community::{CommunityList, CommunityReadQuery};
use crate::error::{ApiError, ApiResult, Problem, ProblemCode, unique, violates};
use crate::extract::{Created, Json, NoContent, Path, Query};
use crate::include::Listed;
use crate::message_enum::User;
use crate::message_enum::request::{UserCreateRequest, UserUpdateRequest};
use crate::rate_limit::Failures;
use crate::t;
use crate::{API_PREFIX, TAG_USERS};
use aspen_app as app;
use aspen_app::UserId;
use aspen_app::context::GlobalServerContext;
use aspen_app::login::ChangePasswordOutcome;
pub use aspen_wire::user::{CustomStatus, UserOnlineStatus, UserStatusRecord};
use axum::Extension;
use axum::extract::State;
use serde::{Deserialize, Serialize};
use utoipa::openapi::schema::{ObjectBuilder, SchemaType, Type};
use utoipa::openapi::{RefOr, Schema};
use utoipa::{PartialSchema, ToSchema};

pub type UserStatusRecordList = Listed<UserStatusRecord>;

/// A user addressed in a URL: either a user id or the literal `@me` for the calling user.
#[derive(Debug, Clone, Copy)]
pub enum UserRef {
    Me,
    Id(UserId),
}

impl UserRef {
    pub fn resolve(self, session: &SessionUser) -> UserId {
        match self {
            UserRef::Me => session.user.id,
            UserRef::Id(id) => id,
        }
    }
}

impl<'de> Deserialize<'de> for UserRef {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        if raw == "@me" {
            return Ok(UserRef::Me);
        }
        raw.parse::<uuid::Uuid>()
            .map(|id| UserRef::Id(UserId(id)))
            .map_err(|_| serde::de::Error::custom("expected a user id or `@me`"))
    }
}

impl PartialSchema for UserRef {
    fn schema() -> RefOr<Schema> {
        ObjectBuilder::new()
            .schema_type(SchemaType::Type(Type::String))
            .description(Some("A user id (UUID), or `@me` for the calling user."))
            .into()
    }
}

impl ToSchema for UserRef {}

/// Registers a new account. This is one of the few unauthenticated endpoints. Usernames must be
/// 1 to 32 characters with no leading or trailing whitespace; passwords must be at least 8
/// characters. An email address, required where `GET /deployment` says so, is mailed a code to
/// verify it (`POST /users/@me/email/verification`), and `newsletter` subscribes it to the
/// deployment's newsletter, where it has one. Registration does not log the user in; call `POST
/// /auth/login` next.
#[utoipa::path(
    post,
    path = "/users",
    tag = TAG_USERS,
    responses(
        (status = CREATED, body = User, headers(("Location" = String, description = "URL of the new user"))),
        (status = BAD_REQUEST, description = "`badRequest`, or `validation`: the username rules, or an email address that is missing where one is required, malformed, or given where this deployment sends no mail", body = Problem),
        (status = FORBIDDEN, description = "`registrationInviteRequired`, or `registrationInviteInvalid` when the server requires an invite and this one is not usable", body = Problem),
        (status = CONFLICT, description = "`usernameTaken`", body = Problem),
        (status = UNPROCESSABLE_ENTITY, description = "`passwordRequirementsNotMet`", body = Problem),
        (status = SERVICE_UNAVAILABLE, description = "`serverBusy`: too many password checks queued; `Retry-After` says when to try again", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn create_user(
    State(state): State<GlobalServerContext>,
    failures: Option<Extension<Failures>>,
    Json(request): Json<UserCreateRequest>,
) -> ApiResult<Created<User>> {
    let created = app::user::create_user(state.clone(), &request).await;
    crate::rate_limit::note_failed(&state, &failures, &created, |e| {
        matches!(e, app::Error::RegistrationInviteInvalid)
    })
    .await;
    let new_user_id = created.map_err(username_taken)?;
    Ok(Created::new(
        format!("{API_PREFIX}/users/{}", new_user_id.0),
        User {
            id: new_user_id,
            name: request.name,
            icon: request.icon,
            online_status: UserOnlineStatus::Offline,
            display_name: request.display_name,
            pronouns: request.pronouns,
            bio: request.bio,
            status: request.status,
            bot: false,
            system: false,
            bot_owner: None,
            bot_public: false,
            home_domain: None,
            home_id: None,
            name_hue: None,
            plugin: None,
            public_email: None,
        },
    ))
}

#[utoipa::path(
    get,
    path = "/users/{user}",
    tag = TAG_USERS,
    params(("user" = inline(UserRef), Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = User),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn get_user(
    State(state): State<GlobalServerContext>,
    session: SessionUser,
    Path(user): Path<UserRef>,
) -> ApiResult<Json<User>> {
    let user = app::user::read_user(&state, session.user.id, user.resolve(&session)).await?;
    Ok(Json(User::from(user)))
}

/// Lists the communities the user belongs to, by name. Only the calling user's own list is
/// available. `include` sideloads the channels, categories, and members of every listed
/// community, which is how a client bootstraps its state after login in one request.
#[utoipa::path(
    get,
    path = "/users/{user}/communities",
    tag = TAG_USERS,
    params(("user" = inline(UserRef), Path), CommunityReadQuery),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = CommunityList),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn list_user_communities(
    State(state): State<GlobalServerContext>,
    session: SessionUser,
    Path(user): Path<UserRef>,
    Query(query): Query<CommunityReadQuery>,
) -> ApiResult<Json<CommunityList>> {
    let user_id = user.resolve(&session);
    if user_id != session.user.id {
        return Err(ApiError::new(ProblemCode::Forbidden));
    }
    let communities = app::user::read_user_communities(state.clone(), user_id).await?;
    let ids: Vec<_> = communities.iter().map(|c| c.id).collect();
    let included =
        crate::community::sideload_communities(&state, user_id, &ids, &query.include).await?;
    Ok(Json(CommunityList::new(
        communities.into_iter().map(|c| c.record(&state)).collect(),
        included,
    )))
}

/// Changes the caller's profile, or the profile of a bot they own. A username is chosen at
/// registration and never changed here: `name` is not a field of the request, and is ignored.
#[utoipa::path(
    patch,
    path = "/users/{user}",
    tag = TAG_USERS,
    params(("user" = inline(UserRef), Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = User),
        (status = BAD_REQUEST, description = "`validation`: a field is out of bounds", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn update_user(
    State(state): State<GlobalServerContext>,
    session: SessionUser,
    Path(user): Path<UserRef>,
    Json(request): Json<UserUpdateRequest>,
) -> ApiResult<Json<User>> {
    let user_id = user.resolve(&session);
    let updated = app::user::update_user(state, session.user.id, user_id, request)
        .await
        .map_err(not_your_account)?;
    Ok(Json(User::from(updated)))
}

#[utoipa::path(
    delete,
    path = "/users/{user}",
    tag = TAG_USERS,
    params(("user" = inline(UserRef), Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = NO_CONTENT),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, body = Problem),
        (status = NOT_FOUND, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn delete_user(
    State(state): State<GlobalServerContext>,
    session: SessionUser,
    Path(user): Path<UserRef>,
) -> ApiResult<NoContent> {
    let user_id = user.resolve(&session);
    app::user::delete_user(state, &session.caller, user_id)
        .await
        .map_err(not_your_account)?;
    Ok(NoContent)
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChangePasswordRequest {
    /// The current password. An account without one (made through an identity provider) leaves
    /// it out, and sets its first password with a recently verified session instead.
    #[serde(default)]
    pub old_password: Option<String>,
    /// The password to set, which must meet the deployment's password requirements.
    pub new_password: String,
}

/// Replaces the user's password, or sets the first password of an account that has none. Every
/// other session and refresh token belonging to the user is revoked; the session making this
/// call remains valid. The current password is proof enough for an account without two-factor
/// sign-in; one with it, or one without a password, needs a recently verified session.
#[utoipa::path(
    put,
    path = "/users/{user}/password",
    tag = TAG_USERS,
    params(("user" = inline(UserRef), Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = NO_CONTENT),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "`forbidden`, `oldPasswordIncorrect`, or `reauthenticationRequired`", body = Problem),
        (status = UNPROCESSABLE_ENTITY, description = "`passwordRequirementsNotMet`", body = Problem),
        (status = TOO_MANY_REQUESTS, description = "`tooManyAttempts`: too many wrong passwords or codes recently", body = Problem),
        (status = SERVICE_UNAVAILABLE, description = "`serverBusy`: too many password checks queued; `Retry-After` says when to try again", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn change_password(
    State(state): State<GlobalServerContext>,
    session: SessionUser,
    Path(user): Path<UserRef>,
    Json(request): Json<ChangePasswordRequest>,
) -> ApiResult<NoContent> {
    let user_id = user.resolve(&session);
    if user_id != session.user.id {
        return Err(not_your_account(app::Error::Unauthorized));
    }
    match app::login::try_change_password(
        &state,
        &session.caller,
        &state.config.auth,
        request.old_password.as_deref(),
        &request.new_password,
    )
    .await?
    {
        ChangePasswordOutcome::Ok => Ok(NoContent),
        ChangePasswordOutcome::OldPasswordIncorrect => {
            Err(ApiError::new(ProblemCode::OldPasswordIncorrect))
        }
        ChangePasswordOutcome::RequirementNotMet(requirement) => {
            Err(ApiError::password_requirement(requirement))
        }
    }
}

/// A violation of the index keeping account names unique, as `usernameTaken`.
pub fn username_taken(e: app::Error) -> ApiError {
    if violates(&e, unique::USERNAME) {
        ApiError::new(ProblemCode::UsernameTaken)
    } else {
        e.into()
    }
}

pub fn not_your_account(e: app::Error) -> ApiError {
    match e {
        app::Error::Unauthorized => {
            ApiError::new(ProblemCode::Forbidden).with_detail(t!("notYourAccount"))
        }
        other => other.into(),
    }
}

/// A user's account preferences: a JSON object whose keys the client namespaces, kept on the
/// server so every device of the user sees the same values.
#[aspen_wire::sent]
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserPreferences {
    /// The preferences, at most 16 KiB of JSON, keyed as the client chose.
    // `app::preferences::MAX_PREFERENCES_BYTES`.
    #[schema(value_type = HashMap<String, serde_json::Value>)]
    pub values: serde_json::Map<String, serde_json::Value>,
    /// When they were last written; absent until the user has written any.
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// A JSON Merge Patch of the preferences: a key present is written, `null` removes it, keys
/// absent are untouched.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[schema(value_type = HashMap<String, serde_json::Value>)]
pub struct UserPreferencesPatch(pub serde_json::Map<String, serde_json::Value>);

impl From<app::preferences::Preferences> for UserPreferences {
    fn from(preferences: app::preferences::Preferences) -> Self {
        UserPreferences {
            values: preferences.values,
            updated_at: preferences.updated_at,
        }
    }
}

#[utoipa::path(
    get,
    path = "/users/{user}/preferences",
    tag = TAG_USERS,
    params(("user" = inline(UserRef), Path)),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = UserPreferences),
        (status = BAD_REQUEST, body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "Only the user themself may read their preferences", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn get_preferences(
    State(state): State<GlobalServerContext>,
    session: SessionUser,
    Path(user): Path<UserRef>,
) -> ApiResult<Json<UserPreferences>> {
    let user_id = user.resolve(&session);
    let preferences = app::preferences::read(&state, session.user.id, user_id)
        .await
        .map_err(not_your_account)?;
    Ok(Json(UserPreferences::from(preferences)))
}

#[utoipa::path(
    patch,
    path = "/users/{user}/preferences",
    tag = TAG_USERS,
    params(("user" = inline(UserRef), Path)),
    request_body = UserPreferencesPatch,
    security(("bearerAuth" = [])),
    responses(
        (status = OK, body = UserPreferences),
        (status = BAD_REQUEST, description = "Not an object, or too large", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = FORBIDDEN, description = "Only the user themself may write their preferences", body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn update_preferences(
    State(state): State<GlobalServerContext>,
    session: SessionUser,
    Path(user): Path<UserRef>,
    Json(patch): Json<UserPreferencesPatch>,
) -> ApiResult<Json<UserPreferences>> {
    let user_id = user.resolve(&session);
    let preferences = app::preferences::merge(&state, session.user.id, user_id, patch.0)
        .await
        .map_err(not_your_account)?;
    Ok(Json(UserPreferences::from(preferences)))
}

/// The most users one statuses request may ask about.
pub const STATUS_QUERY_LIMIT: usize = aspen_wire::limits::LIMITS.statuses_per_read as usize;

/// `GET /users/statuses` parameters: the users to ask about, comma-separated.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct StatusesQuery {
    /// Comma-separated user ids, at most 100 of them.
    // `STATUS_QUERY_LIMIT`.
    pub ids: String,
}

#[utoipa::path(
    get,
    path = "/users/statuses",
    tag = TAG_USERS,
    params(StatusesQuery),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, description = "The presence of each asked-for user, in the order asked; an event stream that watches them (`watchPresence`) is told of changes as they happen. A user the caller shares no community or DM with, or who blocked the caller, reads as `offline`", body = UserStatusRecordList),
        (status = BAD_REQUEST, description = "A malformed id, or too many", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn get_statuses(
    State(state): State<GlobalServerContext>,
    session: SessionUser,
    Query(query): Query<StatusesQuery>,
) -> ApiResult<Json<UserStatusRecordList>> {
    let ids = user_ids(&query.ids, STATUS_QUERY_LIMIT)?;
    let statuses = app::user_status::read_statuses(&state, session.user.id, ids).await?;
    Ok(Json(
        statuses
            .into_iter()
            .map(|(id, online_status)| UserStatusRecord { id, online_status })
            .collect(),
    ))
}

/// The user ids of a comma-separated list, at most `max` of them.
fn user_ids(listed: &str, max: usize) -> Result<Vec<UserId>, app::Error> {
    let ids = listed
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|raw| {
            uuid::Uuid::parse_str(raw)
                .map(UserId::from)
                .map_err(|_| app::Error::Validation(t!("invalidUserId")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if ids.len() > max {
        return Err(app::Error::Validation(t!("tooManyIds", max = max)));
    }
    Ok(ids)
}

/// The most users one read of users may ask for.
pub const USERS_QUERY_LIMIT: usize = aspen_wire::limits::LIMITS.users_per_read as usize;

/// `GET /users` parameters.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UsersQuery {
    /// The users to read, comma separated, at most 100 of them.
    // `USERS_QUERY_LIMIT`.
    #[serde(rename = "filter[id]")]
    #[param(rename = "filter[id]", value_type = Vec<UserId>, style = Form, explode = false)]
    pub ids: String,
}

/// Reads several users at once, as `GET /users/{user}` reads one.
#[utoipa::path(
    get,
    path = "/users",
    tag = TAG_USERS,
    params(UsersQuery),
    security(("bearerAuth" = [])),
    responses(
        (status = OK, description = "Each asked-for user, in the order asked, each once, their `onlineStatus` as the caller may learn it; a user whose account is deleted, or who never was, is left out", body = UserList),
        (status = BAD_REQUEST, description = "`validation`: a malformed id, or more than 100", body = Problem),
        (status = UNAUTHORIZED, body = Problem),
        (status = INTERNAL_SERVER_ERROR, body = Problem),
    )
)]
pub async fn read_users(
    State(state): State<GlobalServerContext>,
    session: SessionUser,
    Query(query): Query<UsersQuery>,
) -> ApiResult<Json<UserList>> {
    let mut asked = user_ids(&query.ids, USERS_QUERY_LIMIT)?;
    let mut seen = std::collections::HashSet::new();
    asked.retain(|id| seen.insert(*id));
    let mut found: std::collections::HashMap<UserId, app::user::User> =
        app::user::read_users(&state, session.user.id, &asked)
            .await?
            .into_iter()
            .map(|user| (user.user_pg.id, user))
            .collect();
    Ok(Json(
        asked
            .iter()
            .filter_map(|id| found.remove(id))
            .map(User::from)
            .collect::<Vec<_>>()
            .into(),
    ))
}
