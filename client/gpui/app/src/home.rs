//! A signed-in deployment: the caller's communities down the side, the channels of the one
//! chosen, and the conversation open.

use crate::conversation::Conversation;
use crate::failure::failure_text;
use aspen_client_core::composer::drafts::Drafts;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::net::{Client, Spawn, Storage};
use aspen_client_core::store::{RecordStore, Topic};
use aspen_client_core::sync::{Status, Sync, SyncListener};
use aspen_client_io::Io;
use aspen_wire::channel::ChannelType;
use aspen_wire::message_enum::{Channel, Message};
use aspen_wire::permissions::Permissions;
use aspen_wire::{ChannelId, CommunityId};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// What the sync told, carried to the window's thread. The sync tells its listener while it
/// writes the store, when no view may be updated, so each note waits for the window's turn.
enum Note {
    Changed(Vec<Topic>),
    Status,
}

struct Notes(mpsc::UnboundedSender<Note>);

impl SyncListener for Notes {
    fn changed(&self, topics: &[Topic]) {
        let _ = self.0.unbounded_send(Note::Changed(topics.to_vec()));
    }

    fn status(&self, _: Status) {
        let _ = self.0.unbounded_send(Note::Status);
    }

    fn arrived(&self, _: &Message, _: bool) {}
}

pub struct Home {
    sync: Sync,
    io: Io,
    /// What the caller wrote in each channel's box and did not send, kept on this device.
    drafts: Drafts,
    /// The community shown; `None` before the bootstrap names any, or when the caller belongs
    /// to none.
    community: Option<CommunityId>,
    conversation: Option<Entity<Conversation>>,
    signing_out: Option<Task<()>>,
    _notes: Task<()>,
}

