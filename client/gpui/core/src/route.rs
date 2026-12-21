//! Where a link to the app leads in this client: the screen of each route the TypeScript
//! client's router has (`router.tsx`), as `selfLinkRoute` (`selfLinks.ts`) opens a link to a
//! deployment the reader uses, and an invite that names the home (`InviteMessageLink`). A link
//! to another deployment leaves the app for the system's browser, at that deployment's web
//! client, which serves every route. And what such a link is called where a message shows
//! it (`SelfLink.tsx`): the names of what its ids stand for.

use crate::admin::{AdminTab, tab_label};
use crate::dms::dm_title_of;
use crate::i18n::tr;
use crate::identity::shown_name;
use crate::invite_links::APP_LINK_BASE;
use crate::net::normalize_server_url;
use crate::store::{RecordStore, Topic};
use aspen_client_api::LinkedState;
use aspen_client_markup::links::{AspenLink, PageRoute, Place, SelfLinkTarget, SelfRoute};
use aspen_wire::permissions::Permission;
use aspen_wire::{ChannelId, CommunityId, MessageId, UserId};
use uuid::Uuid;

/// A screen of the app, as a route names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    /// `/`: the first community, or what says there is none.
    Home,
    /// `/communities/{community}`: the community at its landing channel.
    Community(CommunityId),
    /// A channel of a community, or a DM where `community` is `None`, at its newest messages or
    /// opened around `message`, with the thread `thread` open beside it.
    Channel {
        community: Option<CommunityId>,
        channel: ChannelId,
        message: Option<MessageId>,
        thread: Option<ChannelId>,
    },
    /// `…/messages/{starter}/thread`: a channel or DM at its newest messages, with the thread its
    /// message `starter` starts open beside it, made or not yet.
    StarterThread {
        community: Option<CommunityId>,
        channel: ChannelId,
        starter: MessageId,
    },
    /// `/dms`: the caller's DMs.
    Dms,
    /// `/activity`: the activity feed, which spans the deployments the reader uses, so is never
    /// under one.
    Activity,
    /// `/saved`: the reader's saved messages, as the activity feed is.
    Saved,
    /// `/invite/{code}`: what an invite of the home leads to, to join it.
    Invite(String),
    /// `/register?invite={code}` signed in: the community invite a dual registration invite
    /// carries, or home.
    Registration(String),
    /// `/bots/{bot}/add?permissions={names}`: what a bot's link opens, to add it to a community
    /// giving it the permissions the link suggests ([`crate::bots::suggested_permissions`]).
    BotAdd {
        bot: UserId,
        permissions: Vec<Permission>,
    },
    /// `/admin` or `/admin/{tab}`: the home's Administration Dashboard at the tab named, or, for
    /// one it does not name or the caller may not open, at the first they may (`tab_shown`).
    Admin(Option<AdminTab>),
    /// `/at/{domain}/…`: `to`, one of the routes every deployment has (its front page, a
    /// community, a channel, its DMs, an invite), on another deployment the account uses, named
    /// by its domain (host and port, as deployments name each other).
    At {
        domain: String,
        to: Box<Destination>,
    },
}

impl Destination {
    /// This route on the deployment named `domain`; itself for `None`, the deployment whose
    /// route it already is.
    pub fn at(self, domain: Option<&str>) -> Destination {
        match domain {
            None => self,
            Some(domain) => Destination::At {
                domain: domain.to_owned(),
                to: Box::new(self),
            },
        }
    }

    /// Whether coming to `to` from here is the app settling where it already is, not a move of
    /// the reader's: a link's message let go of, the thread a message has just started, or the
    /// dashboard's first tab. The web client's router replaces its address for these.
    pub fn settles_as(&self, to: &Destination) -> bool {
        match self {
            Destination::Channel {
                community,
                channel,
                message: Some(_),
                thread: None,
            } => {
                *to == Destination::Channel {
                    community: *community,
                    channel: *channel,
                    message: None,
                    thread: None,
                }
            }
            Destination::StarterThread {
                community: from_community,
                channel: from_channel,
                starter: _,
            } => matches!(
                to,
                Destination::Channel { community, channel, message: None, thread: Some(_) }
                    if community == from_community && channel == from_channel
            ),
            Destination::Admin(None) => matches!(to, Destination::Admin(Some(_))),
            Destination::At {
                domain: from_domain,
                to: from,
            } => matches!(
                to,
                Destination::At { domain, to } if domain == from_domain && from.settles_as(to)
            ),
            Destination::Home
            | Destination::Community(_)
            | Destination::Channel { .. }
            | Destination::Dms
            | Destination::Activity
            | Destination::Saved
            | Destination::Invite(_)
            | Destination::Registration(_)
            | Destination::BotAdd { .. }
            | Destination::Admin(Some(_)) => false,
        }
    }
}

/// Where `target`, a link to a deployment the reader uses, opens in this client's screens;
/// `None` for the attributions, a page the app shows in place of its screen
/// (`aspen_gpui::pages`), and for another deployment's dashboard, which this client draws only
/// for the home: those but the home's attributions open in the system's browser. Another
/// deployment's route is [`Destination::At`] it.
pub fn destination(target: &SelfLinkTarget) -> Option<Destination> {
    let domain = target.domain.as_deref();
    Some(route_destination(&target.route, domain.is_some())?.at(domain))
}

