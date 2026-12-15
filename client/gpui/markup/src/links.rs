//! Where a link in a message leads, as the TypeScript client's `MessageLink` decides it
//! (`Markdown.tsx`): to a route of a deployment the reader uses (`selfLinks.ts`), to an invite
//! that names its deployment (`namedInvite` in `inviteCode.ts`), to a page or a mail address
//! elsewhere (`messageLinkUrl` in `safeUrl.ts`), or nowhere, shown as its text.

use crate::js;
use crate::mentions::UUID;
use regex::Regex;
use std::sync::LazyLock;
use url::Url;

/// The addresses a link may name the deployments the reader uses by (`KnownHosts`): host and
/// port, in lower case.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KnownHosts {
    /// The home's: the address the app reaches it at, and the page's own where there is one.
    pub home: Vec<String>,
    /// The other deployments the reader signs in to from home, by domain.
    pub foreign: Vec<String>,
}

/// What a link in a message is, which decides how the app draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    /// A route of a deployment the reader uses, opened in place and shown by the names of what
    /// it leads to (`SelfLink`).
    SelfLink(SelfLinkTarget),
    /// An Aspen invite link that names its deployment, whichever client made it, which opens
    /// that invite's screen here (`InviteMessageLink`).
    Invite { code: String, domain: String },
    /// A page or a mail address elsewhere, opened outside the app: the address as a WHATWG URL
    /// writes it (`ExternalLink`).
    External(String),
    /// Anything else (a relative address, another scheme), shown as its text alone.
    Text,
}

/// A link to a deployment the reader uses: which one, and where in it (`SelfLinkTarget`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelfLinkTarget {
    /// The deployment's domain; `None` for the home.
    pub domain: Option<String>,
    pub route: SelfRoute,
}

/// A route of the app, as a link to it names it (`SelfRoute`). Ids are as the link writes them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelfRoute {
    Deployment,
    Community {
        community: String,
    },
    Channel {
        place: Place,
    },
    Message {
        place: Place,
        message: String,
    },
    Thread {
        place: Place,
        thread: String,
    },
    Dms,
    Invite {
        code: String,
    },
    Registration {
        code: String,
    },
    Admin {
        tab: Option<String>,
    },
    BotAdd {
        bot: String,
        permissions: Option<String>,
    },
    Attributions,
}

/// A channel or DM, as its routes name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The channel's community; `None` for a DM.
    pub community: Option<String>,
    pub channel: String,
}

/// What a link to `href` is, for a reader who uses the deployments at `hosts` (`MessageLink`).
pub fn link_target(href: &str, hosts: &KnownHosts) -> LinkTarget {
    if let Some(target) = self_link(href, hosts) {
        return LinkTarget::SelfLink(target);
    }
    if let Some((code, domain)) = named_invite(href) {
        return LinkTarget::Invite { code, domain };
    }
    match message_link_url(href) {
        Some(url) => LinkTarget::External(url),
        None => LinkTarget::Text,
    }
}

/// The target of a link in a message's text (`messageLinkUrl`): an absolute `http:`, `https:`,
/// or `mailto:` address, as a WHATWG URL writes it; `None` for anything else, a relative
/// address included.
pub fn message_link_url(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    matches!(parsed.scheme(), "https" | "http" | "mailto").then(|| parsed.into())
}

/// An invite code (`INVITE_CODE`): the server's rule, ASCII letters and digits, 1 to 16.
const INVITE_CODE: &str = "[A-Za-z0-9]{1,16}";

fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("a valid pattern")
}

static COMMUNITY: LazyLock<Regex> = LazyLock::new(|| pattern(&format!("^/communities/({UUID})$")));
static CHANNEL: LazyLock<Regex> = LazyLock::new(|| {
    pattern(&format!(
        "^/communities/({UUID})/channels/({UUID})(?:/(messages|threads)/({UUID}))?$"
    ))
});
static DM: LazyLock<Regex> =
    LazyLock::new(|| pattern(&format!("^/dms/({UUID})(?:/(messages|threads)/({UUID}))?$")));
