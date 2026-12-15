//! Going where a link leads (`Destination`), as the TypeScript client's routes do: a channel
//! or DM opened at its newest messages or around a message, with a thread beside it, and a
//! community at its landing channel. What the store does not hold yet is read first; what the
//! caller may not see is said in place of the channel (`CommunityScreen`'s and
//! `ChannelScreen`'s missing states).

use super::{Home, landing};
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::route::Destination;
use aspen_client_core::store::Missing;
use aspen_client_core::sync::Status;
use aspen_wire::channel::ChannelType;
use aspen_wire::message_enum::Channel;
use aspen_wire::{ChannelId, MessageId};
use gpui_kit::component::v_flex;
use gpui_kit::*;

/// What a link led to that the caller does not hold, said where the channel would be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Absent {
    /// A community they are not in, or one that is gone (`communityNotFound`).
    Community,
    /// A channel of a community that is gone, or not theirs to see (`channelNotFound`).
    Channel,
    /// A DM they are not in, or one that is gone (`dms.notFound`).
    Dm,
}

/// A record a link names, as far as the store can say.
enum Found {
    Here(Channel),
    /// The deployment said it is gone or not the caller's to see.
    Gone,
    /// Asked for, or to be asked for once the sync is live.
    Coming,
}

impl Home {
    /// Shows `destination` in place of what is shown.
    pub(crate) fn go(
        &mut self,
        destination: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.going = None;
        self.missing = None;
        match destination {
            Destination::Home => {
                self.dms = false;
                let (community, channel) = {
                    let store = self.sync.store();
                    let community = store.communities().first().map(|community| community.id);
                    (community, community.and_then(|c| landing(&store, c)))
                };
                self.community = community;
                self.open(channel, window, cx);
            }
            Destination::Dms => {
                self.dms = true;
                self.open(None, window, cx);
            }
            Destination::Community(_) | Destination::Channel { .. } => {
                self.going = Some(destination);
                self.arrive(window, cx);
            }
            Destination::Invite(code) => self.open_invite(code, window, cx),
            Destination::Registration(code) => self.open_registration(code, window, cx),
        }
        cx.notify();
    }

    /// Goes on to where a link leads once the store holds what it names, or says it is not
    /// there once the deployment says so.
    pub(super) fn arrive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(going) = self.going.clone() else {
            return;
        };
        let live = self.sync.status() == Status::Live;
        match going {
            Destination::Community(community) => {
                if self.sync.store().is_member(community) {
                    self.going = None;
                    self.dms = false;
                    self.community = Some(community);
                    let channel = landing(&self.sync.store(), community);
                    self.open(channel, window, cx);
                } else if live {
                    self.show_missing(Absent::Community, window, cx);
                }
            }
            Destination::Channel {
                community,
                channel,
                message,
                thread,
            } => {
                let absent = match community {
                    Some(community) if !self.sync.store().is_member(community) => {
                        // A channel of a community the caller is not in is not looked for: the
                        // community is what is missing, as `ChannelSidebarLayout` says.
                        if live {
                            self.show_missing(Absent::Community, window, cx);
                        }
                        return;
                    }
                    Some(_) => Absent::Channel,
                    None => Absent::Dm,
                };
                let held = match self.found(channel, live) {
                    Found::Here(held) => held,
                    Found::Gone => return self.show_missing(absent, window, cx),
                    Found::Coming => return,
                };
                // A thread is shown beside its channel, so a link to one as a channel opens it
                // there.
                if held.ty == ChannelType::Thread {
                    self.going = held.parent_channel.map(|parent| Destination::Channel {
                        community: held.community,
                        channel: parent,
                        message: None,
                        thread: Some(held.id),
                    });
                    return match self.going {
                        Some(_) => self.arrive(window, cx),
                        None => self.show_missing(absent, window, cx),
                    };
                }
                if let Some(community) = held.community
                    && !self.sync.store().is_member(community)
                {
                    return self.show_missing(Absent::Community, window, cx);
                }
                let starter = match thread.map(|thread| self.found(thread, live)) {
                    None | Some(Found::Gone) => None,
                    Some(Found::Here(thread)) => thread.starter_message,
                    Some(Found::Coming) => return,
                };
                self.going = None;
                self.dms = held.community.is_none();
                if held.community.is_some() {
                    self.community = held.community;
                }
                self.open_at(Some(held.id), message, window, cx);
                if let Some(starter) = starter {
                    self.open_thread(starter, window, cx);
                }
            }
            Destination::Home
            | Destination::Dms
            | Destination::Invite(_)
            | Destination::Registration(_) => self.going = None,
        }
        cx.notify();
    }

    /// The channel `id` as the store holds it, asking the deployment for it once the sync is
    /// live.
    fn found(&self, id: ChannelId, live: bool) -> Found {
        let store = self.sync.store();
        if let Some(channel) = store.channel(id) {
            return Found::Here(channel.clone());
        }
        if store.missing(Missing::Channel(id)) || store.channel_removed(id) {
            return Found::Gone;
        }
        drop(store);
        if live {
            self.sync.ensure_channel(id);
        }
        Found::Coming
    }

    fn show_missing(&mut self, absent: Absent, window: &mut Window, cx: &mut Context<Self>) {
        self.going = None;
        self.open(None, window, cx);
        self.dms = absent == Absent::Dm;
        self.missing = Some(absent);
        cx.notify();
    }

    /// Opens `channel` around `linked`, the message a link to it names, flashing it; an open
    /// channel is kept and brought to the message.
    pub(super) fn open_at(
        &mut self,
        channel: Option<ChannelId>,
        linked: Option<MessageId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.channel == channel
            && let (Some(message), Some(conversation)) = (linked, self.conversation.clone())
        {
            self.missing = None;
            self.close_thread(cx);
            conversation.update(cx, |conversation, cx| conversation.show_linked(message, cx));
            return;
        }
        self.linked = linked;
        self.open(channel, window, cx);
        self.linked = None;
    }

    /// What is said in place of a channel a link led to that is not there.
    pub(super) fn missing_screen(&self, absent: Absent, cx: &App) -> AnyElement {
        let tokens = cx.tokens();
        let text = match absent {
            Absent::Community => tr::community_not_found(),
            Absent::Channel => tr::channel_not_found(),
            Absent::Dm => tr::dms::not_found(),
        };
        v_flex()
            .id("missing")
            .role(Role::Main)
            .flex_1()
            .items_center()
            .justify_center()
            .p_6()
            .text_color(tokens.ink_muted)
            .child(
                div()
                    .id("missing-text")
                    .test_support()
                    .role(Role::Paragraph)
                    .aria_label(text.clone())
                    .text_center()
                    .child(text),
            )
            .into_any_element()
    }

    /// An invite of the home, on its web client until this client has an invite screen.
    fn open_invite(&mut self, code: String, _: &mut Window, cx: &mut Context<Self>) {
        self.open_on_web_client(&["invite", &code], None, cx);
    }

    /// A registration invite, on the home's web client until this client has its screen.
    fn open_registration(&mut self, code: String, _: &mut Window, cx: &mut Context<Self>) {
        self.open_on_web_client(&["register"], Some(("invite", &code)), cx);
    }

    fn open_on_web_client(&self, path: &[&str], query: Option<(&str, &str)>, cx: &App) {
        let Ok(mut url) = url::Url::parse(self.sync.client().base_url()) else {
            return;
        };
        if let Ok(mut segments) = url.path_segments_mut() {
            segments.pop_if_empty().extend(path);
        }
        if let Some((key, value)) = query {
            url.query_pairs_mut().append_pair(key, value);
        }
        cx.open_url(url.as_str());
    }
}
