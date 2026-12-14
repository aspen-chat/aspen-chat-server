//! One channel's conversation: its loaded window of messages, newest at the bottom, and the
//! composer beneath.

use crate::failure::failure_text;
use aspen_client_core::groups::{self, Candidate, Contents, GROUP_HEIGHT_SHARE, TextMetrics};
use aspen_client_core::i18n::{self, reads_right_to_left, tr};
use aspen_client_core::identity::shown_name;
use aspen_client_core::store::{RecordStore, Topic};
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::message::MessageKind;
use aspen_wire::message_enum::Message;
use aspen_wire::{ChannelId, MessageId};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};

/// How many messages above the top of the view a scroll may come within before the page above
/// is read, so it is usually in place by the time it is scrolled to.
const OLDER_WITHIN: usize = 10;
/// How far past the visible rows the list lays messages out, so a scroll shows them at once.
const OVERDRAW: Pixels = px(800.);
/// What a message's picture, and the gaps beside it, take of a row's width: the column its
/// text sets in begins after them.
const BESIDE_COLUMN: Rems = rems(4.);
const AVATAR: Rems = rems(2.25);

/// How the list was measured when its groups were last worked out.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ListMetrics {
    text: TextMetrics,
    /// From the list's top to the window's foot, past the composer, so a draft growing taller
    /// regroups nothing.
    height: f32,
}

pub struct Conversation {
    sync: Sync,
    io: Io,
    channel: ChannelId,
    /// The window's messages as the list holds them, oldest first.
    ids: Vec<MessageId>,
    list: ListState,
    composer: Entity<TextareaState>,
    /// What went wrong with the last read or send, shown until the next succeeds.
    failure: Option<String>,
    loading: Option<Task<()>>,
    /// The metrics the groups were worked out under; `None` until the list is laid out.
    metrics: Option<ListMetrics>,
    /// What each message in the window was decided to be, a continuation of the group above it
    /// or not, kept while it stays in the window (`groups::continuations`).
    decided: HashMap<MessageId, bool>,
    continuing: HashSet<MessageId>,
    _composer: Subscription,
}

impl Conversation {
    pub fn new(
        sync: Sync,
        io: Io,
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
            io,
            channel,
            ids: Vec::new(),
            list,
            composer,
            failure: None,
            loading: None,
            metrics: None,
            decided: HashMap::new(),
            continuing: HashSet::new(),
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
        let mut regroup = false;
        for topic in topics {
            if let Topic::Message(id) | Topic::Reactions(id) = topic
                && let Some(at) = self.ids.iter().position(|held| held == id)
            {
                self.list.remeasure_items(at..at + 1);
                regroup = true;
            }
        }
        if regroup {
            self.regroup();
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
        self.regroup();
        cx.notify();
    }

    /// Takes the list's size as it was last laid out, working the groups out afresh under new
    /// metrics. Whether the list has been laid out yet.
    fn measure(&mut self, window: &Window) -> bool {
        let bounds = self.list.viewport_bounds();
        if bounds.size.width <= px(0.) {
            return false;
        }
        let rem = window.rem_size();
        // The `text_sm` messages are set in, and the line height the TypeScript client falls
        // back on; an average character of the sans faces is about half the text's size.
        let font = f32::from(rem) * 0.875;
        let metrics = ListMetrics {
            text: TextMetrics {
                column: (f32::from(bounds.size.width) - f32::from(BESIDE_COLUMN.to_pixels(rem)))
                    .max(1.),
                line_height: font * 1.5,
                char_width: font / 2.,
            },
            height: f32::from(window.viewport_size().height - bounds.origin.y),
        };
        if self.metrics != Some(metrics) {
            self.metrics = Some(metrics);
            self.decided.clear();
            self.regroup();
        }
        true
    }

    /// Works out which messages continue the group above them.
    fn regroup(&mut self) {
        let Some(metrics) = self.metrics else {
            return;
        };
        let candidates: Vec<Candidate> = {
            let store = self.sync.store();
            self.ids
                .iter()
                .filter_map(|id| store.message(*id))
                .map(|message| Candidate {
                    id: message.id,
                    author: message.author,
                    at: message.timestamp.timestamp_millis(),
                    alone: !matches!(message.kind, MessageKind::Standard | MessageKind::Poll),
                    height: groups::estimate_height(&contents_of(message, &store), metrics.text),
                    // A reply's line stands above it, between it and the message before.
                    break_before: message.reply_to.is_some(),
                })
                .collect()
        };
        let io = self.io.clone();
        let day = move |at: i64| io.local_time(at).day();
        let continuing = groups::continuations(
            &candidates,
            metrics.height * GROUP_HEIGHT_SHARE,
            &mut self.decided,
            &day,
        );
        // A row that gained or lost its head changed height.
        for (at, id) in self.ids.iter().enumerate() {
            if continuing.contains(id) != self.continuing.contains(id) {
                self.list.remeasure_items(at..at + 1);
            }
        }
        self.continuing = continuing;
        // A message that left the window is decided afresh if it returns.
        let kept: HashSet<MessageId> = candidates.iter().map(|c| c.id).collect();
        self.decided.retain(|id, _| kept.contains(id));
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

    fn row(&self, at: usize, cx: &App) -> AnyElement {
        let store = self.sync.store();
        let Some(message) = self.ids.get(at).and_then(|id| store.message(*id)) else {
            return div().into_any_element();
        };
        let content: SharedString = message.content.clone().into();
        let body = div()
            .text_sm()
            .whitespace_normal()
            .when(reads_right_to_left(&content), |body| body.text_right())
            .child(content);
        if self.continuing.contains(&message.id) {
            return div()
                .pl(BESIDE_COLUMN)
                .pr_4()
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
        let initial: SharedString = author
            .chars()
            .next()
            .map(String::from)
            .unwrap_or_default()
            .into();
        let sent = i18n::date_time(self.io.local_time(message.timestamp.timestamp_millis()));
        let theme = cx.theme();
        h_flex()
            .items_start()
            .gap_3()
            .px_4()
            .pt_3()
            .pb_0p5()
            .child(
                div()
                    .flex_none()
                    .size(AVATAR)
                    .mt_0p5()
                    .rounded_full()
                    .bg(theme.secondary)
                    .text_color(theme.secondary_foreground)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .child(initial),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_baseline()
                            .child(div().text_sm().font_semibold().child(author))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(sent),
                            ),
                    )
                    .child(body),
            )
            .into_any_element()
    }
}

/// What `message` holds, as far as its height goes. Every attachment counts as a file's row,
/// as the list draws them.
fn contents_of<'a>(message: &'a Message, store: &RecordStore) -> Contents<'a> {
    Contents {
        content: &message.content,
        pictures: Vec::new(),
        files: message.attachments.len(),
        cards: message.link_previews.len(),
        poll: message.poll.is_some(),
        reactions: store.reactions(message.id).is_some(),
        thread: message.thread.is_some(),
        reply: message.reply_to.is_some(),
    }
}

impl Render for Conversation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.measure(window) {
            // Nothing is grouped until the list has been laid out once.
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        let entity = cx.entity();
        let messages = list(self.list.clone(), move |at, _, cx| {
            entity.read(cx).row(at, cx)
        })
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
