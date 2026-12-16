//! The links invites are shared by, and how long an invite is made to last (`shareLinks.ts`,
//! `inviteCode.ts`, `InviteDialog.tsx`).

use crate::safe_url::URI_COMPONENT;
use aspen_wire::UserId;
use aspen_wire::message_enum::Invite;
use chrono::{DateTime, Utc};
use percent_encoding::utf8_percent_encode;

/// The scheme the desktop and mobile apps open, for links when the web client's address is
/// unknown.
pub const APP_LINK_BASE: &str = "aspen://app";

/// Where links to share are made under (`shareUrl`): the deployment's web client
/// (`webClientUrl`), which opens on any device; where its profile could not be read, the web
/// client serving the page, in a browser (`page`); or else an `aspen:` link, which opens only
/// where Aspen is installed.
pub fn share_base(web_client_url: Option<String>, page: Option<String>) -> String {
    web_client_url
        .or(page)
        .unwrap_or_else(|| APP_LINK_BASE.to_owned())
}

/// The route an invite is shared as (`invitePath`): `domain`, the deployment's name among
/// deployments, is named with `?at=` when it takes part in federation, so a reader whose home is
/// elsewhere is sent here.
pub fn invite_path(code: &str, domain: Option<&str>) -> String {
    let code = utf8_percent_encode(code, URI_COMPONENT);
    match domain {
        // A port's colon is left as it is, as the TypeScript client leaves it.
        Some(domain) => format!(
            "/invite/{code}?at={}",
            utf8_percent_encode(domain, URI_COMPONENT)
                .to_string()
                .replace("%3A", ":")
        ),
        None => format!("/invite/{code}"),
    }
}

/// The route a registration invite is shared as (`registrationPath`): the registration page, the
/// code filled in.
pub fn registration_path(code: &str) -> String {
    format!(
        "/register?invite={}",
        utf8_percent_encode(code, URI_COMPONENT)
    )
}

/// The links a community's invites are shared by, once the deployment has said where its web
/// client is and its name among deployments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteLinks {
    pub base: String,
    pub domain: Option<String>,
}

impl InviteLinks {
    /// The link that opens the invite `code`.
    pub fn link(&self, code: &str) -> String {
        self.base.clone() + &invite_path(code, self.domain.as_deref())
    }
}

/// How long a new invite lasts, or how much longer one changed lasts, counted from when it is
/// chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteLifetime {
    Never,
    Hour,
    Day,
    Week,
}

impl InviteLifetime {
    pub const ALL: [InviteLifetime; 4] = [
        InviteLifetime::Never,
        InviteLifetime::Hour,
        InviteLifetime::Day,
        InviteLifetime::Week,
    ];

    /// How long an invite given this lifetime lasts, in seconds; `None` for never.
    pub fn seconds(self) -> Option<i32> {
        const HOUR: i32 = 60 * 60;
        match self {
            InviteLifetime::Never => None,
            InviteLifetime::Hour => Some(HOUR),
            InviteLifetime::Day => Some(24 * HOUR),
            InviteLifetime::Week => Some(7 * 24 * HOUR),
        }
    }

    /// When an invite given this lifetime at `now_ms` (the deployment's clock, which judges it)
    /// ends; `None` for never.
    pub fn ends(self, now_ms: i64) -> Option<DateTime<Utc>> {
        const HOUR_MS: i64 = 60 * 60 * 1000;
        let lasts = match self {
            InviteLifetime::Never => return None,
            InviteLifetime::Hour => HOUR_MS,
            InviteLifetime::Day => 24 * HOUR_MS,
            InviteLifetime::Week => 7 * 24 * HOUR_MS,
        };
        DateTime::from_timestamp_millis(now_ms + lasts)
    }
}

/// What an invite's list row says of its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteEnd {
    Never,
    Expired,
    /// It ends at this moment, in milliseconds.
    On(i64),
}

impl InviteEnd {
    /// `invite`'s end as of `opened_ms`, when its list was opened, on the deployment's clock: a
    /// label, not a timer, as the TypeScript client's is.
    pub fn of(invite: &Invite, opened_ms: i64) -> InviteEnd {
        match invite.expires_at {
            None => InviteEnd::Never,
            Some(ends) if ends.timestamp_millis() < opened_ms => InviteEnd::Expired,
            Some(ends) => InviteEnd::On(ends.timestamp_millis()),
        }
    }
}

/// Whether the caller may change and revoke `invite`: any with Manage invites, and their own.
pub fn revocable(invite: &Invite, me: Option<UserId>, manage_invites: bool) -> bool {
    manage_invites || Some(invite.created_by) == me
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_under_the_web_client_then_the_page_then_the_app() {
        let page = || Some("https://page.example".to_owned());
        assert_eq!(
            share_base(Some("https://chat.example".into()), page()),
            "https://chat.example"
        );
        assert_eq!(share_base(None, page()), "https://page.example");
        assert_eq!(share_base(None, None), "aspen://app");
    }

    #[test]
    fn a_registration_invite_is_the_registration_page_with_its_code() {
        assert_eq!(registration_path("abc"), "/register?invite=abc");
        assert_eq!(registration_path("a b&c"), "/register?invite=a%20b%26c");
    }

    #[test]
    fn an_invite_names_its_deployment_as_the_typescript_client_does() {
        assert_eq!(invite_path("abc", None), "/invite/abc");
        assert_eq!(
            invite_path("a b/c", Some("chat.example:8443")),
            "/invite/a%20b%2Fc?at=chat.example:8443"
        );
        let links = InviteLinks {
            base: "https://chat.example".into(),
            domain: Some("chat.example".into()),
        };
        assert_eq!(
            links.link("Xy9"),
            "https://chat.example/invite/Xy9?at=chat.example"
        );
    }

    #[test]
    fn an_end_is_judged_as_of_the_lists_opening_and_revoking_is_the_maker_s_or_a_manager_s() {
        let (maker, other) = (
            UserId(uuid::Uuid::from_u128(1)),
            UserId(uuid::Uuid::from_u128(2)),
        );
        let invite = |expires_at: serde_json::Value| -> Invite {
            crate::testing::record(
                "invite",
                serde_json::json!({ "expiresAt": expires_at, "createdBy": maker.0.to_string() }),
            )
        };
        let opened = 1_800_000_000_000;
        let at = |ms: i64| serde_json::json!(DateTime::from_timestamp_millis(ms).unwrap());
        assert_eq!(
            InviteEnd::of(&invite(serde_json::Value::Null), opened),
            InviteEnd::Never
        );
        assert_eq!(
            InviteEnd::of(&invite(at(opened - 1)), opened),
            InviteEnd::Expired
        );
        assert_eq!(
            InviteEnd::of(&invite(at(opened)), opened),
            InviteEnd::On(opened)
        );
        let held = invite(serde_json::Value::Null);
        assert!(revocable(&held, Some(maker), false));
        assert!(!revocable(&held, Some(other), false));
        assert!(!revocable(&held, None, false));
        assert!(revocable(&held, Some(other), true));
    }

    #[test]
    fn lifetimes_count_from_the_deployments_now() {
        let now = 1_800_000_000_000;
        assert_eq!(InviteLifetime::Never.ends(now), None);
        let week = InviteLifetime::Week.ends(now).unwrap();
        assert_eq!(week.timestamp_millis() - now, 7 * 24 * 60 * 60 * 1000);
        assert_eq!(
            InviteLifetime::Hour.ends(now).unwrap().timestamp_millis() - now,
            60 * 60 * 1000
        );
    }
}