static INVITE: LazyLock<Regex> = LazyLock::new(|| pattern(&format!("^/invite/({INVITE_CODE})$")));
/// A code alone: a registration link's `?invite=`, or one pasted (`BARE_CODE`).
static CODE: LazyLock<Regex> = LazyLock::new(|| pattern(&format!("^{INVITE_CODE}$")));
static ADMIN: LazyLock<Regex> = LazyLock::new(|| pattern("^/admin(?:/([A-Za-z]+))?$"));
static BOT_ADD: LazyLock<Regex> = LazyLock::new(|| pattern(&format!("^/bots/({UUID})/add$")));
/// A route under `/at/{domain}`, in a link to a deployment (`selfLinks.ts`'s `ABROAD`), whose
/// rest may be left out.
static ABROAD: LazyLock<Regex> = LazyLock::new(|| pattern("^/at/([^/]+)(/.*)?$"));
/// A route under `/at/{domain}`, read from any link (`routeAddress.ts`'s `ABROAD`): its rest is
/// one line, as JavaScript's `.` reads one.
static ABROAD_ROUTE: LazyLock<Regex> =
    LazyLock::new(|| pattern("^/at/([^/]+)(/[^\n\r\u{2028}\u{2029}]*)$"));

/// A URL's path as a route names it: without a slash at its end, `/` for the root.
fn route_path(url: &Url) -> String {
    let path = url.path();
    match path.strip_suffix('/') {
        Some(stripped) if path.len() > 1 => stripped.to_owned(),
        _ => path.to_owned(),
    }
}

/// A URL's host as JavaScript's `URL.host` writes it, with its port when it has one, in lower
/// case.
fn host_of(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}").to_lowercase(),
        None => host.to_lowercase(),
    }
}