/// The screen of the signed-in app that `route`, read from the address of the web build's page
/// (`page_route`), opens. `None` for a route that opens no such screen but a page or step of its
/// own (the deployment's documents, a sign-in code, an identity provider's return), for the
/// attributions, and for one naming no record by its id.
pub fn page_destination(route: &PageRoute) -> Option<Destination> {
    match route {
        PageRoute::Route(target) => destination(target),
        PageRoute::StarterThread {
            domain,
            place,
            starter,
        } => {
            let community = match &place.community {
                Some(community) => Some(id(community)?),
                None => None,
            };
            Some(
                Destination::StarterThread {
                    community,
                    channel: id(&place.channel)?,
                    starter: id(starter)?,
                }
                .at(domain.as_deref()),
            )
        }
        PageRoute::Activity => Some(Destination::Activity),
        PageRoute::Saved => Some(Destination::Saved),
        // Signed in, `/register` without a code is the home screen, as `RegisterLanding` goes.
        PageRoute::Register { invite } => Some(match invite {
            Some(code) => Destination::Registration(code.clone()),
            None => Destination::Home,
        }),
        PageRoute::Privacy
        | PageRoute::Terms
        | PageRoute::DeviceLink { .. }
        | PageRoute::ProviderReturn(_) => None,
    }
}

/// The path, with its query, of the web client's page showing `to` (`router.tsx`'s routes), for
/// the web build to come back to; `None` for a route under another deployment's `/at/` that only
/// the home has.
pub fn page_path(to: &Destination) -> Option<String> {
    let encoded = |text: &str| -> String {
        percent_encoding::utf8_percent_encode(text, crate::safe_url::URI_COMPONENT).collect()
    };
    let place = |community: &Option<CommunityId>, channel: &ChannelId| match community {
        Some(community) => format!("/communities/{}/channels/{}", community.0, channel.0),
        None => format!("/dms/{}", channel.0),
    };
    Some(match to {
        Destination::Home => "/".to_owned(),
        Destination::Community(community) => format!("/communities/{}", community.0),
        Destination::Channel {
            community,
            channel,
            message,
            thread,
        } => {
            let place = place(community, channel);
            match (message, thread) {
                (Some(message), _) => format!("{place}/messages/{}", message.0),
                (None, Some(thread)) => format!("{place}/threads/{}", thread.0),
                (None, None) => place,
            }
        }
        Destination::StarterThread {
            community,
            channel,
            starter,
        } => format!(
            "{}/messages/{}/thread",
            place(community, channel),
            starter.0
        ),
        Destination::Dms => "/dms".to_owned(),
        Destination::Activity => "/activity".to_owned(),
        Destination::Saved => "/saved".to_owned(),
        Destination::Invite(code) => format!("/invite/{}", encoded(code)),
        Destination::Registration(code) => format!("/register?invite={}", encoded(code)),
        Destination::Admin(tab) => match tab {
            Some(tab) => format!("/admin/{}", tab.segment()),
            None => "/admin".to_owned(),
        },
        Destination::BotAdd { bot, permissions } => crate::bots::add_path(
            *bot,
            permissions.iter().copied().map(Permission::bits).collect(),
        ),
        // Only the routes every deployment has are under `/at/`.
        Destination::At { domain, to } => match **to {
            Destination::Home
            | Destination::Community(_)
            | Destination::Channel { .. }
            | Destination::StarterThread { .. }
            | Destination::Dms
            | Destination::Invite(_) => format!(
                "/at/{}{}",
                encoded(domain),
                page_path(to)?.trim_end_matches('/')
            ),
            Destination::Activity
            | Destination::Saved
            | Destination::Registration(_)
            | Destination::BotAdd { .. }
            | Destination::Admin(_)
            | Destination::At { .. } => return None,
        },
    })
}

/// The screen `route` opens; `abroad` where it is another deployment's.
fn route_destination(route: &SelfRoute, abroad: bool) -> Option<Destination> {
    match route {
        SelfRoute::Deployment => Some(Destination::Home),
        SelfRoute::Community { community } => id(community).map(Destination::Community),
        SelfRoute::Channel { place } => channel(place, None, None),
        SelfRoute::Message { place, message } => channel(place, Some(id(message)?), None),
        SelfRoute::Thread { place, thread } => channel(place, None, Some(id(thread)?)),
        SelfRoute::Dms => Some(Destination::Dms),
        SelfRoute::Invite { code } => Some(Destination::Invite(code.clone())),
        SelfRoute::Registration { code } => Some(Destination::Registration(code.clone())),
        SelfRoute::BotAdd { bot, permissions } => Some(Destination::BotAdd {
            bot: id(bot)?,
            permissions: crate::bots::suggested_permissions(permissions.as_deref()),
        }),
        SelfRoute::Admin { tab } => {
            (!abroad).then(|| Destination::Admin(tab.as_deref().and_then(AdminTab::of_segment)))
        }
        SelfRoute::Attributions => None,
    }
}

/// Where an invite link that names its deployment opens (`InviteScreen`): the home's invite
/// screen when `domain` is one of the names the home goes by (`home_names`, `Sync::home_names`:
/// its address and its name among deployments, as a link names them), and else that
/// deployment's, under `/at/{domain}`. A link's `?at=` is matched without regard to case, as
/// `InviteScreen` matches it.
pub fn invite_destination(code: &str, domain: &str, home_names: &[String]) -> Destination {
    let domain = domain.to_lowercase();
    let invite = Destination::Invite(code.to_owned());
    if home_names.contains(&domain) {
        invite
    } else {
        invite.at(Some(&domain))
    }
}

