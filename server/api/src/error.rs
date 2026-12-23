//! Error responses for the REST API.
//!
//! Every non-2xx response the API produces is an RFC 9457 Problem Details document served as
//! `application/problem+json`. Handlers return [`ApiResult`] and convert failures through
//! [`ApiError`]; the [`From<app::Error>`] impl covers the common cases (not found, validation,
//! authorization, internal) so most handlers need no explicit error mapping at all. Failures
//! that deserve a more specific [`ProblemCode`] (a username that is already taken, for example)
//! are mapped in the handler that knows the context.

use crate::t;
use aspen_app as app;
pub use aspen_app::PasswordRequirement;
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use diesel::result::DatabaseErrorKind;
use serde::Serialize;
use std::borrow::Cow;
use tracing::error;
use utoipa::ToSchema;

pub const PROBLEM_JSON: HeaderValue = HeaderValue::from_static("application/problem+json");

/// Stable, machine-readable identifier for a failure. Clients branch on this value; `title` and
/// `detail` are localized prose meant for display only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema, strum::VariantArray)]
#[serde(rename_all = "camelCase")]
pub enum ProblemCode {
    /// The request could not be parsed: malformed JSON, a path segment that is not a UUID, an
    /// unknown query parameter, and so on.
    BadRequest,
    /// The request parsed but violates a business rule. `detail` explains which one.
    Validation,
    /// No valid session token was presented.
    Unauthorized,
    /// The session is valid but is not permitted to perform this action.
    Forbidden,
    /// The addressed resource does not exist (or has been deleted).
    NotFound,
    /// The request conflicts with existing state.
    Conflict,
    /// Voting: the poll has closed.
    PollClosed,
    /// Login: the username or password is wrong.
    InvalidCredentials,
    /// The presented refresh token or sign-in ticket is unknown, expired, or used.
    InvalidToken,
    /// A password, authenticator code, or recovery code presented to verify the caller was
    /// wrong or already used.
    VerificationFailed,
    /// Security settings: the session must verify its user again (`POST
    /// /auth/reauthenticate`) before this change.
    ReauthenticationRequired,
    /// The server requires a second factor this account has not added; the session may only
    /// add one, or sign out.
    TwoFactorEnrollmentRequired,
    /// The deployment requires a verified email address, and this account's is not verified;
    /// the session may only verify, change, or resend it (`/users/@me/email`), or sign out.
    EmailVerificationRequired,
    /// Password reset cannot start for this account: no account has that username, or it has no
    /// verified email address. `detail` says which, and what to do.
    PasswordResetUnavailable,
    /// Password reset: the reset is unknown, has expired, or is finished. Start again.
    PasswordResetExpired,
    /// Too many wrong codes or passwords recently; try again later.
    TooManyAttempts,
    /// Too many requests to this endpoint recently. `Retry-After` says how many seconds to
    /// wait.
    RateLimited,
    /// A request without a session must present a device credential (the `Aspen-Device`
    /// header), and this one presented none, or one that is not this deployment's or has
    /// expired. Earn one at `POST /auth/device-credentials` and send the request again.
    DeviceCredentialRequired,
    /// The device credential's challenge is not this deployment's, has expired, is already
    /// used, or the nonce does not solve it. `detail` says which; ask for another challenge.
    DeviceChallengeInvalid,
    /// The channel is too busy to take this now: what the sender already has waiting for its
    /// mana, or its whole queue, is full. `detail` says which; `Retry-After` when to try again.
    ChannelBusy,
    /// The upload would take the caller past the deployment's daily upload quota. `detail`
    /// names the quota and when there will be room, which `Retry-After` gives in seconds,
    /// absent when the file alone is larger than the quota.
    UploadQuotaExceeded,
    /// The server requires a second factor, so the account's last one cannot be removed.
    LastSecondFactor,
    /// The authenticator's response to a passkey ceremony did not verify.
    PasskeyRejected,
    /// A passkey sign-in named a credential no account on this deployment holds: it was
    /// removed, its account deleted, or it was never registered here. A web client tells the
    /// browser (`PublicKeyCredential.signalUnknownCredential`) so it stops offering it.
    PasskeyUnknown,
    /// A sign-in code (`/auth/device-links`) is unknown, has expired, or was already used to
    /// sign in. Make a new one.
    DeviceLinkExpired,
    /// A sign-in code was already scanned by another device. Whoever scanned it may be
    /// waiting for the signed-in device to confirm them, which it should not.
    DeviceLinkUsed,
    /// A typed sign-in code (`/auth/device-link-entries`) matches no code waiting for this
    /// device: mistyped, expired, cancelled, or shown for a device on the other side (signed in
    /// or out). Check the code on the other device, or make a new one.
    DeviceLinkCodeUnknown,
    /// Passkeys are not configured on this server.
    PasskeysUnavailable,
    /// Registration: the requested username is already in use.
    UsernameTaken,
    /// A custom emoji of that name is in the community already.
    CustomEmojiNameTaken,
    /// Invite creation: the requested custom code is already in use.
    InviteCodeTaken,
    /// Registration: this server takes new accounts only with an invite, and none was given.
    RegistrationInviteRequired,
    /// Registration: the invite given does not exist, has expired, was revoked, or is used up.
    RegistrationInviteInvalid,
    /// Only the deployment's administrators may use the Administration Dashboard.
    AdminRequired,
    /// A block stands between the caller and someone they would message, whichever of them
    /// made it; the problem does not say which.
    Blocked,
    /// The caller is banned from the community (`app::ban`); `detail` carries the reason.
    Banned,
    /// The account is banned from this deployment (`app::user_ban`) and cannot sign in;
    /// `detail` carries the reason and when the ban ends, if it does.
    DeploymentBanned,
    /// Reporting: the caller has already reported this, and their report awaits review.
    AlreadyReported,
    /// Password change: the current password did not match.
    OldPasswordIncorrect,
    /// Password change: the new password fails a requirement named in `requirement`.
    PasswordRequirementsNotMet,
    /// The server has too much of this kind of work queued, as when many people sign in at
    /// once, or every database connection stays taken for `database_pool_wait_seconds`.
    /// `Retry-After` says how many seconds to wait.
    ServerBusy,
    /// The request was not answered within `[connections] request_seconds`, or its body did
    /// not arrive within it. Its work may still finish, so a client checks before repeating a
    /// write.
    RequestTimedOut,
    /// Another deployment could not be reached, or did not answer as a deployment does.
    /// `detail` says which.
    DeploymentUnreachable,
    /// Federation does not allow this crossing: a gate is closed to that deployment, this
    /// deployment takes no part in federation, or the account cannot travel. `detail` says
    /// which.
    FederationRefused,
    /// Signing in abroad, or a statement another deployment sent: it is malformed, forged,
    /// expired, already used, or not for this deployment. `detail` says which, and what to do.
    AssertionInvalid,
    /// Signing in abroad: this deployment requires two factors, and the sign-in at home used a
    /// password alone. Sign in at home with a second factor or a passkey first.
    StrongerSignInRequired,
    /// Signing in abroad: an assertion asked for `onlyWhileUsed`, for a deployment the account
    /// no longer uses. A device signing in there to follow the account's other devices stops,
    /// as they did.
    DeploymentLeft,
    /// A plugin of this deployment refused what was about to be saved; `detail` is its reason,
    /// in the reader's language.
    PluginRefused,
    /// A plugin of this deployment that must decide what is about to be saved could not;
    /// `detail` names it. Retrying shortly may succeed.
    PluginUnavailable,
    /// `GET /health/ready`: this server cannot reach a service it needs. `detail` names which.
    NotReady,
    /// The identity provider is unknown, removed, or turned off. Read `GET /auth/methods` again
    /// for those offered.
    IdentityProviderUnavailable,
    /// An identity provider could not be reached, or did not answer as one does. `detail` says
    /// which, and who can fix it.
    IdentityProviderUnreachable,
    /// Signing in at the identity provider did not succeed, or what it said did not verify.
    /// `detail` says why.
    IdentityProviderFailed,
    /// The identity provider flow is unknown, expired, or already used. Start again.
    IdentityProviderFlowExpired,
    /// The identity at the provider is linked to another account. Sign in to that one, or unlink
    /// it there first.
    IdentityTaken,
    /// Removing this would leave the account no way to sign in: add a password, a passkey, or
    /// another identity provider first.
    LastSignInMethod,
    /// Something failed on the server. Retrying later may succeed.
    Internal,
}

