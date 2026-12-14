//! One channel's conversation: its loaded window of messages, newest at the bottom, and the
//! composer beneath.

use crate::failure::failure_text;
use aspen_client_core::i18n::{reads_right_to_left, tr};
use aspen_client_core::identity::shown_name;
use aspen_client_core::store::Topic;
use aspen_client_core::sync::Sync;
use aspen_wire::message_enum::Message;
use aspen_wire::{ChannelId, MessageId};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, StyledExt, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// How many messages above the top of the view a scroll may come within before the page above
/// is read, so it is usually in place by the time it is scrolled to.
const OLDER_WITHIN: usize = 10;
/// How far past the visible rows the list lays messages out, so a scroll shows them at once.
const OVERDRAW: Pixels = px(800.);
/// A message follows on from the one before, under its heading, when the same person sent it
/// within this long.
const GROUPED_WITHIN_SECONDS: i64 = 7 * 60;

pub struct Conversation {
    sync: Sync,
    channel: ChannelId,
    /// The window's messages as the list holds them, oldest first.
    ids: Vec<MessageId>,
    list: ListState,
    composer: Entity<TextareaState>,
    /// What went wrong with the last read or send, shown until the next succeeds.
    failure: Option<String>,
    loading: Option<Task<()>>,
    _composer: Subscription,
}

impl Conversation {
    pub fn new(
        sync: Sync,
        channel: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = sync
            .store()
            .channel(channel)
            .map(|channel| channel.name.clone())
            .unwrap_or_default();
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 10)
                .submit_on_enter(true)
                .placeholder(tr::message_placeholder(name))
        });
        let subscription =
            cx.subscribe_in(&composer, window, |conversation, _, event, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event {
                    conversation.send(window, cx);
                }
            });
        let list = ListState::new(0, ListAlignment::Bottom, OVERDRAW);
        let weak = cx.entity().downgrade();
        list.set_scroll_handler(move |event, _, cx| {
            if event.visible_range.start < OLDER_WITHIN {
                let _ = weak.update(cx, |conversation, cx| conversation.load_older(cx));
            }
        });
        let mut conversation = Conversation {
            sync,
            channel,
            ids: Vec::new(),
            list,
            composer,
            failure: None,
            loading: None,
            _composer: subscription,
        };
        conversation.refresh(cx);
        conversation.load_latest(cx);
        conversation
    }

    pub fn channel(&self) -> ChannelId {
        self.channel
    }

    /// Follows what the store changed: the window grown or replaced, and messages edited, whose
    /// rows are laid out again.
    pub fn changed(&mut self, topics: &[Topic], cx: &mut Context<Self>) {
        if topics.contains(&Topic::Messages(self.channel)) {
            self.refresh(cx);
        }
        for topic in topics {
            if let Topic::Message(id) = topic
                && let Some(at) = self.ids.iter().position(|held| held == id)
            {
                self.list.splice(at..at + 1, 1);
            }
        }
        cx.notify();
    }

    /// Takes the store's window into the list, keeping the scroll where it is: a page read above
    /// or messages arriving below are spliced in, and anything else replaces the list.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let ids = self
            .sync
            .store()
            .messages(self.channel)
            .map(|window| window.ids.clone())
            .unwrap_or_default();
        if ids == self.ids {
            return;
        }
        let old = self.ids.len();
        if old > 0 && ids.ends_with(&self.ids) {
            self.list.splice(0..0, ids.len() - old);
        } else if old > 0 && ids.starts_with(&self.ids) {
            self.list.splice(old..old, ids.len() - old);
        } else {
            self.list.reset(ids.len());
        }
        self.ids = ids;
        cx.notify();
    }

    fn load_latest(&mut self, cx: &mut Context<Self>) {
        let load = self.sync.load_latest(self.channel);
        self.await_load(load, cx);
    }

    fn load_older(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_some() {
            return;
        }
        let has_older = self
            .sync
            .store()
            .messages(self.channel)
            .is_some_and(|window| window.has_older);
        if has_older {
            let load = self.sync.load_older(self.channel);
            self.await_load(load, cx);
        }
    }

    fn await_load(&mut self, load: aspen_client_core::sync::WindowLoad, cx: &mut Context<Self>) {
        self.loading = Some(cx.spawn(async move |conversation, cx| {
            let result = load.await;
            let _ = conversation.update(cx, |conversation, cx| {
                conversation.loading = None;
                conversation.failure = result
                    .err()
                    .map(|error| failure_text(&error, conversation.sync.client().base_url()));
                cx.notify();
            });
        }));
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let content = self.composer.read(cx).value().to_string();
        if content.trim().is_empty() {
            return;
        }
        self.composer
            .update(cx, |composer, cx| composer.set_value("", window, cx));
        let sync = self.sync.clone();
        let channel = self.channel;
        cx.spawn_in(window, async move |conversation, cx| {
            let sent = sync.send_message(channel, content.clone(), None).await;
            let _ = conversation.update_in(cx, |conversation, window, cx| {
                match sent {
                    Ok(_) => conversation.failure = None,
                    Err(error) => {
                        conversation.failure =
                            Some(failure_text(&error, conversation.sync.client().base_url()));
                        // The draft comes back, unless something new was begun meanwhile.
                        if conversation.composer.read(cx).value().is_empty() {
                            conversation
                                .composer
                                .update(cx, |composer, cx| composer.set_value(content, window, cx));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn row(&self, at: usize) -> AnyElement {
        let store = self.sync.store();
        let Some(message) = self.ids.get(at).and_then(|id| store.message(*id)) else {
            return div().into_any_element();
        };
        let previous = at
            .checked_sub(1)
            .and_then(|before| self.ids.get(before))
            .and_then(|id| store.message(*id));
        let content: SharedString = message.content.clone().into();
        let body = div()
            .text_sm()
            .whitespace_normal()
            .when(reads_right_to_left(&content), |body| body.text_right())
            .child(content);
        if previous.is_some_and(|previous| follows_on(previous, message)) {
            return div()
                .px_4()
                .pl(rems(4.))
                .py_0p5()
                .child(body)
                .into_any_element();
        }
        let community = store
            .channel(self.channel)
            .and_then(|channel| channel.community);
        let author: SharedString = store
            .user(message.author)
            .map(|user| {
                community
                    .and_then(|community| store.nickname(community, user.id))
                    .unwrap_or_else(|| shown_name(user))
                    .to_owned()
            })
            .unwrap_or_default()
            .into();
        v_flex()
            .px_4()
            .pl(rems(4.))
            .pt_3()
            .pb_0p5()
            .child(div().text_sm().font_semibold().child(author))
            .child(body)
            .into_any_element()
    }
}

/// Whether `message` is drawn under `previous`'s heading: the same author, soon after.
fn follows_on(previous: &Message, message: &Message) -> bool {
    previous.author == message.author
        && (message.timestamp - previous.timestamp).num_seconds() < GROUPED_WITHIN_SECONDS
}

impl Render for Conversation {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let messages = list(self.list.clone(), move |at, _, cx| entity.read(cx).row(at))
            .flex_1()
            .size_full();
        v_flex()
            .flex_1()
            .size_full()
            .min_h_0()
            .child(messages)
            .children(self.failure.clone().map(|failure| {
                div()
                    .px_4()
                    .py_1()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(failure)
            }))
            .child(
                div().p_3().child(
                    Textarea::new(&self.composer).aria_label(tr::message_placeholder(
                        self.sync
                            .store()
                            .channel(self.channel)
                            .map(|channel| channel.name.clone())
                            .unwrap_or_default(),
                    )),
                ),
            )
    }
}