/// A query's first value for `key`, as `URLSearchParams.get` reads it.
fn query_value(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

/// A domain as a link writes it, percent-encoded or not (`decodedDomain`, `domainIn`); `None`
/// for none, or for one that does not decode.
fn decoded_domain(encoded: &str) -> Option<String> {
    let domain = js::trim(&js::decode_uri_component(encoded)?).to_lowercase();
    (!domain.is_empty()).then_some(domain)
}

/// Where a link leads when it is to a deployment the reader uses (`parseSelfLink`): a
/// deployment's own routes on its address, or on the home's under `/at/{domain}`, and the
/// home's other pages (the dashboard, adding a bot, and the rest) on the home's address.
/// `None` for any other link, the deployment's API and files included, and for an invite whose
/// `?at=` names a deployment the reader does not use. A sign-in code's page (`/device-link`) is
/// never one: a link in a message must not open, in place, the screen that signs someone
/// else's device in to the reader's account.
pub fn self_link(href: &str, hosts: &KnownHosts) -> Option<SelfLinkTarget> {
    let url = Url::parse(href).ok()?;
    if !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    let domain_of = |name: &str| -> Option<Option<String>> {
        if hosts.home.iter().any(|home| home == name) {
            Some(None)
        } else if hosts.foreign.iter().any(|foreign| foreign == name) {
            Some(Some(name.to_owned()))
        } else {
            None
        }
    };
    let path = route_path(&url);
    let domain = domain_of(&host_of(&url))?;
    let abroad = match domain {
        None => ABROAD.captures(&path),
        Some(_) => None,
    };
    if let Some(abroad) = abroad {
        let named = decoded_domain(&abroad[1])?;
        let there = domain_of(&named)?;
        let route = deployment_route(abroad.get(2).map_or("/", |rest| rest.as_str()))?;
        return with_invite_domain(
            SelfLinkTarget {
                domain: there,
                route,
            },
            &url,
            domain_of,
        );
    }
    let route = match deployment_route(&path) {
        Some(route) => route,
        None if domain.is_none() => home_route(&path, &url)?,
        None => return None,
    };
    with_invite_domain(SelfLinkTarget { domain, route }, &url, domain_of)
}

/// A route every deployment has, at the home's root or under `/at/{domain}`.
fn deployment_route(path: &str) -> Option<SelfRoute> {
    if path == "/" {
        return Some(SelfRoute::Deployment);
    }
    if path == "/dms" {
        return Some(SelfRoute::Dms);
    }
    if let Some(community) = COMMUNITY.captures(path) {
        return Some(SelfRoute::Community {
            community: community[1].to_owned(),
        });
    }
    if let Some(channel) = CHANNEL.captures(path) {
        let place = Place {
            community: Some(channel[1].to_owned()),
            channel: channel[2].to_owned(),
        };
        return Some(place_route(place, channel.get(3), channel.get(4)));
    }
    if let Some(dm) = DM.captures(path) {
        let place = Place {
            community: None,
            channel: dm[1].to_owned(),
        };
        return Some(place_route(place, dm.get(2), dm.get(3)));
    }
    INVITE.captures(path).map(|invite| SelfRoute::Invite {
        code: invite[1].to_owned(),
    })
}

fn place_route(place: Place, sub: Option<regex::Match>, id: Option<regex::Match>) -> SelfRoute {
    match (sub.map(|sub| sub.as_str()), id) {
        (Some("messages"), Some(id)) => SelfRoute::Message {
            place,
            message: id.as_str().to_owned(),
        },
        (Some("threads"), Some(id)) => SelfRoute::Thread {
            place,
            thread: id.as_str().to_owned(),
        },
        _ => SelfRoute::Channel { place },
    }
}

/// A route only the home has, at its root.
fn home_route(path: &str, url: &Url) -> Option<SelfRoute> {
    if path == "/register" {
        let code = query_value(url, "invite").unwrap_or_default();
        return CODE
            .is_match(&code)
            .then_some(SelfRoute::Registration { code });
    }
    if path == "/attributions" {
        return Some(SelfRoute::Attributions);
    }
    if let Some(admin) = ADMIN.captures(path) {
        return Some(SelfRoute::Admin {
            tab: admin.get(1).map(|tab| tab.as_str().to_owned()),
        });
    }
    BOT_ADD.captures(path).map(|bot| SelfRoute::BotAdd {
        bot: bot[1].to_owned(),
        permissions: query_value(url, "permissions"),
    })
}

/// An invite's `?at=`, which names the deployment it belongs to whatever address the link is
/// on, decides where it leads; one the reader does not use leaves the link to the invite screen.
fn with_invite_domain(
    target: SelfLinkTarget,
    url: &Url,
    domain_of: impl Fn(&str) -> Option<Option<String>>,
) -> Option<SelfLinkTarget> {
    let at = match (&target.route, query_value(url, "at")) {
        (SelfRoute::Invite { .. }, Some(at)) => at,
        _ => return Some(target),
    };
    let domain = domain_of(&decoded_domain(&at)?)?;
    Some(SelfLinkTarget { domain, ..target })
}

/// The scheme the desktop and mobile apps open (`APP_LINK_BASE`).
const APP_LINK_BASE: &str = "aspen://app";

/// A stand-in base for reading a route that has no address of its own.
const NO_ADDRESS: &str = "https://route.invalid";

/// Where a link to the app leads, read from the link as a whole (`RouteAddress`).
struct RouteAddress {
    /// The route's path, without a slash at its end.
    path: String,
    url: Url,
    /// The host the link is on, with its port when it gives one, in lower case: a deployment's
    /// domain. `None` for a link on no deployment's address: an `aspen:` link, or a page an app
    /// loaded from a file.
    host: Option<String>,
}

fn at(route: Url, host: Option<String>) -> RouteAddress {
    RouteAddress {
        path: route_path(&route),
        url: route,
        host,
    }
}

/// The route a hash-routed page's fragment holds.
fn in_fragment(url: &Url, host: Option<String>) -> Option<RouteAddress> {
    let route = url
        .fragment()
        .filter(|fragment| fragment.starts_with('/'))?;
    let base = Url::parse(NO_ADDRESS).ok()?;
    Some(at(base.join(route).ok()?, host))
}

/// A link to the app in any form one is shared or shown in (`routeAddress`): under a web client,
/// as an `aspen://app/…` link, or as the address of a desktop or mobile app's page, whose route
/// is in its fragment.
fn route_address(text: &str) -> Option<RouteAddress> {
    let trimmed = js::trim(text);
    if let Some(route) = trimmed
        .strip_prefix(APP_LINK_BASE)
        .filter(|route| route.starts_with('/'))
    {
        return Some(at(Url::parse(NO_ADDRESS).ok()?.join(route).ok()?, None));
    }
    let url = Url::parse(trimmed).ok()?;
    match url.scheme() {
        "file" => in_fragment(&url, None),
        "https" | "http" => {
            let host = Some(host_of(&url));
            let page = url.path() == "/" || url.path().ends_with("/index.html");
            if page && url.fragment().is_some_and(|f| f.starts_with('/')) {
                in_fragment(&url, host)
            } else {
                Some(at(url, host))
            }
        }
        _ => None,
    }
}

/// The invite `address` is the route of (`inviteAt`): its code; the deployment `/at/{domain}`
/// or `?at=` names, or else the one whose address the link is on, `None` for the one in use
/// (a link on one of `home_hosts`, or on none); and whether the link names it itself.
fn invite_at(
    address: &RouteAddress,
    home_hosts: &[String],
) -> Option<(String, Option<String>, bool)> {
    let (domain, path, named) = deployment_route_of(address, home_hosts)?;
    let code = INVITE.captures(&path)?[1].to_owned();
    let at = if named {
        None
    } else {
        query_value(&address.url, "at").and_then(|at| decoded_domain(&at))
    };
    Some(match at {
        Some(at) => (code, Some(at), true),
        None => (code, domain, named),
    })
}

/// What a link to the app leads to (`AspenLink`), as a QR code or a link the system hands the app
/// names it. `domain` is the deployment a link is of: `None` for the one in use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AspenLink {
    Invite {
        code: String,
        domain: Option<String>,
    },
    Registration {
        code: String,
        domain: Option<String>,
    },
    /// A sign-in code: the server it belongs to, as the link writes it, and its id.
    DeviceLink { server: String, id: String },
    Channel {
        domain: Option<String>,
        community: String,
        channel: String,
    },
    Dm {
        domain: Option<String>,
        channel: String,
    },
}