impl ProblemCode {
    fn default_status(self) -> StatusCode {
        match self {
            ProblemCode::BadRequest | ProblemCode::Validation => StatusCode::BAD_REQUEST,
            ProblemCode::Unauthorized
            | ProblemCode::InvalidCredentials
            | ProblemCode::InvalidToken
            | ProblemCode::DeviceCredentialRequired => StatusCode::UNAUTHORIZED,
            ProblemCode::Forbidden
            | ProblemCode::OldPasswordIncorrect
            | ProblemCode::VerificationFailed
            | ProblemCode::ReauthenticationRequired
            | ProblemCode::TwoFactorEnrollmentRequired
            | ProblemCode::EmailVerificationRequired
            | ProblemCode::RegistrationInviteRequired
            | ProblemCode::RegistrationInviteInvalid
            | ProblemCode::AdminRequired
            | ProblemCode::Blocked
            | ProblemCode::Banned
            | ProblemCode::DeploymentBanned => StatusCode::FORBIDDEN,
            ProblemCode::TooManyAttempts
            | ProblemCode::RateLimited
            | ProblemCode::UploadQuotaExceeded
            | ProblemCode::ChannelBusy => StatusCode::TOO_MANY_REQUESTS,
            ProblemCode::PasskeyRejected
            | ProblemCode::PasskeyUnknown
            | ProblemCode::DeviceChallengeInvalid => StatusCode::BAD_REQUEST,
            ProblemCode::PasskeysUnavailable => StatusCode::NOT_FOUND,
            ProblemCode::PasswordResetUnavailable | ProblemCode::PasswordResetExpired => {
                StatusCode::NOT_FOUND
            }
            ProblemCode::DeviceLinkExpired => StatusCode::NOT_FOUND,
            ProblemCode::DeviceLinkUsed => StatusCode::CONFLICT,
            ProblemCode::DeviceLinkCodeUnknown => StatusCode::NOT_FOUND,
            ProblemCode::NotFound => StatusCode::NOT_FOUND,
            ProblemCode::Conflict
            | ProblemCode::PollClosed
            | ProblemCode::UsernameTaken
            | ProblemCode::CustomEmojiNameTaken
            | ProblemCode::InviteCodeTaken
            | ProblemCode::AlreadyReported
            | ProblemCode::LastSecondFactor
            | ProblemCode::DeploymentLeft => StatusCode::CONFLICT,
            ProblemCode::PasswordRequirementsNotMet => StatusCode::UNPROCESSABLE_ENTITY,
            ProblemCode::ServerBusy | ProblemCode::RequestTimedOut => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            ProblemCode::DeploymentUnreachable => StatusCode::BAD_GATEWAY,
            ProblemCode::FederationRefused | ProblemCode::StrongerSignInRequired => {
                StatusCode::FORBIDDEN
            }
            ProblemCode::AssertionInvalid => StatusCode::UNAUTHORIZED,
            ProblemCode::PluginRefused => StatusCode::UNPROCESSABLE_ENTITY,
            ProblemCode::PluginUnavailable | ProblemCode::NotReady => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            ProblemCode::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            ProblemCode::IdentityProviderUnavailable | ProblemCode::IdentityProviderFlowExpired => {
                StatusCode::NOT_FOUND
            }
            ProblemCode::IdentityProviderUnreachable => StatusCode::BAD_GATEWAY,
            ProblemCode::IdentityProviderFailed => StatusCode::UNAUTHORIZED,
            ProblemCode::IdentityTaken | ProblemCode::LastSignInMethod => StatusCode::CONFLICT,
        }
    }

