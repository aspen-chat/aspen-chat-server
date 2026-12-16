//! Going somewhere in the app from a link, as the TypeScript client's router does for
//! `SelfLink` and `InviteMessageLink`: the view that holds the screens (`Home`) hands every view
//! that shows links a [`Navigate`], a link to the home's attributions opens them in place of the
//! screen ([`crate::pages`]), and a link to another deployment opens on its web client in the
//! system's browser.

use crate::pages::{self, Page};
use aspen_client_core::route::{Destination, destination, invite_destination};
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
    let id = |id: uuid::Uuid| id.to_string();
    let segments: Vec<String> = match to {
        Destination::Home => Vec::new(),
        Destination::Dms => vec!["dms".to_owned()],
        Destination::Community(community) => vec!["communities".to_owned(), id(community.0)],
        Destination::Channel {
            community,
            channel,
            message,
            thread,
        } => {
            let mut segments = match community {
                Some(community) => vec![
                    "communities".to_owned(),
                    id(community.0),
                    "channels".to_owned(),
                ],
                None => vec!["dms".to_owned()],
            };
            segments.push(id(channel.0));
            match (message, thread) {
                (Some(message), _) => segments.extend(["messages".to_owned(), id(message.0)]),
                (None, Some(thread)) => segments.extend(["threads".to_owned(), id(thread.0)]),
                (None, None) => {}
            }
            segments
        }
        Destination::Invite(code) => vec!["invite".to_owned(), code.clone()],
        Destination::Admin(tab) => std::iter::once("admin".to_owned())
            .chain(tab.map(|tab| tab.segment().to_owned()))
            .collect(),
        Destination::Activity
        | Destination::Saved
        | Destination::Registration(_)
        | Destination::BotAdd { .. }
        | Destination::At { .. } => return None,
    };
    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
    deployment_page(domain, &segments, None)
}

/// The page at `segments` (and `query`) on the web client of the deployment `domain`, which
/// serves every route at its own address; `None` where `domain` is anything more than a host
/// and port.
fn deployment_page(domain: &str, segments: &[&str], query: Option<(&str, &str)>) -> Option<String> {
    let mut url = Url::parse(&format!("https://{domain}")).ok()?;
    let named = match url.port() {
        Some(port) => format!("{}:{port}", url.host_str()?),
        None => url.host_str()?.to_owned(),
    };
    if named != domain || url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    url.path_segments_mut().ok()?.extend(segments);
    if let Some((name, value)) = query {
        url.query_pairs_mut().append_pair(name, value);
    }
    web_page_url(url.as_str())
}

#[cfg(test)]
mod tests {
    use super::{aspen_link_page, invite_page};
    use aspen_client_markup::links::aspen_link;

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
