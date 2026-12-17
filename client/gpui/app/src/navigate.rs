//! Going somewhere in the app from a link, as the TypeScript client's router does for
//! `SelfLink` and `InviteMessageLink`: the view that holds the screens (`Home`) hands every view
//! that shows links a [`Navigate`], a link to the home's attributions opens them in place of the
//! screen ([`crate::pages`]), and a page of another deployment this client draws no screen for
//! opens on its web client in the system's browser.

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
/// or of another deployment the account uses, or an invite of any deployment, opens here, and
/// any other page or address the system's browser opens.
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
            return navigate(invite_destination(&code, &domain, home_names), window, cx);
        }
        LinkTarget::External(url) => message_link_url(&url),
        LinkTarget::Text => None,
    };
    match outside {
        Some(url) => cx.open_url(&url),
        None => log::info!("not opening a link that is not a web page or an address"),
    }
}

/// The page another deployment's `link` names on that deployment's web client, for a link this
/// client does not open in place (another deployment's registration invite, which is no way to
/// make an account for someone who has one at home); `None` for a link to the home, for an
/// invite, which opens in the app on the deployment it names, and for a sign-in code, which
/// `device_link` takes in the app.
pub(crate) fn aspen_link_page(link: &AspenLink) -> Option<String> {
    match link {
        AspenLink::Invite { .. } => None,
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
    use super::aspen_link_page;
    use aspen_client_markup::links::aspen_link;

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
        assert_eq!(page("aspen://app/invite/abc?at=chat.example"), None);
        assert_eq!(page(&format!("aspen://app/dms/{ID}")), None);
    }
}