    fn title(self) -> Cow<'static, str> {
        match self {
            ProblemCode::BadRequest => t!("problemBadRequest"),
            ProblemCode::Validation => t!("problemValidation"),
            ProblemCode::Unauthorized => t!("problemUnauthorized"),
            ProblemCode::Forbidden => t!("problemForbidden"),
            ProblemCode::NotFound => t!("problemNotFound"),
            ProblemCode::Conflict => t!("problemConflict"),
            ProblemCode::PollClosed => t!("problemPollClosed"),
            ProblemCode::InvalidCredentials => t!("problemInvalidCredentials"),
            ProblemCode::InvalidToken => t!("problemInvalidToken"),
            ProblemCode::VerificationFailed => t!("problemVerificationFailed"),
            ProblemCode::ReauthenticationRequired => t!("problemReauthenticationRequired"),
            ProblemCode::TwoFactorEnrollmentRequired => t!("problemTwoFactorEnrollmentRequired"),
            ProblemCode::EmailVerificationRequired => t!("problemEmailVerificationRequired"),
            ProblemCode::PasswordResetUnavailable => t!("problemPasswordResetUnavailable"),
            ProblemCode::PasswordResetExpired => t!("problemPasswordResetExpired"),
            ProblemCode::TooManyAttempts => t!("problemTooManyAttempts"),
            ProblemCode::RateLimited => t!("problemRateLimited"),
            ProblemCode::DeviceCredentialRequired => t!("problemDeviceCredentialRequired"),
            ProblemCode::DeviceChallengeInvalid => t!("problemDeviceChallengeInvalid"),
            ProblemCode::ChannelBusy => t!("problemChannelBusy"),
            ProblemCode::UploadQuotaExceeded => t!("problemUploadQuotaExceeded"),
            ProblemCode::LastSecondFactor => t!("problemLastSecondFactor"),
            ProblemCode::PasskeyRejected => t!("problemPasskeyRejected"),
            ProblemCode::PasskeyUnknown => t!("problemPasskeyUnknown"),
            ProblemCode::PasskeysUnavailable => t!("problemPasskeysUnavailable"),
            ProblemCode::DeviceLinkExpired => t!("problemDeviceLinkExpired"),
            ProblemCode::DeviceLinkUsed => t!("problemDeviceLinkUsed"),
            ProblemCode::DeviceLinkCodeUnknown => t!("problemDeviceLinkCodeUnknown"),
            ProblemCode::UsernameTaken => t!("usernameAlreadyTaken"),
            ProblemCode::CustomEmojiNameTaken => t!("customEmojiNameTaken"),
            ProblemCode::InviteCodeTaken => t!("problemInviteCodeTaken"),
            ProblemCode::RegistrationInviteRequired => t!("problemRegistrationInviteRequired"),
            ProblemCode::RegistrationInviteInvalid => t!("problemRegistrationInviteInvalid"),
            ProblemCode::AdminRequired => t!("problemAdminRequired"),
            ProblemCode::Blocked => t!("problemBlocked"),
            ProblemCode::Banned => t!("problemBanned"),
            ProblemCode::DeploymentBanned => t!("problemDeploymentBanned"),
            ProblemCode::AlreadyReported => t!("problemAlreadyReported"),
            ProblemCode::OldPasswordIncorrect => t!("problemOldPasswordIncorrect"),
            ProblemCode::PasswordRequirementsNotMet => t!("problemPasswordRequirementsNotMet"),
            ProblemCode::ServerBusy => t!("problemServerBusy"),
            ProblemCode::RequestTimedOut => t!("problemRequestTimedOut"),
            ProblemCode::DeploymentUnreachable => t!("problemDeploymentUnreachable"),
            ProblemCode::FederationRefused => t!("problemFederationRefused"),
            ProblemCode::AssertionInvalid => t!("problemAssertionInvalid"),
            ProblemCode::StrongerSignInRequired => t!("problemStrongerSignInRequired"),
            ProblemCode::DeploymentLeft => t!("problemDeploymentLeft"),
            ProblemCode::PluginRefused => t!("problemPluginRefused"),
            ProblemCode::PluginUnavailable => t!("problemPluginUnavailable"),
            ProblemCode::NotReady => t!("problemNotReady"),
            ProblemCode::Internal => t!("tryAgainLater"),
            ProblemCode::IdentityProviderUnavailable => t!("problemIdentityProviderUnavailable"),
            ProblemCode::IdentityProviderUnreachable => t!("problemIdentityProviderUnreachable"),
            ProblemCode::IdentityProviderFailed => t!("problemIdentityProviderFailed"),
            ProblemCode::IdentityProviderFlowExpired => t!("problemIdentityProviderFlowExpired"),
            ProblemCode::IdentityTaken => t!("problemIdentityTaken"),
            ProblemCode::LastSignInMethod => t!("problemLastSignInMethod"),
        }
    }
}