/// A community channel's route, as mail's links name it.
static CHANNEL_ROUTE: LazyLock<Regex> =
    LazyLock::new(|| pattern(&format!("^/communities/({UUID})/channels/({UUID})$")));
/// A DM's route, likewise.
static DM_ROUTE: LazyLock<Regex> = LazyLock::new(|| pattern(&format!("^/dms/({UUID})$")));
/// A sign-in code's id: 32 random bytes, unpadded base64url, as the server makes them.
static DEVICE_LINK_ID: LazyLock<Regex> = LazyLock::new(|| pattern("^[A-Za-z0-9_-]{32,128}$"));

/// The deployment `address`'s route is of, the route within it, and whether the link names the
/// deployment itself (`deploymentRoute`): under `/at/{domain}`, that deployment's; otherwise the
/// one the link is on, `None` for one of `home_hosts` or none. `None` for an `/at/` with no
/// domain to read.
fn deployment_route_of(
    address: &RouteAddress,
    home_hosts: &[String],
) -> Option<(Option<String>, String, bool)> {
    if let Some(abroad) = ABROAD_ROUTE.captures(&address.path) {
        return Some((
            Some(decoded_domain(&abroad[1])?),
            abroad[2].to_owned(),
            true,
        ));
    }
    let domain = address
        .host
        .clone()
        .filter(|host| !home_hosts.contains(host));
    Some((domain, address.path.clone(), false))
}