/// The address of the deployment at `base_url` as a link names it (`KnownHosts`): host and
/// port, the port left out where it is the scheme's own, in lower case.
pub fn home_host(base_url: &str) -> Option<String> {
    let url = url::Url::parse(base_url).ok()?;
    let host = url.host_str()?.to_lowercase();
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}

/// The longest link the system may hand the app: far longer than any it shares, so anything
/// longer is not one of them (`MAX_LINK_CHARS`, the desktop shell's), counted in UTF-16 code
/// units as it counts them.
pub const APP_LINK_MAX_CHARS: usize = 2048;

/// `text` when it is a link the system hands the app (`aspen://app/…`, the scheme it is
/// registered for), and `None` for anything else the app is given: another `aspen:` address,
/// a flag, a file.
pub fn app_link(text: &str) -> Option<&str> {
    let route = text.strip_prefix(APP_LINK_BASE)?;
    (route.starts_with('/') && text.encode_utf16().count() <= APP_LINK_MAX_CHARS).then_some(text)
}

/// What `text`, a link handed to the app or a scanned code, leads to (`parseAspenLink`), as
/// [`aspen_client_markup::links::aspen_link`] reads it, with a sign-in code's server read as a
/// deployment's address the way one typed is ([`normalize_server_url`]): a link naming a server
/// this client would refuse to reach leads nowhere.
pub fn aspen_link(
    text: &str,
    home_hosts: &[String],
    loopback_plain_text: bool,
) -> Option<AspenLink> {
    match aspen_client_markup::links::aspen_link(text, home_hosts)? {
        AspenLink::DeviceLink { server, id } => Some(AspenLink::DeviceLink {
            server: normalize_server_url(&server, loopback_plain_text).ok()?,
            id,
        }),
        link @ (AspenLink::Invite { .. }
        | AspenLink::Registration { .. }
        | AspenLink::Channel { .. }
        | AspenLink::Dm { .. }) => Some(link),
    }
}

/// Where an `aspen://app/bots/{bot}/add?permissions=…` link opens: the home's add screen for the
/// bot, suggesting the permissions it names. Such a link is what this client shares for a bot
/// where the deployment names no web client ([`crate::invite_links::share_base`]).
pub fn app_bot_add_destination(text: &str) -> Option<Destination> {
    destination(&SelfLinkTarget {
        domain: None,
        route: aspen_client_markup::links::app_bot_add(text)?,
    })
}

/// Where `link` opens in this client: the home's invite, registration, channel, and DM
/// screens, and another deployment's invites, channels, and DMs ([`Destination::At`]). `None`
/// for another deployment's registration invite, which opens in the browser, and for a sign-in
/// code, which is no screen of the home but a sign-in to approve (`aspen_gpui::device_link`).
/// `home_hosts` are the home's addresses, as [`aspen_link`] was given them, since a link's domain
/// may name the home.
pub fn aspen_link_destination(link: &AspenLink, home_hosts: &[String]) -> Option<Destination> {
    let home = |domain: &Option<String>| {
        domain
            .as_ref()
            .is_none_or(|domain| home_hosts.contains(domain))
    };
    let at = |domain: &Option<String>, to: Destination| match domain {
        Some(domain) if !home_hosts.contains(domain) => Destination::At {
            domain: domain.clone(),
            to: Box::new(to),
        },
        Some(_) | None => to,
    };
    match link {
        AspenLink::Invite { code, domain } => Some(at(domain, Destination::Invite(code.clone()))),
        AspenLink::Registration { code, domain } => {
            home(domain).then(|| Destination::Registration(code.clone()))
        }
        AspenLink::Channel {
            domain,
            community,
            channel,
        } => Some(at(
            domain,
            Destination::Channel {
                community: Some(id(community)?),
                channel: id(channel)?,
                message: None,
                thread: None,
            },
        )),
        AspenLink::Dm { domain, channel } => Some(at(
            domain,
            Destination::Channel {
                community: None,
                channel: id(channel)?,
                message: None,
                thread: None,
            },
        )),
        AspenLink::DeviceLink { .. } => None,
    }
}

/// What a link to `target` is called (`SelfLink`'s path): the names of what its ids stand for,
/// from the outside in (a community, its channel, and whose message), each a word for what it
/// is while the store lacks it or it is not the reader's to see; led by the deployment's domain
/// where that is not the home, and that alone for the deployment's front page. `home` is the
/// home's domain, as a link names it. A deployment other than the home is named in words alone,
/// since this client holds nothing of it.
pub fn link_names(target: &SelfLinkTarget, store: &RecordStore, home: &str) -> Vec<String> {
    let (prefix, names) = match (&target.domain, &target.route) {
        (Some(domain), route) => (Some(domain.clone()), unnamed(route)),
        (None, SelfRoute::Deployment) => (Some(home.to_owned()), Vec::new()),
        (None, route) => (None, named(route, store)),
    };
    prefix
        .into_iter()
        .chain(names)
        .map(crate::i18n::inside)
        .collect()
}

