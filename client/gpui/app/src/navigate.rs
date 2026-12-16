//! Going somewhere in the app from a link, as the TypeScript client's router does for
//! `SelfLink` and `InviteMessageLink`: the view that holds the screens (`Home`) hands every view
//! that shows links a [`Navigate`], a link to the home's attributions opens them in place of the
//! screen ([`crate::pages`]), and a link to another deployment opens on its web client in the
//! system's browser.

use crate::pages::{self, Page};
use aspen_client_core::route::{Destination, destination, invite_destination, page_path};
use aspen_client_core::safe_url::{message_link_url, web_page_url};
use aspen_client_markup::LinkTarget;
use aspen_client_markup::links::{AspenLink, SelfLinkTarget, SelfRoute};
use gpui_kit::*;
use std::rc::Rc;
use url::Url;

/// Shows a destination in place of what is shown.
pub type Navigate = Rc<dyn Fn(Destination, &mut Window, &mut App)>;

/// Follows a link in a message, `href` as written, that leads to `target`: a route of the home
/// or of another deployment the account uses, or an invite of the home, opens here, and any other
/// page or address the system's browser opens.
/// `home_names` are the names the home goes by (`Sync::home_names`).
pub fn follow(
    target: LinkTarget,
    href: &str,
    home_names: &[String],
    navigate: &Navigate,
    window: &mut Window,
    cx: &mut App,
) {
    let outside = match target {
        LinkTarget::SelfLink(target) => match destination(&target) {
            Some(destination) => return navigate(destination, window, cx),
            None if matches!(
                target,
                SelfLinkTarget {
                    domain: None,
                    route: SelfRoute::Attributions,
                }
            ) =>
            {
                return pages::open(Page::Attributions, window, cx);
            }
            None => message_link_url(href),
        },
        LinkTarget::Invite { code, domain } => {
            match invite_destination(&code, &domain, home_names) {
                Some(destination) => return navigate(destination, window, cx),
                // Another deployment's invite opens on its own web client: this client joins
                // only the home's in place.
                None => invite_page(&domain, &code),
            }
        }
        LinkTarget::External(url) => message_link_url(&url),
        LinkTarget::Text => None,
    };
    match outside {
        Some(url) => cx.open_url(&url),
        None => log::info!("not opening a link that is not a web page or an address"),
    }
}

/// The invite `code`'s page on the web client of the deployment `domain` (host and port, as a
/// link names it); `None` where `domain` is anything more than a host and port.
pub(crate) fn invite_page(domain: &str, code: &str) -> Option<String> {
    deployment_page(domain, &["invite", code], None)
}

/// The page another deployment's `link` names on that deployment's web client, for a link this
/// client does not open in place (another deployment's invite or registration, or a deployment
/// the account does not use); `None` for a link to the home, and for a sign-in code, which
/// `device_link::open_link` takes in the app.
pub(crate) fn aspen_link_page(link: &AspenLink) -> Option<String> {
    match link {
        AspenLink::Invite { code, domain } => invite_page(domain.as_deref()?, code),
        AspenLink::Registration { code, domain } => {
            deployment_page(domain.as_deref()?, &["register"], Some(("invite", code)))
        }
        AspenLink::Channel {
            domain,
            community,
            channel,
        } => deployment_page(
            domain.as_deref()?,
            &["communities", community, "channels", channel],
            None,
        ),
        AspenLink::Dm { domain, channel } => {
            deployment_page(domain.as_deref()?, &["dms", channel], None)
        }
        AspenLink::DeviceLink { .. } => None,
    }
}

/// The page `to` names on the web client of the deployment `domain`, for one this client is
/// not signed in to; `None` for what no deployment's web client serves at its root.
pub(crate) fn route_page(domain: &str, to: &Destination) -> Option<String> {
    match to {
        Destination::Home
        | Destination::Dms
        | Destination::Community(_)
        | Destination::Channel { .. }
        | Destination::StarterThread { .. }
        | Destination::Invite(_)
        | Destination::Admin(_) => {}
        // An account's own pages, and what is reached only through a sign-in there.
        Destination::Activity
        | Destination::Saved
        | Destination::Registration(_)
        | Destination::BotAdd { .. }
        | Destination::At { .. } => return None,
    }
    web_page_url(
        deployment_root(domain)?
            .join(&page_path(to)?)
            .ok()?
            .as_str(),
    )
}

