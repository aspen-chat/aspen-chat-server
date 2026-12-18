use aspen_client_api::LoginResponse;
use aspen_wire::UserId;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;

/// Credentials a sign-in issued, kept between requests and across restarts, written as the
/// TypeScript client's `Session` is, so either reads what the other kept.
///
/// `refresh_token` lives for about a year and is kept as securely as the platform allows;
/// `session_token` lives for hours and is what every request carries as `Authorization: Bearer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub user_id: UserId,
    pub refresh_token: String,
    pub session_token: String,
    /// RFC 3339, by the deployment's clock.
    pub session_token_expires: String,
    /// The deployment requires a second factor this account has not added. Until it adds one,
    /// the session can do nothing but add one or sign out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub two_factor_enrollment_required: bool,
    /// The deployment requires a verified email address and this account's is not verified.
    /// Until it is, the session can do nothing but verify, change, or resend it, or sign out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub email_verification_required: bool,
    /// The origin of the deployment that issued it, which a [`super::Client`] records in every
    /// session it keeps and is the only deployment it presents the session to
    /// ([`Session::is_from`]). `None` in a session kept before sessions recorded it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
}

/// What a client does with a kept session that records no deployment, one kept before sessions
/// recorded theirs. The TypeScript client's `UnrecordedSession`, written as its names are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UnrecordedSession {
    /// Takes it as the client's own deployment's, where nothing else can have kept one under its
    /// key.
    Adopt,
    /// Drops it, where which deployment issued it cannot be told.
    Forget,
}

/// The origin of `url`, or `None` for what is no web address or has no origin of its own.
fn origin_of(url: &str) -> Option<url::Origin> {
    url::Url::parse(url)
        .ok()
        .map(|url| url.origin())
        .filter(url::Origin::is_tuple)
}

impl Session {
    /// The session a sign-in issued. Whether the account's address still needs verifying is not
    /// in what a sign-in answers: the first request it refuses says so
    /// ([`super::Client::notice_verification_required`]).
    pub fn issued(response: LoginResponse) -> Session {
        let LoginResponse {
            user_id,
            refresh_token,
            session_token,
            session_token_expires,
            two_factor_enrollment_required,
        } = response;
        Session {
            user_id,
            refresh_token,
            session_token,
            session_token_expires: session_token_expires.to_rfc3339(),
            two_factor_enrollment_required,
            email_verification_required: false,
            server: None,
        }
    }

    /// Whether this session, kept for a client of the deployment at `server`, may be presented
    /// to it: the deployment it records having issued it is `server`, compared as origins. One
    /// that records none is decided by `unrecorded`. The TypeScript client's `sessionIsFrom`.
    pub fn is_from(&self, server: &str, unrecorded: UnrecordedSession) -> bool {
        match &self.server {
            None => unrecorded == UnrecordedSession::Adopt,
            Some(recorded) => {
                origin_of(server).is_some_and(|here| origin_of(recorded) == Some(here))
            }
        }
    }

    /// Whether the session token expires within `within_ms` of `now_ms`, both by the
    /// deployment's clock. A time that cannot be read is taken as expired.
    pub fn expires_soon(&self, within_ms: i64, now_ms: i64) -> bool {
        match chrono::DateTime::parse_from_rfc3339(&self.session_token_expires) {
            Ok(expires) => expires.timestamp_millis() - now_ms <= within_ms,
            Err(_) => true,
        }
    }
}

/// Where a deployment's session is kept: the system's keyring in an app, web storage in a
/// browser tab.
pub trait SessionStore {
    fn load(&self) -> Option<Session>;
    fn save(&self, session: &Session);
    fn clear(&self);
}

#[derive(Default)]
pub struct MemorySessionStore(RefCell<Option<Session>>);

impl SessionStore for MemorySessionStore {
    fn load(&self) -> Option<Session> {
        self.0.borrow().clone()
    }

    fn save(&self, session: &Session) {
        *self.0.borrow_mut() = Some(session.clone());
    }

    fn clear(&self) {
        *self.0.borrow_mut() = None;
    }
}