/// RFC 9457 Problem Details body. Served with `Content-Type: application/problem+json`.
#[aspen_wire::sent]
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    /// What went wrong, for a client to branch on; unlike `title` and `detail`, never localized.
    pub code: ProblemCode,
    /// Localized one-line summary of the problem class.
    pub title: Cow<'static, str>,
    /// The HTTP status code of the response carrying this body.
    #[schema(minimum = 400, maximum = 599)]
    pub status: u16,
    /// Localized explanation specific to this occurrence, when the server has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Cow<'static, str>>,
    /// Set only when `code` is `passwordRequirementsNotMet`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requirement: Option<PasswordRequirement>,
}

#[derive(Debug, Clone)]
pub struct ApiError {
    status: StatusCode,
    problem: Problem,
    /// Sent as `Retry-After`, in whole seconds rounded up.
    retry_after: Option<std::time::Duration>,
}

impl ApiError {
    pub fn new(code: ProblemCode) -> Self {
        let status = code.default_status();
        Self {
            status,
            problem: Problem {
                code,
                title: code.title(),
                status: status.as_u16(),
                detail: None,
                requirement: None,
            },
            retry_after: None,
        }
    }

    pub fn with_retry_after(mut self, retry_after: std::time::Duration) -> Self {
        self.retry_after = Some(retry_after);
        self
    }

