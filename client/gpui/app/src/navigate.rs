//! Going somewhere in the app from a link, as the TypeScript client's router does for
//! `SelfLink` and `InviteMessageLink`: the view that holds the screens (`Home`) hands every view
//! that shows links a [`Navigate`], and a link to what this client has no screen for opens in
//! the system's browser.

use aspen_client_core::route::{Destination, destination, invite_destination};
use aspen_client_core::safe_url::{message_link_url, web_page_url};
use aspen_client_markup::LinkTarget;
use gpui_kit::*;
use std::rc::Rc;
use url::Url;

/// Shows a destination in place of what is shown.
pub type Navigate = Rc<dyn Fn(Destination, &mut Window, &mut App)>;

/// Follows a link in a message, `href` as written, that leads to `target`: a route of the home
/// or an invite of it opens here, and any other page or address the system's browser opens.
/// `home_domain` is the home's as a link names it (host and port, in lower case).
pub fn follow(
    target: LinkTarget,
    href: &str,
    home_domain: &str,
    navigate: &Navigate,
    window: &mut Window,
    cx: &mut App,
) {
    let outside = match target {
        LinkTarget::SelfLink(target) => match destination(&target) {
            Some(destination) => return navigate(destination, window, cx),
            None => message_link_url(href),
        },
        LinkTarget::Invite { code, domain } => {
            match invite_destination(&code, &domain, home_domain) {
                Some(destination) => return navigate(destination, window, cx),
                // Another deployment's invite opens on its own web client, which this client,
                // signed in to its home alone, cannot join for the reader.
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
    let mut url = Url::parse(&format!("https://{domain}")).ok()?;
    let named = match url.port() {
        Some(port) => format!("{}:{port}", url.host_str()?),
        None => url.host_str()?.to_owned(),
    };
    if named != domain || url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    url.path_segments_mut().ok()?.extend(["invite", code]);
    web_page_url(url.as_str())
}

#[cfg(test)]
mod tests {
    use super::invite_page;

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
}