/// The DM a link to `target` names, whose title its name reads: a DM the store lacks is read on
/// demand, where every community channel the reader may see is already held.
pub fn link_dm(target: &SelfLinkTarget) -> Option<ChannelId> {
    if target.domain.is_some() {
        return None;
    }
    let place = match &target.route {
        SelfRoute::Channel { place }
        | SelfRoute::Message { place, .. }
        | SelfRoute::Thread { place, .. } => place,
        SelfRoute::Deployment
        | SelfRoute::Community { .. }
        | SelfRoute::Dms
        | SelfRoute::Invite { .. }
        | SelfRoute::Registration { .. }
        | SelfRoute::Admin { .. }
        | SelfRoute::BotAdd { .. }
        | SelfRoute::Attributions => return None,
    };
    match place.community {
        Some(_) => None,
        None => id(&place.channel),
    }
}

/// The topics whose records a link to `target` is named by ([`link_names`]), whose change may
/// change its name: what shows it is laid out again on them.
pub fn link_topics(target: &SelfLinkTarget) -> Vec<Topic> {
    if target.domain.is_some() {
        return Vec::new();
    }
    let place = |place: &Place| {
        let community = place
            .community
            .as_deref()
            .and_then(id::<CommunityId>)
            .map(Topic::Community);
        community
            .into_iter()
            .chain(id::<ChannelId>(&place.channel).map(Topic::Channel))
            .collect::<Vec<_>>()
    };
    match &target.route {
        SelfRoute::Community { community } => id::<CommunityId>(community)
            .map(Topic::Community)
            .into_iter()
            .collect(),
        SelfRoute::Channel { place: at } | SelfRoute::Thread { place: at, .. } => place(at),
        SelfRoute::Message { place: at, message } => {
            let mut topics = place(at);
            if let Some(message) = id::<MessageId>(message) {
                topics.extend([Topic::Message(message), Topic::Link(message)]);
            }
            topics
        }
        SelfRoute::BotAdd { bot, .. } => id::<UserId>(bot).map(Topic::User).into_iter().collect(),
        SelfRoute::Deployment
        | SelfRoute::Dms
        | SelfRoute::Invite { .. }
        | SelfRoute::Registration { .. }
        | SelfRoute::Admin { .. }
        | SelfRoute::Attributions => Vec::new(),
    }
}

/// What a route of the home is called by the records its ids name (`RoutePath`).
fn named(route: &SelfRoute, store: &RecordStore) -> Vec<String> {
    match route {
        SelfRoute::Community { community } => vec![community_name(community, store)],
        SelfRoute::Channel { place } => place_names(place, store),
        SelfRoute::Message { place, message } => {
            let mut names = place_names(place, store);
            names.push(message_name(message, place, store));
            names
        }
        // A thread has no name of its own; its starter message names it.
        SelfRoute::Thread { place, .. } => {
            let mut names = place_names(place, store);
            names.push(tr::self_links::thread());
            names
        }
        SelfRoute::BotAdd { bot, .. } => vec![
            id::<UserId>(bot)
                .and_then(|bot| store.user(bot))
                .map_or_else(tr::self_links::bot, |bot| shown_name(bot).to_owned()),
            tr::self_links::add_bot(),
        ],
        SelfRoute::Deployment
        | SelfRoute::Dms
        | SelfRoute::Invite { .. }
        | SelfRoute::Registration { .. }
        | SelfRoute::Admin { .. }
        | SelfRoute::Attributions => unnamed(route),
    }
}

/// What a route is called without reading any record: a word for each thing it names.
fn unnamed(route: &SelfRoute) -> Vec<String> {
    let place = |place: &Place| match place.community {
        Some(_) => vec![tr::self_links::community(), tr::self_links::channel()],
        None => vec![tr::self_links::direct_message()],
    };
    let with = |mut names: Vec<String>, last: String| {
        names.push(last);
        names
    };
    match route {
        SelfRoute::Deployment => Vec::new(),
        SelfRoute::Community { .. } => vec![tr::self_links::community()],
        SelfRoute::Channel { place: at } => place(at),
        SelfRoute::Message { place: at, .. } => with(place(at), tr::self_links::message()),
        SelfRoute::Thread { place: at, .. } => with(place(at), tr::self_links::thread()),
        SelfRoute::Dms => vec![tr::self_links::direct_messages()],
        SelfRoute::Invite { code } => vec![tr::self_links::invite(), code.clone()],
        SelfRoute::Registration { code } => {
            vec![tr::self_links::registration_invite(), code.clone()]
        }
        SelfRoute::Admin { tab } => {
            let tab = tab.as_deref().and_then(AdminTab::of_segment);
            [tr::admin::title()]
                .into_iter()
                .chain(tab.map(tab_label))
                .collect()
        }
        SelfRoute::BotAdd { .. } => vec![tr::self_links::bot(), tr::self_links::add_bot()],
        SelfRoute::Attributions => vec![tr::about::attributions()],
    }
}

fn community_name(community: &str, store: &RecordStore) -> String {
    id::<CommunityId>(community)
        .and_then(|community| store.community(community))
        .map_or_else(tr::self_links::community, |community| {
            community.name.clone()
        })
}

