//! Where a link to the app leads in this client: the screen of each route the TypeScript
//! client's router has (`router.tsx`), as `selfLinkRoute` (`selfLinks.ts`) opens a link to a
//! deployment the reader uses, and an invite that names the home (`InviteMessageLink`). What
//! this client has no screen for leaves the app for the system's browser, at the deployment's
//! web client, which serves every route.

use aspen_client_markup::links::{Place, SelfLinkTarget, SelfRoute};
use aspen_wire::{ChannelId, CommunityId, MessageId};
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
    /// `/dms`: the caller's DMs.
    Dms,
    /// `/invite/{code}`: what an invite of the home leads to, to join it.
    Invite(String),
    /// `/register?invite={code}` signed in: the community invite a dual registration invite
    /// carries, or home.
    Registration(String),
}

/// Where `target`, a link to a deployment the reader uses, opens in this client; `None` for a
/// route it has no screen for (the dashboard, adding a bot, attributions) and for another
/// deployment than the home, which this client does not sign in to: those open in the
/// system's browser.
pub fn destination(target: &SelfLinkTarget) -> Option<Destination> {
    if target.domain.is_some() {
        return None;
    }
    match &target.route {
        SelfRoute::Deployment => Some(Destination::Home),
        SelfRoute::Community { community } => id(community).map(Destination::Community),
        SelfRoute::Channel { place } => channel(place, None, None),
        SelfRoute::Message { place, message } => channel(place, Some(id(message)?), None),
        SelfRoute::Thread { place, thread } => channel(place, None, Some(id(thread)?)),
        SelfRoute::Dms => Some(Destination::Dms),
        SelfRoute::Invite { code } => Some(Destination::Invite(code.clone())),
        SelfRoute::Registration { code } => Some(Destination::Registration(code.clone())),
        SelfRoute::Admin { .. } | SelfRoute::BotAdd { .. } | SelfRoute::Attributions => None,
    }
}

/// Where an invite link that names its deployment opens: the home's invite screen when
/// `domain` is the home's (`home_domain`, as a link names it: host and port, in lower case);
/// `None` for another deployment's, which opens in the browser.
pub fn invite_destination(code: &str, domain: &str, home_domain: &str) -> Option<Destination> {
    (domain == home_domain).then(|| Destination::Invite(code.to_owned()))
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
    }

    #[test]
    fn what_this_client_cannot_show_opens_elsewhere() {
        assert_eq!(opened("https://chat.example/admin/reports"), None);
        assert_eq!(opened("https://chat.example/attributions"), None);
        assert_eq!(
            opened(&format!("https://chat.example/bots/{MESSAGE}/add")),
            None
        );
        assert_eq!(
            opened(&format!("https://other.example/communities/{COMMUNITY}")),
            None
        );
        assert_eq!(
            opened(&format!(
                "https://chat.example/at/other.example/communities/{COMMUNITY}"
            )),
            None
        );
    }

    #[test]
    fn an_invite_opens_here_only_when_it_names_the_home() {
        assert_eq!(
            invite_destination("abc", "chat.example", "chat.example"),
            Some(Destination::Invite("abc".to_owned()))
        );
        assert_eq!(
            invite_destination("abc", "other.example", "chat.example"),
            None
        );
    }
}
