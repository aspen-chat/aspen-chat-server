//! What the signed-out screens decide: which deployment the app starts on, what its welcome shows
//! while its profile is read, and the welcome's words. The TypeScript client's `startingServer`
//! (`config.ts`), `useDeploymentProfile`, and `DeploymentWelcome`; `client/docs/architecture/
//! sign-in.md` describes the screens.

use crate::i18n::tr;
use crate::net::{normalize_server_url, securely_reached};
use aspen_client_api::{DeploymentProfile, Icon};

/// The deployment the app starts with, before anyone chooses one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartingServer {
    /// The one to use, as an origin.
    Known(String),
    /// None yet: the person is asked for one.
    Ask,
    /// The page the app runs in was opened at an origin it may not reach, which is the only one it
    /// could use, so it says so rather than asking.
    InsecurePage(String),
}

/// The deployment the app starts with. In a browser tab it is always the page's (`page_origin`),
/// since the page is that deployment's and no other could be the answer. Elsewhere it is the one
/// the person entered (`remembered`), and asked for until there is one; a remembered address the
/// app may not reach, such as one remembered over plain HTTP, is none.
pub fn starting_server(
    page_origin: Option<&str>,
    remembered: Option<&str>,
    loopback_plain_text: bool,
) -> StartingServer {
    if let Some(origin) = page_origin {
        return match normalize_server_url(origin, loopback_plain_text) {
            Ok(origin) => StartingServer::Known(origin),
            Err(_) => StartingServer::InsecurePage(origin.to_owned()),
        };
    }
    match remembered.map(|url| normalize_server_url(url, loopback_plain_text)) {
        Some(Ok(origin)) => StartingServer::Known(origin),
        Some(Err(_)) | None => StartingServer::Ask,
    }
}

/// The `id` of the element holding the profile in the head of the page a deployment serves
/// (`api::web_client`; both match `spec/web_client_page.json`).
pub const PROFILE_ELEMENT_ID: &str = "aspen-deployment-profile";

/// The profile the page at `page_origin` was served with, `text` being what its element holds
/// (`embeddedProfile`): `None` for anything but the profile of the deployment whose page it is.
pub fn served_profile(text: &str, page_origin: &str) -> Option<DeploymentProfile> {
    let profile: DeploymentProfile = serde_json::from_str(text).ok()?;
    let origin = |address: &str| url::Url::parse(address).ok().map(|url| url.origin());
    let own = origin(&profile.web_client_url)?;
    (Some(own) == origin(page_origin)).then_some(profile)
}

/// Where a read of a deployment's profile stands.
#[derive(Debug, Clone)]
pub enum ProfileRead {
    /// Not answered yet.
    Reading,
    Read(Box<DeploymentProfile>),
    /// It failed, however it failed: the welcome says nothing more of the deployment than where
    /// it is.
    Failed,
}

/// The side of the icons on the signed-out screens, in pixels, where there is room for them: on a
/// medium screen ([`crate::layout::medium_screen`]). On a smaller one they are half as large, so
/// the forms' buttons stay in view.
pub const ICON_PX: f32 = 256.;

/// The side of the signed-out screens' icons on a screen that is `medium` or not.
pub fn icon_px(medium: bool) -> f32 {
    if medium { ICON_PX } else { ICON_PX / 2. }
}

/// What the welcome shows of a deployment beside its address.
#[derive(Debug, Clone)]
pub struct ShownProfile {
    /// `None` gives the general welcome.
    pub display_name: Option<String>,
    /// `None` shows Aspen's icon.
    pub icon: Option<Icon>,
}

impl From<&DeploymentProfile> for ShownProfile {
    fn from(profile: &DeploymentProfile) -> ShownProfile {
        ShownProfile {
            display_name: profile.display_name.clone(),
            icon: profile.icon.clone(),
        }
    }
}

/// What the welcome shows of the deployment, `read` being this screen's read of its profile and
/// `last_read` the profile last read from that server: the read once it answers; until then
/// what was last read; and on a failed read, what was last read or else nothing beyond the
/// address. `None` while the read is pending with nothing read before, when the welcome waits
/// rather than showing the general welcome and then the deployment's own.
pub fn shown_profile(
    read: &ProfileRead,
    last_read: Option<&DeploymentProfile>,
) -> Option<ShownProfile> {
    match read {
        ProfileRead::Read(profile) => Some(profile.as_ref().into()),
        ProfileRead::Reading => last_read.map(ShownProfile::from),
        ProfileRead::Failed => Some(last_read.map_or(
            ShownProfile {
                display_name: None,
                icon: None,
            },
            ShownProfile::from,
        )),
    }
}

/// The welcome naming the deployment, or the general one when it has no name.
pub fn welcome_text(display_name: Option<&str>) -> String {
    match display_name {
        Some(name) => tr::welcome_named(name),
        None => tr::welcome_unnamed(),
    }
}