    pub fn with_detail(mut self, detail: impl Into<Cow<'static, str>>) -> Self {
        self.problem.detail = Some(detail.into());
        self
    }

    /// `passwordRequirementsNotMet`, naming the rule the password broke and saying what it is.
    pub fn password_requirement(requirement: PasswordRequirement) -> Self {
        let detail = match requirement {
            PasswordRequirement::Length => {
                t!("passwordTooShort", min = app::login::PASSWORD_MIN_LENGTH)
            }
            PasswordRequirement::MaxLength => {
                t!("passwordTooLong", max = app::login::PASSWORD_MAX_BYTES)
            }
        };
        let mut e = Self::new(ProblemCode::PasswordRequirementsNotMet).with_detail(detail);
        e.problem.requirement = Some(requirement);
        e
    }
}

/// Whether PostgreSQL's message refuses text it cannot store: `invalid byte sequence for
/// encoding` (SQLSTATE 22021, a NUL in text) or `unsupported Unicode escape sequence` (22P05, a
/// `\u0000` in JSON). The messages are PostgreSQL's English ones, which a server set to report
/// in another language does not give; such a refusal then answers `internal`.
fn unstorable_text(message: &str) -> bool {
    message.starts_with("invalid byte sequence for encoding")
        || message.starts_with("unsupported Unicode escape sequence")
}

/// The unique indexes whose violations handlers answer by name, as PostgreSQL names them in
/// the violation.
pub(crate) mod unique {
    /// A local account's name (`"user"`), whatever its case.
    pub const USERNAME: &str = "user_name_key";
    /// An invite's code.
    pub const INVITE_CODE: &str = "invite_pkey";
    /// A person's membership of a community.
    pub const MEMBERSHIP: &str = "community_user_pkey";
    /// One person's reaction with one emoji to a message.
    pub const REACTION: &str = "react_pkey";
    /// A custom emoji's name within its community, whatever its case.
    pub const CUSTOM_EMOJI_NAME: &str = "custom_emoji_name_key";
}

/// Whether `error` is the violation of the unique index named `index` (one of [`unique`]'s),
/// and of no other: a write that can violate several is answered for the one it did.
pub(crate) fn violates(error: &app::Error, index: &str) -> bool {
    matches!(
        error,
        app::Error::Diesel(diesel::result::Error::DatabaseError(
            DatabaseErrorKind::UniqueViolation,
            info,
        )) if info.constraint_name() == Some(index)
    )
}

/// How long a client told `serverBusy` waits before trying again.
const BUSY_RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