impl Home {
    pub fn new(
        io: Io,
        storage: Rc<dyn Storage>,
        client: Client,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let executor = cx.foreground_executor().clone();
        let spawn: Spawn = Rc::new(move |future| executor.spawn(future).detach());
        let sync = Sync::new(client, Rc::new(io.clone()), Rc::new(io.clone()), spawn)
            .expect("a deployment signed in to has an http or https origin");
        let (sender, mut notes) = mpsc::unbounded();
        sync.listen(Rc::new(Notes(sender)));
        let notes = cx.spawn_in(window, async move |home, cx| {
            while let Some(first) = notes.next().await {
                // Everything told since the window last ran is taken together.
                let mut batch = vec![first];
                while let Ok(note) = notes.try_recv() {
                    batch.push(note);
                }
                if home
                    .update_in(cx, |home, window, cx| home.noted(batch, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        sync.start();
        Home {
            sync,
            io,
            drafts: Drafts::new(storage),
            community: None,
            conversation: None,
            signing_out: None,
            _notes: notes,
        }
    }

    fn noted(&mut self, notes: Vec<Note>, window: &mut Window, cx: &mut Context<Self>) {
        let mut topics = Vec::new();
        for note in notes {
            match note {
                Note::Changed(changed) => topics.extend(changed),
                Note::Status => {}
            }
        }
        self.settle(window, cx);
        if let Some(conversation) = &self.conversation {
            conversation.update(cx, |conversation, cx| conversation.changed(&topics, cx));
        }
        cx.notify();
    }

    /// Keeps what is shown among what the caller holds: the first community when the one shown
    /// is gone or none was chosen, and its opening channel when the open one is gone.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (community, channel) = {
            let store = self.sync.store();
            let community = self
                .community
                .filter(|id| store.is_member(*id))
                .or_else(|| store.communities().first().map(|community| community.id));
            let open = self
                .conversation
                .as_ref()
                .map(|conversation| conversation.read(cx).channel())
                .filter(|channel| {
                    community.is_some_and(|community| {
                        text_channels(&store, community)
                            .iter()
                            .any(|c| c.id == *channel)
                    })
                });
            let channel = open.or_else(|| community.and_then(|c| opening_channel(&store, c)));
            (community, channel)
        };
        self.community = community;
        self.open(channel, window, cx);
    }

    fn choose_community(
        &mut self,
        community: CommunityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.community == Some(community) {
            return;
        }
        self.community = Some(community);
        let channel = opening_channel(&self.sync.store(), community);
        self.open(channel, window, cx);
        cx.notify();
    }

    fn open(&mut self, channel: Option<ChannelId>, window: &mut Window, cx: &mut Context<Self>) {
        let open = self
            .conversation
            .as_ref()
            .map(|conversation| conversation.read(cx).channel());
        if open == channel {
            return;
        }
        self.conversation = channel.map(|channel| {
            let sync = self.sync.clone();
            let (io, drafts) = (self.io.clone(), self.drafts.clone());
            cx.new(|cx| Conversation::new(sync, io, drafts, channel, window, cx))
        });
        cx.notify();
    }

    /// Revokes the session. `Root` leaves this screen when the client reports the session
    /// ended, as it does for a refresh token the deployment refuses, so nothing more is done
    /// here.
    fn sign_out(&mut self, cx: &mut Context<Self>) {
        let client = self.sync.client().clone();
        self.signing_out = Some(cx.spawn(async move |_, _| client.logout().await));
        cx.notify();
    }

    fn rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.sync.store();
        let communities: Vec<(CommunityId, SharedString)> = store
            .communities()
            .iter()
            .map(|community| (community.id, community.name.clone().into()))
            .collect();
        drop(store);
        v_flex()
            .id("communities")
            .w(rems(4.5))
            .h_full()
            .flex_none()
            .p_2()
            .gap_2()
            .items_center()
            .overflow_y_scroll()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .children(communities.into_iter().map(|(id, name)| {
                let initial: SharedString = name
                    .chars()
                    .next()
                    .map(String::from)
                    .unwrap_or_default()
                    .into();
                Button::new(ElementId::Name(format!("community-{}", id.0).into()))
                    .size(rems(3.))
                    .rounded(px(14.))
                    .label(initial)
                    .accessibility_label(name.clone())
                    .tooltip(name)
                    .selected(self.community == Some(id))
                    .aria_selected(self.community == Some(id))
                    .on_click(
                        cx.listener(move |home, _, window, cx| {
                            home.choose_community(id, window, cx)
                        }),
                    )
            }))
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self
            .conversation
            .as_ref()
            .map(|conversation| conversation.read(cx).channel());
        let store = self.sync.store();
        let heading: Option<SharedString> = self
            .community
            .and_then(|id| store.community(id))
            .map(|community| community.name.clone().into());
        let channels: Vec<(ChannelId, SharedString)> = self
            .community
            .map(|community| {
                text_channels(&store, community)
                    .iter()
                    .map(|channel| (channel.id, channel.name.clone().into()))
                    .collect()
            })
            .unwrap_or_default();
        let me: SharedString = store
            .me()
            .map(shown_name)
            .unwrap_or_default()
            .to_owned()
            .into();
        drop(store);
        let empty = self.community.is_some() && channels.is_empty();
        v_flex()
            .w(rems(15.))
            .h_full()
            .flex_none()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .px_3()
                    .py_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .font_semibold()
                    .child(heading.unwrap_or_default()),
            )
            .child(
                v_flex()
                    .id("channels")
                    .flex_1()
                    .p_2()
                    .gap_0p5()
                    .overflow_y_scroll()
                    .when(empty, |list| {
                        list.child(
                            div()
                                .p_2()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(tr::no_channels()),
                        )
                    })
                    .children(channels.into_iter().map(|(id, name)| {
                        // A child rather than a label, which a button centres.
                        Button::new(ElementId::Name(format!("channel-{}", id.0).into()))
                            .ghost()
                            .w_full()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(SharedString::from(format!("# {name}"))),
                            )
                            .accessibility_label(name)
                            .selected(open == Some(id))
                            .aria_selected(open == Some(id))
                            .on_click(cx.listener(move |home, _, window, cx| {
                                home.open(Some(id), window, cx)
                            }))
                    })),
            )
            .child(
                h_flex()
                    .p_2()
                    .gap_2()
                    .justify_between()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().text_sm().truncate().child(me))
                    .child(
                        Button::new("sign-out")
                            .danger()
                            .compact()
                            .label(tr::sign_out())
                            .disabled(self.signing_out.is_some())
                            .on_click(cx.listener(|home, _, _, cx| home.sign_out(cx))),
                    ),
            )
    }

    /// The sync's state, when it is not simply live.
    fn status_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text = match self.sync.status() {
            Status::Live | Status::Stopped => return None,
            Status::Bootstrapping => tr::sync_status::bootstrapping(),
            Status::Connecting => tr::sync_status::connecting(),
            Status::Reconnecting => tr::sync_status::reconnecting(),
            Status::Resyncing => tr::sync_status::resyncing(),
            Status::Failed => match self.sync.last_error() {
                Some(error) => failure_text(&error, self.sync.client().base_url()),
                None => tr::sync_status::reconnecting(),
            },
        };
        let failed = self.sync.status() == Status::Failed;
        Some(
            h_flex()
                .px_3()
                .py_1()
                .gap_2()
                .text_sm()
                .bg(cx.theme().muted)
                .text_color(cx.theme().muted_foreground)
                .child(text)
                .when(failed, |line| {
                    line.child(
                        Button::new("sync-retry")
                            .compact()
                            .label(tr::saved_sign_ins::try_again())
                            .on_click(cx.listener(|home, _, _, cx| {
                                home.sync.start();
                                cx.notify();
                            })),
                    )
                })
                .into_any_element(),
        )
    }
}

/// The community's text channels the caller may view, in the order its sidebar lists them.
fn text_channels(store: &RecordStore, community: CommunityId) -> Vec<&Channel> {
    store
        .channels(community)
        .into_iter()
        .filter(|channel| channel.ty == ChannelType::Text)
        .filter(|channel| {
            store
                .channel_access(channel.id)
                .contains(Permissions::VIEW_CHANNEL)
        })
        .collect()
}

/// The channel a community opens on: its default channel when the caller may view it, and its
/// first text channel otherwise.
fn opening_channel(store: &RecordStore, community: CommunityId) -> Option<ChannelId> {
    let channels = text_channels(store, community);
    let default = store
        .community(community)
        .and_then(|community| community.default_channel);
    default
        .filter(|default| channels.iter().any(|channel| channel.id == *default))
        .or_else(|| channels.first().map(|channel| channel.id))
}

impl Render for Home {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.status_line(cx);
        let main = match &self.conversation {
            Some(conversation) => conversation.clone().into_any_element(),
            None => div().flex_1().into_any_element(),
        };
        h_flex()
            .size_full()
            .child(self.rail(cx))
            .child(self.sidebar(cx))
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .children(status)
                    .child(main),
            )
    }
}