/// The page at `segments` (and `query`) on the web client of the deployment `domain`, which
/// serves every route at its own address; `None` where `domain` is anything more than a host
/// and port.
fn deployment_page(domain: &str, segments: &[&str], query: Option<(&str, &str)>) -> Option<String> {
    let mut url = deployment_root(domain)?;
    url.path_segments_mut().ok()?.extend(segments);
    if let Some((name, value)) = query {
        url.query_pairs_mut().append_pair(name, value);
    }
    web_page_url(url.as_str())
}

/// The root of the web client of the deployment `domain`; `None` where `domain` is anything
/// more than a host and a port.
fn deployment_root(domain: &str) -> Option<Url> {
    let url = Url::parse(&format!("https://{domain}")).ok()?;
    let named = match url.port() {
        Some(port) => format!("{}:{port}", url.host_str()?),
        None => url.host_str()?.to_owned(),
    };
    if named != domain || url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::{aspen_link_page, invite_page, route_page};
    use aspen_client_core::route::Destination;
    use aspen_client_markup::links::aspen_link;

    #[test]
    fn a_route_of_another_deployment_opens_on_its_web_client() {
        const ID: &str = "01a0da3e-2ad6-7371-aa93-f00b2c6d541e";
        let id = ID.parse::<uuid::Uuid>().unwrap();
        let starter = Destination::StarterThread {
            community: Some(aspen_client_api::CommunityId(id)),
            channel: aspen_client_api::ChannelId(id),
            starter: aspen_client_api::MessageId(id),
        };
        assert_eq!(
            route_page("chat.example:8443", &starter),
            Some(format!(
                "https://chat.example:8443/communities/{ID}/channels/{ID}/messages/{ID}/thread"
            ))
        );
        assert_eq!(
            route_page("chat.example", &Destination::Invite("a b".into())).as_deref(),
            Some("https://chat.example/invite/a%20b")
        );
        assert_eq!(
            route_page("chat.example", &Destination::Home).as_deref(),
            Some("https://chat.example/")
        );
        assert_eq!(route_page("chat.example", &Destination::Saved), None);
        assert_eq!(route_page("chat.example/x", &Destination::Home), None);
    }

    #[test]
    fn another_deployments_invite_opens_on_its_web_client() {
        assert_eq!(
            invite_page("chat.example", "abc").as_deref(),
            Some("https://chat.example/invite/abc")
        );
        assert_eq!(
            invite_page("chat.example:8443", "abc").as_deref(),
            Some("https://chat.example:8443/invite/abc")
        );
        assert_eq!(invite_page("chat.example/x", "abc"), None);
        assert_eq!(invite_page("chat.example?x", "abc"), None);
    }

    #[test]
    fn another_deployments_app_link_opens_its_page_there() {
        let page = |text: &str| aspen_link(text, &[]).and_then(|link| aspen_link_page(&link));
        const ID: &str = "01a0da3e-2ad6-7371-aa93-f00b2c6d541e";
        assert_eq!(
            page(&format!("aspen://app/at/chat.example/dms/{ID}")),
            Some(format!("https://chat.example/dms/{ID}"))
        );
        assert_eq!(
            page(&format!(
                "aspen://app/at/chat.example:8443/communities/{ID}/channels/{ID}"
            )),
            Some(format!(
                "https://chat.example:8443/communities/{ID}/channels/{ID}"
            ))
        );
        assert_eq!(
            page("https://chat.example/register?invite=abc"),
            Some("https://chat.example/register?invite=abc".to_owned())
        );
        assert_eq!(
            page("aspen://app/invite/abc?at=chat.example").as_deref(),
            Some("https://chat.example/invite/abc")
        );
        assert_eq!(page(&format!("aspen://app/dms/{ID}")), None);
    }
}