/// What `text`, a scanned code or a link handed to the app, leads to (`parseAspenLink`): a
/// sign-in code, a registration invite, a community invite, or a channel or DM, read from the
/// link as a whole in any form one takes. What it leads to is the deployment's whose address it
/// is on: the one in use for `home_hosts` (host and port, in lower case) and for a link on no
/// deployment's address. A sign-in code's server is as the link writes it, for the caller to
/// read as a deployment's address. `None` for anything else, bare invite codes included, since
/// text that merely looks like a code is not one.
pub fn aspen_link(text: &str, home_hosts: &[String]) -> Option<AspenLink> {
    let address = route_address(text)?;
    if address.path == "/device-link" {
        // The id is after `#`, which keeps it out of every server's log; a hash-routed page,
        // whose route is its fragment, carries it as `link`.
        let id = match address
            .url
            .fragment()
            .filter(|fragment| !fragment.is_empty())
        {
            Some(fragment) => fragment.to_owned(),
            None => query_value(&address.url, "link").unwrap_or_default(),
        };
        let server = query_value(&address.url, "server")?;
        return DEVICE_LINK_ID
            .is_match(&id)
            .then_some(AspenLink::DeviceLink { server, id });
    }
    if let Some((code, domain, _)) = invite_at(&address, home_hosts) {
        return Some(AspenLink::Invite { code, domain });
    }
    let (domain, path, named) = deployment_route_of(&address, home_hosts)?;
    // Accounts are made at a deployment's own address, never under another's `/at/`.
    if path == "/register" && !named {
        let code = query_value(&address.url, "invite").unwrap_or_default();
        return CODE
            .is_match(&code)
            .then_some(AspenLink::Registration { code, domain });
    }
    if let Some(channel) = CHANNEL_ROUTE.captures(&path) {
        return Some(AspenLink::Channel {
            domain,
            community: channel[1].to_owned(),
            channel: channel[2].to_owned(),
        });
    }
    DM_ROUTE.captures(&path).map(|dm| AspenLink::Dm {
        domain,
        channel: dm[1].to_owned(),
    })
}

/// The bot's add screen an `aspen://app/bots/{bot}/add` link names, as a link on the home's
/// address names it ([`self_link`]): `SelfRoute::BotAdd`. This client shares a bot's add link
/// under the app's scheme where the deployment names no web client, as it shares invites, and
/// [`aspen_link`] reads only what `parseAspenLink` reads, which has no bots.
pub fn app_bot_add(text: &str) -> Option<SelfRoute> {
    let route = js::trim(text)
        .strip_prefix(APP_LINK_BASE)
        .filter(|route| route.starts_with('/'))?;
    let url = Url::parse(NO_ADDRESS).ok()?.join(route).ok()?;
    let path = route_path(&url);
    let bot = BOT_ADD.captures(&path)?;
    Some(SelfRoute::BotAdd {
        bot: bot[1].to_owned(),
        permissions: query_value(&url, "permissions"),
    })
}

/// The invite text pasted into the join form names (`parseInvite`): its code, and its deployment,
/// `None` for the one in use. A bare code is the deployment in use's; a link is read whole, and
/// one that names no deployment belongs to the one whose address it is on, which is the one in
/// use for `home_hosts` (host and port, in lower case) and for an `aspen:` link or an app's page.
pub fn pasted_invite(text: &str, home_hosts: &[String]) -> Option<(String, Option<String>)> {
    let trimmed = js::trim(text);
    if CODE.is_match(trimmed) {
        return Some((trimmed.to_owned(), None));
    }
    let (code, domain, _) = invite_at(&route_address(trimmed)?, home_hosts)?;
    Some((code, domain))
}