/// A community's channel by the community's name and its own; a DM by the people in it.
fn place_names(place: &Place, store: &RecordStore) -> Vec<String> {
    let channel = id::<ChannelId>(&place.channel).and_then(|channel| store.channel(channel));
    match &place.community {
        Some(community) => vec![
            community_name(community, store),
            channel.map_or_else(tr::self_links::channel, |channel| channel.name.clone()),
        ],
        None => vec![
            channel.map_or_else(tr::self_links::direct_message, |channel| {
                dm_title_of(store, channel)
            }),
        ],
    }
}

/// A message by whom it is from, as the store holds it: a message a body links to comes with
/// the read of that body's links, which also says when it is deleted.
fn message_name(message: &str, place: &Place, store: &RecordStore) -> String {
    let Some(message) = id::<MessageId>(message) else {
        return tr::self_links::message();
    };
    if let Some(held) = store.message(message) {
        let community = place.community.as_deref().and_then(id::<CommunityId>);
        let name = community
            .and_then(|community| store.nickname(community, held.author))
            .map(str::to_owned)
            .or_else(|| {
                store
                    .user(held.author)
                    .map(|user| shown_name(user).to_owned())
            })
            .unwrap_or_else(tr::unknown_user);
        return tr::self_links::message_from(name);
    }
    match store.linked_message(message).map(|link| link.state) {
        Some(LinkedState::Deleted) => tr::self_links::deleted_message(),
        // A state this build cannot read names the message as one whose state is unknown.
        Some(LinkedState::Available | LinkedState::Unavailable | LinkedState::Unrecognized)
        | None => tr::self_links::message(),
    }
}

fn channel(
    place: &Place,
    message: Option<MessageId>,
    thread: Option<ChannelId>,
) -> Option<Destination> {
    let community = match &place.community {
        Some(community) => Some(id(community)?),
        None => None,
    };
    Some(Destination::Channel {
        community,
        channel: id(&place.channel)?,
        message,
        thread,
    })
}