/// The address a file a deployment serves (a picture, an icon) is loaded from: `https:`, or
/// `http:` at this machine's own addresses where `loopback_plain_text` allows, and `None` for
/// anything else, a relative address included, since any deployment writes these and none is
/// trusted to name a scheme that is safe here. The TypeScript client's `mediaUrl`.
pub fn media_url(url: &str, loopback_plain_text: bool) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    (matches!(parsed.scheme(), "https" | "http") && securely_reached(&parsed, loopback_plain_text))
        .then(|| parsed.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n;

    fn profile(name: Option<&str>, icon: bool) -> DeploymentProfile {
        serde_json::from_value(serde_json::json!({
            "displayName": name,
            "icon": icon.then(|| serde_json::json!({
                "id": "0190f0a0-0000-7000-8000-000000000001",
                "mimeType": "image/webp",
                "downloadUrl": "https://media.example.org/i",
            })),
            "webClientUrl": "https://chat.example.org",
            "limits": aspen_wire::limits::LIMITS,
        }))
        .unwrap()
    }

    #[test]
    fn a_browser_tab_starts_on_its_page_and_never_asks() {
        assert_eq!(
            starting_server(
                Some("https://chat.example.org"),
                Some("https://other.example.org"),
                false
            ),
            StartingServer::Known("https://chat.example.org".into())
        );
        assert_eq!(
            starting_server(Some("http://chat.example.org"), None, true),
            StartingServer::InsecurePage("http://chat.example.org".into())
        );
        assert_eq!(
            starting_server(Some("http://localhost:5173"), None, false),
            StartingServer::InsecurePage("http://localhost:5173".into())
        );
        assert_eq!(
            starting_server(Some("http://localhost:5173"), None, true),
            StartingServer::Known("http://localhost:5173".into())
        );
    }

    #[test]
    fn an_app_starts_on_the_server_entered_and_asks_until_there_is_one() {
        assert_eq!(starting_server(None, None, false), StartingServer::Ask);
        assert_eq!(
            starting_server(None, Some("https://chat.example.org"), false),
            StartingServer::Known("https://chat.example.org".into())
        );
        assert_eq!(
            starting_server(None, Some("http://chat.example.org"), true),
            StartingServer::Ask
        );
        assert_eq!(
            starting_server(None, Some("not an address"), false),
            StartingServer::Ask
        );
    }

    #[test]
    fn icons_are_as_large_as_the_typescript_clients() {
        let source = include_str!("../../../packages/app/src/features/auth/AspenIcon.tsx");
        let declaration = format!("export const ICON_PX = {ICON_PX};");
        assert!(
            source.lines().any(|line| line == declaration),
            "AspenIcon.tsx no longer declares {declaration}"
        );
        assert_eq!(icon_px(false), 128.);
    }

    #[test]
    fn a_page_is_served_with_its_own_deployments_profile_or_none() {
        let spec: serde_json::Value =
            serde_json::from_str(include_str!("../../../../spec/web_client_page.json")).unwrap();
        assert_eq!(spec["profileElementId"], PROFILE_ELEMENT_ID);

        let text = serde_json::to_string(&profile(Some("Gardeners"), true)).unwrap();
        let served = served_profile(&text, "https://chat.example.org").expect("its own");
        assert_eq!(served.display_name.as_deref(), Some("Gardeners"));
        for (text, origin) in [
            (&*text, "https://other.example.org"),
            (&*text, "http://chat.example.org"),
            ("", "https://chat.example.org"),
            ("null", "https://chat.example.org"),
            (
                r#"{"webClientUrl":"https://chat.example.org"}"#,
                "not an address",
            ),
        ] {
            assert!(served_profile(text, origin).is_none(), "{text} at {origin}");
        }
    }

    #[test]
    fn the_welcome_waits_only_while_nothing_is_known() {
        let last = profile(Some("Gardeners"), true);
        let fresh = profile(Some("Growers"), false);
        // The name, and where the icon is read from.
        let seen = |read: ProfileRead, last: Option<&DeploymentProfile>| {
            shown_profile(&read, last)
                .map(|shown| (shown.display_name, shown.icon.map(|icon| icon.download_url)))
        };
        let gardeners = Some((
            Some("Gardeners".to_owned()),
            Some("https://media.example.org/i".to_owned()),
        ));
        assert_eq!(seen(ProfileRead::Reading, None), None);
        assert_eq!(seen(ProfileRead::Reading, Some(&last)), gardeners);
        assert_eq!(
            seen(ProfileRead::Read(Box::new(fresh.clone())), Some(&last)),
            Some((Some("Growers".to_owned()), None))
        );
        assert_eq!(seen(ProfileRead::Failed, Some(&last)), gardeners);
        assert_eq!(seen(ProfileRead::Failed, None), Some((None, None)));
    }

    #[test]
    fn the_welcome_names_the_deployment_or_welcomes_in_general() {
        i18n::show(i18n::resolve("en", &[]));
        assert_eq!(
            welcome_text(Some("Gardeners")),
            "Welcome to Gardeners, an Aspen Chat instance."
        );
        assert_eq!(welcome_text(None), "Welcome to our Aspen Chat instance.");
    }

    #[test]
    fn a_deployments_files_load_over_https_or_from_this_machine_in_development() {
        assert_eq!(
            media_url("https://media.example.org/i?x=1", false).as_deref(),
            Some("https://media.example.org/i?x=1")
        );
        assert_eq!(media_url("http://media.example.org/i", true), None);
        assert_eq!(
            media_url("http://127.0.0.1:18640/media/i", true).as_deref(),
            Some("http://127.0.0.1:18640/media/i")
        );
        assert_eq!(media_url("http://127.0.0.1:18640/media/i", false), None);
        for refused in [
            "javascript:alert(1)",
            "data:image/webp;base64,AAAA",
            "file:///etc/passwd",
            "/media/i",
            "//media.example.org/i",
        ] {
            assert_eq!(media_url(refused, true), None, "{refused}");
        }
    }
}