/// The invite a link in a message is when the link itself names the invite's deployment, as
/// every invite link an Aspen client shares does (`namedInvite`): its code and that domain. A
/// link that only looks like one by its path (`https://elsewhere.example/invite/abc`) is not
/// taken for one: most such links are other sites' own.
pub fn named_invite(href: &str) -> Option<(String, String)> {
    match invite_at(&route_address(href)?, &[])? {
        (code, Some(domain), true) => Some((code, domain)),
        _ => None,
    }
}

/// The link to share for a channel (`channelUrl`): its route in the app, on the deployment's
/// address `base_url`. `community` is `None` for a DM. `None` when `base_url` is no address.
pub fn channel_url(base_url: &str, community: Option<&str>, channel: &str) -> Option<String> {
    Some(
        Url::parse(base_url)
            .ok()?
            .join(&channel_path(community, channel))
            .ok()?
            .into(),
    )
}

/// The link to share for a community (`communityUrl`), as [`channel_url`] makes a channel's.
pub fn community_url(base_url: &str, community: &str) -> Option<String> {
    Some(
        Url::parse(base_url)
            .ok()?
            .join(&format!("/communities/{community}"))
            .ok()?
            .into(),
    )
}

/// The link to share for a message (`messageUrl`), as [`channel_url`] makes a channel's.
pub fn message_url(
    base_url: &str,
    community: Option<&str>,
    channel: &str,
    message: &str,
) -> Option<String> {
    let path = format!("{}/messages/{message}", channel_path(community, channel));
    Some(Url::parse(base_url).ok()?.join(&path).ok()?.into())
}

fn channel_path(community: Option<&str>, channel: &str) -> String {
    match community {
        Some(community) => format!("/communities/{community}/channels/{channel}"),
        None => format!("/dms/{channel}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMUNITY: &str = "01a0da3e-2ad1-71c3-9f7a-c8e1c917695f";
    const CHANNEL: &str = "01a0da3e-2ad6-7371-aa93-f00b2c6d541e";
    const MESSAGE: &str = "01a0dbf0-e813-7371-9e7c-86ae12110432";

    fn place(community: Option<&str>) -> Place {
        Place {
            community: community.map(str::to_owned),
            channel: CHANNEL.to_owned(),
        }
    }

    fn read_back(link: Option<String>) -> Option<SelfRoute> {
        let hosts = KnownHosts {
            home: vec!["chat.example".to_owned(), "localhost:8000".to_owned()],
            foreign: Vec::new(),
        };
        let target = self_link(&link?, &hosts)?;
        assert_eq!(target.domain, None);
        Some(target.route)
    }

    #[test]
    fn channel_and_message_links_are_read_back_as_they_are_made() {
        for base in ["https://chat.example", "http://localhost:8000/"] {
            for community in [Some(COMMUNITY), None] {
                assert_eq!(
                    read_back(channel_url(base, community, CHANNEL)),
                    Some(SelfRoute::Channel {
                        place: place(community)
                    })
                );
                assert_eq!(
                    read_back(message_url(base, community, CHANNEL, MESSAGE)),
                    Some(SelfRoute::Message {
                        place: place(community),
                        message: MESSAGE.to_owned()
                    })
                );
            }
        }
        assert_eq!(channel_url("not an address", None, CHANNEL), None);
    }

    #[test]
    fn a_community_link_is_read_back_as_it_is_made() {
        for base in ["https://chat.example", "http://localhost:8000/"] {
            assert_eq!(
                read_back(community_url(base, COMMUNITY)),
                Some(SelfRoute::Community {
                    community: COMMUNITY.to_owned()
                })
            );
        }
        assert_eq!(community_url("not an address", COMMUNITY), None);
    }
}