/// An id as a route writes it; the routes match only UUIDs, so `None` only for a route made
/// by hand.
fn id<T: From<Uuid>>(written: &str) -> Option<T> {
    Uuid::parse_str(written).ok().map(T::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_client_markup::{KnownHosts, LinkTarget, link_target};

    const COMMUNITY: &str = "01a0da3e-2ad1-71c3-9f7a-c8e1c917695f";
    const CHANNEL: &str = "01a0da3e-2ad6-7371-aa93-f00b2c6d541e";
    const MESSAGE: &str = "01a0dbf0-e813-7371-9e7c-86ae12110432";

    fn hosts() -> KnownHosts {
        KnownHosts {
            home: vec!["chat.example".to_owned()],
            foreign: vec!["other.example".to_owned()],
        }
    }

    fn opened(href: &str) -> Option<Destination> {
        match link_target(href, &hosts()) {
            LinkTarget::SelfLink(target) => destination(&target),
            other => panic!("{href} is not a self link but {other:?}"),
        }
    }

    fn uuid<T: From<Uuid>>(written: &str) -> T {
        T::from(Uuid::parse_str(written).unwrap())
    }

    const ME: &str = "01a0da3e-0000-7000-8000-000000000001";
    const PAL: &str = "01a0da3e-0000-7000-8000-000000000002";
    const DM: &str = "01a0da3e-0000-7000-8000-0000000000d1";
    const GONE: &str = "01a0dbf0-e813-7371-9e7c-86ae12110433";

    fn target(href: &str) -> SelfLinkTarget {
        match link_target(href, &hosts()) {
            LinkTarget::SelfLink(target) => target,
            other => panic!("{href} is not a self link but {other:?}"),
        }
    }

    /// A store holding the caller, a pal, a community and its channel, a DM with the pal, and a
    /// message of the pal's.
    fn store() -> RecordStore {
        use crate::testing::record;
        use aspen_client_api::Included;
        use serde_json::json;
        let mut store = RecordStore::new(std::rc::Rc::new(|| 0));
        store.bootstrap(
            record("user", json!({ "id": ME, "name": "me" })),
            vec![record(
                "community",
                json!({ "id": COMMUNITY, "name": "Gardeners" }),
            )],
            Included {
                users: Some(vec![record("user", json!({ "id": PAL, "name": "pal" }))]),
                channels: Some(vec![
                    record(
                        "channel",
                        json!({ "id": CHANNEL, "name": "general", "community": COMMUNITY }),
                    ),
                    record(
                        "channel",
                        json!({
                            "id": DM, "name": "", "community": null, "type": "dm",
                            "recipients": [ME, PAL],
                        }),
                    ),
                ]),
                ..Included::default()
            },
            None,
        );
        store.ingest(
            Included {
                messages: Some(vec![record(
                    "message",
                    json!({ "id": MESSAGE, "channelId": CHANNEL, "author": PAL }),
                )]),
                linked_messages: Some(vec![
                    serde_json::from_value(
                        json!({ "id": GONE, "community": COMMUNITY, "state": "deleted" }),
                    )
                    .unwrap(),
                ]),
                ..Included::default()
            },
            None,
        );
        store
    }

    fn named(href: &str) -> Vec<String> {
        link_names(&target(href), &store(), "chat.example")
    }

    #[test]
    fn a_link_is_named_by_what_its_ids_stand_for() {
        let place = format!("https://chat.example/communities/{COMMUNITY}/channels/{CHANNEL}");
        assert_eq!(
            named(&format!("https://chat.example/communities/{COMMUNITY}")),
            ["Gardeners"]
        );
        assert_eq!(named(&place), ["Gardeners", "general"]);
        // A tab of the dashboard is named after the dashboard; one it does not have is not.
        assert_eq!(
            named("https://chat.example/admin/reports"),
            [tr::admin::title(), tr::reports::title()]
        );
        assert_eq!(
            named("https://chat.example/admin/nonsense"),
            [tr::admin::title()]
        );
        assert_eq!(
            named(&format!("{place}/messages/{MESSAGE}")),
            [
                "Gardeners".to_owned(),
                "general".to_owned(),
                tr::self_links::message_from("pal")
            ]
        );
        assert_eq!(
            named(&format!("{place}/messages/{GONE}"))[2],
            tr::self_links::deleted_message()
        );
        assert_eq!(named(&format!("https://chat.example/dms/{DM}")), ["pal"]);
        assert_eq!(named("https://chat.example/"), ["chat.example"]);
        assert_eq!(
            link_topics(&target(&format!("{place}/messages/{MESSAGE}"))),
            [
                Topic::Community(uuid(COMMUNITY)),
                Topic::Channel(uuid(CHANNEL)),
                Topic::Message(uuid(MESSAGE)),
                Topic::Link(uuid(MESSAGE)),
            ]
        );
    }

    #[test]
    fn what_the_store_lacks_is_named_in_words() {
        let community = "01a0da3e-2ad1-71c3-9f7a-000000000009";
        let channel = "01a0da3e-2ad6-7371-aa93-000000000009";
        let message = "01a0dbf0-e813-7371-9e7c-000000000009";
        assert_eq!(
            named(&format!(
                "https://chat.example/communities/{community}/channels/{channel}/messages/{message}"
            )),
            [
                tr::self_links::community(),
                tr::self_links::channel(),
                tr::self_links::message()
            ]
        );
        let dm = "01a0da3e-0000-7000-8000-0000000000d9";
        let link = format!("https://chat.example/dms/{dm}");
        assert_eq!(named(&link), [tr::self_links::direct_message()]);
        assert_eq!(link_dm(&target(&link)), Some(uuid(dm)));
        assert_eq!(link_topics(&target(&link)), [Topic::Channel(uuid(dm))]);
    }

    #[test]
    fn another_deployments_link_is_led_by_its_domain_and_named_in_words() {
        assert_eq!(
            named(&format!("https://other.example/communities/{COMMUNITY}")),
            ["other.example".to_owned(), tr::self_links::community()]
        );
        assert_eq!(
            link_dm(&target(&format!("https://other.example/dms/{DM}"))),
            None
        );
    }

    #[test]
    fn each_route_of_the_home_opens_its_screen() {
        assert_eq!(opened("https://chat.example/"), Some(Destination::Home));
        assert_eq!(
            opened(&format!("https://chat.example/communities/{COMMUNITY}")),
            Some(Destination::Community(uuid(COMMUNITY)))
        );
        assert_eq!(
            opened(&format!(
                "https://chat.example/communities/{COMMUNITY}/channels/{CHANNEL}/messages/{MESSAGE}"
            )),
            Some(Destination::Channel {
                community: Some(uuid(COMMUNITY)),
                channel: uuid(CHANNEL),
                message: Some(uuid(MESSAGE)),
                thread: None,
            })
        );
        assert_eq!(
            opened(&format!(
                "https://chat.example/dms/{CHANNEL}/threads/{MESSAGE}"
            )),
            Some(Destination::Channel {
                community: None,
                channel: uuid(CHANNEL),
                message: None,
                thread: Some(uuid(MESSAGE)),
            })
        );
        assert_eq!(opened("https://chat.example/dms"), Some(Destination::Dms));
        assert_eq!(
            opened("https://chat.example/invite/abc123"),
            Some(Destination::Invite("abc123".to_owned()))
        );
        assert_eq!(
            opened("https://chat.example/register?invite=abc123"),
            Some(Destination::Registration("abc123".to_owned()))
        );
        assert_eq!(
            opened(&format!(
                "https://chat.example/bots/{MESSAGE}/add?permissions=sendMessages,nonsense"
            )),
            Some(Destination::BotAdd {
                bot: uuid(MESSAGE),
                permissions: vec![Permission::SendMessages],
            })
        );
        assert_eq!(
            opened("https://chat.example/admin"),
            Some(Destination::Admin(None))
        );
        assert_eq!(
            opened("https://chat.example/admin/reportCategories"),
            Some(Destination::Admin(Some(AdminTab::ReportCategories)))
        );
        // A tab the dashboard does not have opens it at the first the caller may open.
        assert_eq!(
            opened("https://chat.example/admin/nonsense"),
            Some(Destination::Admin(None))
        );
    }

    #[test]
    fn what_this_client_cannot_show_opens_elsewhere() {
        assert_eq!(opened("https://chat.example/attributions"), None);
    }

    #[test]
    fn another_deployments_route_opens_there() {
        let community = Some(Destination::At {
            domain: "other.example".to_owned(),
            to: Box::new(Destination::Community(uuid(COMMUNITY))),
        });
        assert_eq!(
            opened(&format!("https://other.example/communities/{COMMUNITY}")),
            community
        );
        assert_eq!(
            opened(&format!(
                "https://chat.example/at/other.example/communities/{COMMUNITY}"
            )),
            community
        );
        assert_eq!(
            opened("https://chat.example/at/other.example/dms"),
            Some(Destination::At {
                domain: "other.example".to_owned(),
                to: Box::new(Destination::Dms),
            })
        );
        // Another deployment's dashboard is drawn by that deployment's web client alone.
        let dashboard = SelfLinkTarget {
            domain: Some("other.example".to_owned()),
            route: SelfRoute::Admin {
                tab: Some("reports".to_owned()),
            },
        };
        assert_eq!(destination(&dashboard), None);
    }

    #[test]
    fn an_invite_opens_on_the_deployment_it_names() {
        let invite = Destination::Invite("abc".to_owned());
        let abroad = |domain: &str| invite.clone().at(Some(domain));
        // Reached at its own address, and named among deployments by its domain, which the
        // invites it shares name with `?at=`.
        let home = ["localhost:8000".to_owned(), "chat.example".to_owned()];
        assert_eq!(invite_destination("abc", "chat.example", &home), invite);
        assert_eq!(invite_destination("abc", "Chat.Example", &home), invite);
        assert_eq!(invite_destination("abc", "localhost:8000", &home), invite);
        assert_eq!(
            invite_destination("abc", "Other.Example", &home),
            abroad("other.example")
        );
        assert_eq!(
            invite_destination("abc", "chat.example:8443", &home),
            abroad("chat.example:8443")
        );
        // A home that takes no part in federation goes by its address alone.
        let unnamed = ["localhost:8000".to_owned()];
        assert_eq!(
            invite_destination("abc", "chat.example", &unnamed),
            abroad("chat.example")
        );
    }

    #[test]
    fn the_home_is_named_by_its_host_and_port_in_lower_case() {
        assert_eq!(
            home_host("https://Chat.Example").as_deref(),
            Some("chat.example")
        );
        assert_eq!(
            home_host("https://chat.example:443/").as_deref(),
            Some("chat.example")
        );
        assert_eq!(
            home_host("http://127.0.0.1:19580").as_deref(),
            Some("127.0.0.1:19580")
        );
        assert_eq!(home_host("not an address"), None);
    }

    /// `parseAspenLink`'s shape for `link`, as `spec/markup/aspen_links.json` writes it.
    fn link_json(link: &AspenLink) -> serde_json::Value {
        use serde_json::json;
        match link {
            AspenLink::Invite { code, domain } => {
                json!({"kind": "invite", "invite": {"code": code, "domain": domain}})
            }
            AspenLink::Registration { code, domain } => {
                json!({"kind": "registration", "code": code, "domain": domain})
            }
            AspenLink::DeviceLink { server, id } => {
                json!({"kind": "deviceLink", "server": server, "id": id})
            }
            AspenLink::Channel {
                domain,
                community,
                channel,
            } => json!({
                "kind": "channel", "domain": domain, "community": community, "channel": channel,
            }),
            AspenLink::Dm { domain, channel } => {
                json!({"kind": "dm", "domain": domain, "channel": channel})
            }
        }
    }

    #[test]
    fn links_to_the_app_are_read_as_the_vectors_say() {
        let path = format!(
            "{}/../../../spec/markup/aspen_links.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let home: Vec<String> = serde_json::from_value(file["hosts"]["home"].clone()).unwrap();
        let cases = file["vectors"].as_array().unwrap();
        assert!(cases.len() >= 40, "{path} holds the vectors");
        let failures: Vec<String> = cases
            .iter()
            .filter_map(|case| {
                let input = case["input"].as_str().unwrap();
                let read = aspen_link(input, &home, false)
                    .as_ref()
                    .map_or(serde_json::Value::Null, link_json);
                (read != case["link"]).then(|| {
                    format!(
                        "{}: {input:?}\n  expected {}\n  got      {read}",
                        case["name"], case["link"]
                    )
                })
            })
            .collect();
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn a_bots_app_link_opens_its_add_screen() {
        assert_eq!(
            app_bot_add_destination(&format!(
                "aspen://app/bots/{MESSAGE}/add?permissions=sendMessages,nonsense"
            )),
            Some(Destination::BotAdd {
                bot: uuid(MESSAGE),
                permissions: vec![Permission::SendMessages],
            })
        );
        assert_eq!(
            app_bot_add_destination(&format!("aspen://app/bots/{MESSAGE}/add")),
            Some(Destination::BotAdd {
                bot: uuid(MESSAGE),
                permissions: Vec::new(),
            })
        );
        assert_eq!(
            app_bot_add_destination("aspen://app/bots/not-an-id/add"),
            None
        );
        assert_eq!(
            app_bot_add_destination(&format!("aspen://app/bots/{MESSAGE}/add/more")),
            None
        );
        assert_eq!(
            app_bot_add_destination(&format!("https://chat.example/bots/{MESSAGE}/add")),
            None
        );
    }

    #[test]
    fn only_the_apps_own_links_are_taken_from_the_system() {
        assert_eq!(
            app_link("aspen://app/invite/abc"),
            Some("aspen://app/invite/abc")
        );
        assert_eq!(app_link("aspen://app"), None);
        assert_eq!(app_link("aspen://apps/invite/abc"), None);
        assert_eq!(app_link("aspen://passkey/done"), None);
        assert_eq!(app_link("https://chat.example/invite/abc"), None);
        assert_eq!(app_link("--flag"), None);
        let longest = format!("aspen://app/{}", "a".repeat(APP_LINK_MAX_CHARS - 12));
        assert_eq!(app_link(&longest), Some(longest.as_str()));
        assert_eq!(app_link(&format!("{longest}a")), None);
    }

    #[test]
    fn a_link_opens_the_home_screen_it_names() {
        let home = vec!["chat.example".to_owned()];
        let open = |text: &str| {
            aspen_link(text, &home, false).and_then(|link| aspen_link_destination(&link, &home))
        };
        assert_eq!(
            open("aspen://app/invite/abc"),
            Some(Destination::Invite("abc".to_owned()))
        );
        assert_eq!(
            open("https://elsewhere.example/invite/abc?at=chat.example"),
            Some(Destination::Invite("abc".to_owned()))
        );
        // Another deployment's invite opens there, as `InviteScreen` goes on under `/at/`.
        assert_eq!(
            open("https://elsewhere.example/invite/abc"),
            Some(Destination::Invite("abc".to_owned()).at(Some("elsewhere.example")))
        );
        assert_eq!(
            open("aspen://app/invite/abc?at=elsewhere.example"),
            Some(Destination::Invite("abc".to_owned()).at(Some("elsewhere.example")))
        );
        assert_eq!(
            open("aspen://app/register?invite=abc"),
            Some(Destination::Registration("abc".to_owned()))
        );
        assert_eq!(
            open(&format!(
                "https://chat.example/communities/{COMMUNITY}/channels/{CHANNEL}"
            )),
            Some(Destination::Channel {
                community: Some(uuid(COMMUNITY)),
                channel: uuid(CHANNEL),
                message: None,
                thread: None,
            })
        );
        assert_eq!(
            open(&format!("aspen://app/dms/{DM}")),
            Some(Destination::Channel {
                community: None,
                channel: uuid(DM),
                message: None,
                thread: None,
            })
        );
        assert_eq!(
            open(&format!("aspen://app/at/other.example/dms/{DM}")),
            Some(Destination::At {
                domain: "other.example".to_owned(),
                to: Box::new(Destination::Channel {
                    community: None,
                    channel: uuid(DM),
                    message: None,
                    thread: None,
                }),
            })
        );
        assert_eq!(
            open(
                "aspen://app/device-link?server=chat.example#AbCdEfGhIjKlMnOpQrStUvWxYz0123456789"
            ),
            None
        );
    }

    #[test]
    fn a_page_opens_the_screen_its_address_names_and_comes_back_to_it() {
        let opens = |path: &str| {
            aspen_client_markup::links::page_route(&format!("https://chat.example{path}"))
                .and_then(|route| page_destination(&route))
        };
        let starter = Destination::StarterThread {
            community: Some(uuid(COMMUNITY)),
            channel: uuid(CHANNEL),
            starter: uuid(MESSAGE),
        };
        let starter_path =
            format!("/communities/{COMMUNITY}/channels/{CHANNEL}/messages/{MESSAGE}/thread");
        assert_eq!(opens(&starter_path), Some(starter.clone()));
        let abroad = format!("/at/other.example%3A8443/dms/{DM}/messages/{MESSAGE}/thread");
        let dm_starter = Destination::StarterThread {
            community: None,
            channel: uuid(DM),
            starter: uuid(MESSAGE),
        }
        .at(Some("other.example:8443"));
        assert_eq!(opens(&abroad), Some(dm_starter.clone()));
        assert_eq!(opens("/activity"), Some(Destination::Activity));
        assert_eq!(opens("/saved"), Some(Destination::Saved));
        assert_eq!(
            opens("/register?invite=abc"),
            Some(Destination::Registration("abc".to_owned()))
        );
        assert_eq!(opens("/register"), Some(Destination::Home));
        assert_eq!(opens("/privacy"), None);
        assert_eq!(opens("/attributions"), None);
        assert_eq!(opens("/sign-in/provider#flow=f&code=c"), None);

        // Every screen a path names is opened again by that path.
        for to in [
            Destination::Home,
            Destination::Community(uuid(COMMUNITY)),
            Destination::Channel {
                community: Some(uuid(COMMUNITY)),
                channel: uuid(CHANNEL),
                message: Some(uuid(MESSAGE)),
                thread: None,
            },
            Destination::Channel {
                community: None,
                channel: uuid(DM),
                message: None,
                thread: Some(uuid(CHANNEL)),
            },
            starter,
            dm_starter,
            Destination::Dms,
            Destination::Activity,
            Destination::Saved,
            Destination::Invite("abc".to_owned()),
            Destination::Registration("abc".to_owned()),
            Destination::BotAdd {
                bot: uuid(MESSAGE),
                permissions: vec![Permission::RemoveMembers],
            },
            Destination::Admin(None),
            Destination::Home.at(Some("other.example")),
            Destination::Invite("abc".to_owned()).at(Some("other.example")),
        ] {
            let path = page_path(&to).unwrap_or_else(|| panic!("{to:?} has no path"));
            assert_eq!(opens(&path), Some(to), "{path}");
        }
        assert_eq!(
            page_path(&Destination::Saved.at(Some("other.example"))),
            None
        );
    }
}