impl From<app::Error> for ApiError {
    fn from(e: app::Error) -> Self {
        match e {
            app::Error::Diesel(diesel::result::Error::NotFound) => Self::new(ProblemCode::NotFound),
            app::Error::Diesel(diesel::result::Error::DatabaseError(
                DatabaseErrorKind::UniqueViolation,
                _,
            )) => Self::new(ProblemCode::Conflict),
            // Text PostgreSQL cannot store (U+0000, which the extractors refuse, reaching it
            // another way): the request's fault, not the server's. PostgreSQL names each case
            // by its SQLSTATE, which diesel does not pass on: both arrive as `Unknown`, told
            // apart only by their messages.
            app::Error::Diesel(diesel::result::Error::DatabaseError(
                DatabaseErrorKind::Unknown,
                ref info,
            )) if unstorable_text(info.message()) => {
                Self::new(ProblemCode::Validation).with_detail(t!("textHasNul"))
            }
            app::Error::Validation(reason) => {
                Self::new(ProblemCode::Validation).with_detail(reason)
            }
            app::Error::PasswordRequirement(requirement) => Self::password_requirement(requirement),
            app::Error::Unauthorized => Self::new(ProblemCode::Forbidden),
            app::Error::Forbidden(reason) => Self::new(ProblemCode::Forbidden).with_detail(reason),
            app::Error::Unauthenticated => Self::new(ProblemCode::Unauthorized),
            app::Error::Conflict(reason) => Self::new(ProblemCode::Conflict).with_detail(reason),
            app::Error::VerificationFailed => Self::new(ProblemCode::VerificationFailed),
            app::Error::ReauthenticationRequired => {
                Self::new(ProblemCode::ReauthenticationRequired)
            }
            app::Error::TooManyAttempts => Self::new(ProblemCode::TooManyAttempts),
            app::Error::PasswordResetUnavailable(reason) => {
                Self::new(ProblemCode::PasswordResetUnavailable).with_detail(reason)
            }
            app::Error::PasswordResetExpired => Self::new(ProblemCode::PasswordResetExpired)
                .with_detail(t!("passwordResetExpiredDetail")),
            app::Error::LastSecondFactor => Self::new(ProblemCode::LastSecondFactor),
            app::Error::IdentityProviderUnavailable => {
                Self::new(ProblemCode::IdentityProviderUnavailable)
                    .with_detail(t!("identityProviderUnavailableDetail"))
            }
            app::Error::IdentityProviderUnreachable(detail) => {
                Self::new(ProblemCode::IdentityProviderUnreachable).with_detail(detail)
            }
            app::Error::IdentityProviderFailed(detail) => {
                Self::new(ProblemCode::IdentityProviderFailed).with_detail(detail)
            }
            app::Error::IdentityProviderFlowExpired => {
                Self::new(ProblemCode::IdentityProviderFlowExpired)
                    .with_detail(t!("identityProviderFlowExpiredDetail"))
            }
            app::Error::IdentityTaken => Self::new(ProblemCode::IdentityTaken),
            app::Error::LastSignInMethod => Self::new(ProblemCode::LastSignInMethod),
            app::Error::InvalidTicket => Self::new(ProblemCode::InvalidToken),
            app::Error::DeviceLinkExpired => {
                Self::new(ProblemCode::DeviceLinkExpired).with_detail(t!("deviceLinkExpiredDetail"))
            }
            app::Error::DeviceLinkUsed => {
                Self::new(ProblemCode::DeviceLinkUsed).with_detail(t!("deviceLinkUsedDetail"))
            }
            app::Error::DeviceLinkCodeUnknown => Self::new(ProblemCode::DeviceLinkCodeUnknown)
                .with_detail(t!("deviceLinkCodeUnknownDetail")),
            app::Error::PasskeysUnavailable => Self::new(ProblemCode::PasskeysUnavailable),
            app::Error::PasskeyRejected(reason) => {
                tracing::debug!(reason, "passkey rejected");
                Self::new(ProblemCode::PasskeyRejected)
            }
            app::Error::PasskeyUnknown => {
                Self::new(ProblemCode::PasskeyUnknown).with_detail(t!("passkeyUnknownDetail"))
            }
            app::Error::PollClosed => Self::new(ProblemCode::PollClosed),
            app::Error::RegistrationInviteRequired => {
                Self::new(ProblemCode::RegistrationInviteRequired)
            }
            app::Error::RegistrationInviteInvalid => {
                Self::new(ProblemCode::RegistrationInviteInvalid)
            }
            app::Error::AdminRequired => Self::new(ProblemCode::AdminRequired),
            app::Error::Blocked => Self::new(ProblemCode::Blocked),
            app::Error::Banned { reason } => {
                Self::new(ProblemCode::Banned).with_detail(match reason {
                    Some(reason) => t!("bannedWithReason", reason = reason),
                    None => t!("bannedNoReason"),
                })
            }
            app::Error::DeploymentBanned { reason, until } => {
                let until = until.map(|until| until.format("%Y-%m-%d %H:%M UTC").to_string());
                Self::new(ProblemCode::DeploymentBanned).with_detail(match (reason, until) {
                    (Some(reason), Some(until)) => {
                        t!(
                            "deploymentBannedUntilWithReason",
                            until = until,
                            reason = reason
                        )
                    }
                    (Some(reason), None) => t!("deploymentBannedWithReason", reason = reason),
                    (None, Some(until)) => t!("deploymentBannedUntil", until = until),
                    (None, None) => t!("deploymentBannedNoReason"),
                })
            }
            app::Error::AlreadyReported => Self::new(ProblemCode::AlreadyReported),
            app::Error::DeploymentUnreachable(detail) => {
                Self::new(ProblemCode::DeploymentUnreachable).with_detail(detail)
            }
            app::Error::FederationRefused(detail) => {
                Self::new(ProblemCode::FederationRefused).with_detail(detail)
            }
            app::Error::AssertionInvalid(reason) => {
                Self::new(ProblemCode::AssertionInvalid).with_detail(reason)
            }
            app::Error::StrongerSignInRequired => Self::new(ProblemCode::StrongerSignInRequired),
            app::Error::DeploymentLeft(detail) => {
                Self::new(ProblemCode::DeploymentLeft).with_detail(detail)
            }
            app::Error::PluginRefused(detail) => {
                Self::new(ProblemCode::PluginRefused).with_detail(detail)
            }
            app::Error::PluginUnavailable(detail) => {
                Self::new(ProblemCode::PluginUnavailable).with_detail(detail)
            }
            app::Error::ChannelBusy(detail) => Self::new(ProblemCode::ChannelBusy)
                .with_detail(detail)
                .with_retry_after(app::mana::queue::BUSY_RETRY),
            app::Error::UploadQuotaExceeded {
                detail,
                retry_after,
            } => {
                let problem = Self::new(ProblemCode::UploadQuotaExceeded).with_detail(detail);
                match retry_after {
                    Some(wait) => problem.with_retry_after(wait),
                    None => problem,
                }
            }
            app::Error::Busy => {
                Self::new(ProblemCode::ServerBusy).with_retry_after(BUSY_RETRY_AFTER)
            }
            // Nothing the request wrote was kept: its transaction rolls back without the
            // stream's acknowledgement.
            app::Error::Bus(e @ app::bus::Error::Unavailable(_)) => {
                tracing::warn!(error = e.to_string(), "NATS did not take an event");
                Self::new(ProblemCode::ServerBusy).with_retry_after(BUSY_RETRY_AFTER)
            }
            app::Error::Deadpool(
                diesel_async::pooled_connection::deadpool::PoolError::Timeout(_),
            ) => {
                tracing::warn!(
                    "no database connection came free within database_pool_wait_seconds"
                );
                Self::new(ProblemCode::ServerBusy).with_retry_after(BUSY_RETRY_AFTER)
            }
            other => {
                error!(error = other.to_string(), "request failed");
                Self::new(ProblemCode::Internal)
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (
            self.status,
            [(CONTENT_TYPE, PROBLEM_JSON)],
            axum::Json(self.problem),
        )
            .into_response();
        if let Some(retry_after) = self.retry_after {
            let seconds = retry_after.as_millis().div_ceil(1000).max(1);
            response.headers_mut().insert(
                axum::http::header::RETRY_AFTER,
                axum::http::HeaderValue::from(u64::try_from(seconds).unwrap_or(u64::MAX)),
            );
        }
        response
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::result::DatabaseErrorInformation;

    struct Violation(Option<&'static str>);

    impl DatabaseErrorInformation for Violation {
        fn message(&self) -> &str {
            "duplicate key value violates unique constraint"
        }
        fn details(&self) -> Option<&str> {
            None
        }
        fn hint(&self) -> Option<&str> {
            None
        }
        fn table_name(&self) -> Option<&str> {
            None
        }
        fn column_name(&self) -> Option<&str> {
            None
        }
        fn constraint_name(&self) -> Option<&str> {
            self.0
        }
        fn statement_position(&self) -> Option<i32> {
            None
        }
    }

    fn violation(kind: DatabaseErrorKind, index: Option<&'static str>) -> app::Error {
        app::Error::Diesel(diesel::result::Error::DatabaseError(
            kind,
            Box::new(Violation(index)),
        ))
    }

    #[test]
    fn a_violation_is_answered_only_for_the_index_it_names() {
        let unique_violation = |index| violation(DatabaseErrorKind::UniqueViolation, index);
        assert!(violates(
            &unique_violation(Some(unique::USERNAME)),
            unique::USERNAME
        ));
        assert!(!violates(
            &unique_violation(Some("user_email_pkey")),
            unique::USERNAME
        ));
        assert!(!violates(&unique_violation(None), unique::USERNAME));
        assert!(!violates(
            &violation(
                DatabaseErrorKind::ForeignKeyViolation,
                Some(unique::USERNAME)
            ),
            unique::USERNAME
        ));
        // Any other unique violation is still a conflict, never `usernameTaken`.
        let problem = crate::user::username_taken(unique_violation(Some("user_email_pkey")));
        assert_eq!(problem.problem.code, ProblemCode::Conflict);
    }

    /// A stream that did not take an event (a NATS cluster electing its leader) is a moment's
    /// refusal, answered `serverBusy` with when to try again; any other failure of the bus is
    /// `internal`.
    #[test]
    fn a_stream_that_did_not_take_an_event_is_server_busy() {
        let unavailable = ApiError::from(app::Error::Bus(app::bus::Error::Unavailable(
            "no responders".into(),
        )));
        assert_eq!(unavailable.problem.code, ProblemCode::ServerBusy);
        assert_eq!(unavailable.retry_after, Some(BUSY_RETRY_AFTER));
        let failed = ApiError::from(app::Error::Bus(app::bus::Error::NoSuchStream(
            "events".into(),
        )));
        assert_eq!(failed.problem.code, ProblemCode::Internal);
    }

    /// The operator guide's troubleshooting index (`docs/operators/troubleshooting/index.md`) is
    /// where an operator looks a code up, so every code is in its table, pointing at a page that
    /// explains it, or among the codes that need no operator, and it names no code there is not.
    #[test]
    fn every_code_is_in_the_operator_guide() {
        use std::collections::BTreeSet;
        use std::path::Path;
        use strum::VariantArray;

        let guide =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/operators/troubleshooting");
        let read = |page: &str| {
            std::fs::read_to_string(guide.join(page))
                .unwrap_or_else(|e| panic!("troubleshooting/{page}: {e}"))
        };
        let index = read("index.md");
        let section = |heading: &str| -> &str {
            let start = index
                .find(&format!("\n## {heading}\n"))
                .unwrap_or_else(|| panic!("troubleshooting/index.md has no `## {heading}`"));
            let rest = &index[start + heading.len() + 5..];
            &rest[..rest.find("\n## ").unwrap_or(rest.len())]
        };
        let codes: BTreeSet<String> = ProblemCode::VARIANTS
            .iter()
            .map(|code| {
                serde_json::to_value(code)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();

        let mut listed = BTreeSet::new();
        for row in section("Every error code")
            .lines()
            .filter(|l| l.starts_with("| `"))
        {
            let cells: Vec<&str> = row.trim_matches('|').split('|').map(str::trim).collect();
            let [code, link] = cells[..] else {
                panic!("troubleshooting/index.md: the row `{row}` is not a code and a link");
            };
            let code = code.trim_matches('`');
            assert!(
                listed.insert(code.to_owned()),
                "troubleshooting/index.md lists `{code}` twice"
            );
            let target = link
                .split_once("](")
                .and_then(|(_, rest)| rest.strip_suffix(')'))
                .unwrap_or_else(|| {
                    panic!("troubleshooting/index.md: `{code}` points at no page: {link}")
                });
            let (page, anchor) = target.split_once('#').unwrap_or((target, ""));
            let text = if page.is_empty() {
                index.clone()
            } else {
                read(page)
            };
            assert!(
                text.contains(&format!("`{code}`")),
                "troubleshooting/index.md points `{code}` at {target}, which never names it: explain it there"
            );
            if !anchor.is_empty() {
                assert!(
                    text.lines()
                        .filter(|l| l.starts_with('#'))
                        .any(|h| slug(h.trim_start_matches('#')) == anchor),
                    "troubleshooting/index.md points `{code}` at {target}, which has no heading `#{anchor}`"
                );
            }
        }
        for code in section("Codes that need no operator")
            .split('`')
            .skip(1)
            .step_by(2)
        {
            assert!(
                listed.insert(code.to_owned()),
                "troubleshooting/index.md lists `{code}` twice"
            );
        }
        let unlisted: Vec<_> = codes.difference(&listed).collect();
        assert!(
            unlisted.is_empty(),
            "ProblemCode {unlisted:?} are not in docs/operators/troubleshooting/index.md: add each to \
             Every error code, pointing at where it is explained, or to the codes that need no operator"
        );
        let unknown: Vec<_> = listed.difference(&codes).collect();
        assert!(
            unknown.is_empty(),
            "docs/operators/troubleshooting/index.md lists {unknown:?}, which are no ProblemCode: take them out"
        );
    }

    /// The anchor GitHub gives a Markdown heading.
    fn slug(heading: &str) -> String {
        heading
            .trim()
            .to_lowercase()
            .chars()
            .filter_map(|c| match c {
                ' ' => Some('-'),
                c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
                _ => None,
            })
            .collect()
    }
}
