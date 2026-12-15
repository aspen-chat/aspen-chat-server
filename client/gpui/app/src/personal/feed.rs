//! The activity feed (`ActivityScreen.tsx`): what is said where the reader reads, newest first,
//! under the tab chosen (`ACTIVITY_TAB`). Unread lists places, a channel or thread to an entry;
//! the other tabs list the messages of one of the deployment's views, a thread's replies
//! folded into one entry. What it shows is narrowed in the rail (`ACTIVITY_HIDDEN`), and
//! showing it marks nothing read: only Mark read and Mark all read do.

use super::{Latest, Personal, hidden, tab_name};
use crate::composer::Composer;
use crate::failure::{failure_text, say_failure};
use crate::icons::Icon;
use crate::listed::{self, Listed, RowAction, go_link, unread_mark};
use crate::named_menu::NamedContextMenu as _;
use crate::theme::ActiveTokens as _;
use aspen_client_api::ReadPosition;
use aspen_client_core::activity::{
    ACTIVITY_HIDDEN, ACTIVITY_TAB, ActivityTab, ENTRY_MESSAGES_SHOWN, FeedPart, ReadFilter,
    ThreadReplies, UNREAD_PAGE, UnreadPlace, fold_threads, hidden_key, read_filter, shows,
    unread_entries,
};
use aspen_client_core::i18n::tr;
use aspen_client_core::notify_rules::ActivityView;
use aspen_client_core::place::channel_place;
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::Sync;
use aspen_wire::message_enum::Message;
use aspen_wire::{ChannelId, CommunityId, MessageId};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable as _, Icon as KitIcon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;
use std::rc::Rc;

/// What has been read of the feed under one tab and filter, newest first.
#[derive(Default)]
pub(super) struct FeedState {
    /// What the feed was read for: the tab, what is hidden, the communities, and how many times
    /// it was read afresh. A page read for anything else is dropped when it comes.
    query: Option<String>,
    tab: Option<ActivityTab>,
    filter: Option<ReadFilter>,
    messages: Vec<MessageId>,
    next: Option<String>,
    /// Whether the last answer carried no cursor, or failed. Never judged by how many messages
    /// a page held.
    exhausted: bool,
    problem: Option<String>,
    /// Whether the first page has come.
    loaded: bool,
    reading: Option<Task<()>>,
    reloads: u64,
    /// How many of the Unread tab's entries are shown.
    unread_shown: usize,
    marking: bool,
}

impl FeedState {
    /// The deployment's view the tab reads: the Unread tab reads followed threads' unread
    /// replies.
    fn view(&self) -> ActivityView {
        self.tab
            .and_then(ActivityTab::view)
            .unwrap_or(ActivityView::Threads)
    }

    /// Puts `message` at the top if the view holds it by the deployment's rule and the filter
    /// shows it; whether it did.
    pub(super) fn arrived(&mut self, message: &Message, sync: &Sync) -> bool {
        if !self.loaded || self.filter.is_none() || self.messages.contains(&message.id) {
            return false;
        }
        let store = sync.store();
        if !store.in_activity(message, self.view()) {
            return false;
        }
        let community = place_community(&store, message.channel_id);
        if !shows(&hidden(sync), None, community) {
            return false;
        }
        self.messages.insert(0, message.id);
        true
    }
}

/// The community a message of `channel` is said in, a thread's being its parent's; `None` in a
/// DM.
fn place_community(store: &RecordStore, channel: ChannelId) -> Option<CommunityId> {
    let held = store.channel(channel)?;
    match held.parent_channel {
        Some(parent) => store.channel(parent)?.community,
        None => held.community,
    }
}

/// An entry of the feed, as drawn.
enum Entry {
    /// A message said outside any thread.
    Message(MessageId),
    /// A channel or DM with something unread, standing where its newest unread message does.
    Channel {
        channel: ChannelId,
        newest: MessageId,
    },
    /// A thread, standing where its newest reply in the feed does.
    Thread {
        thread: ChannelId,
        newest: MessageId,
    },
}

impl Personal {
    /// Reads the feed afresh when the tab, the filter, or the communities changed since it was
    /// read.
    pub(super) fn follow_feed(&mut self, cx: &mut Context<Self>) {
        let tab = self.sync.preferences().device(&ACTIVITY_TAB);
        let hidden = hidden(&self.sync);
        let communities: Vec<CommunityId> = self
            .sync
            .store()
            .communities()
            .iter()
            .map(|community| community.id)
            .collect();
        let view = tab.view().unwrap_or(ActivityView::Threads);
        let filter = read_filter(&hidden, None, &communities, Some(view));
        let mut hidden: Vec<String> = hidden.into_iter().collect();
        hidden.sort();
        let query = format!(
            "{tab:?}|{}|{}|{}",
            hidden.join(","),
            communities
                .iter()
                .map(|community| community.0.to_string())
                .collect::<Vec<_>>()
                .join(","),
            self.feed.reloads
        );
        if self.feed.query.as_deref() == Some(query.as_str()) {
            return;
        }
        // What was done to the bodies of the feed read before is not kept.
        self.bodies
            .update(cx, |bodies, _| bodies.retain(&HashSet::new()));
        self.feed = FeedState {
            query: Some(query),
            tab: Some(tab),
            filter,
            reloads: self.feed.reloads,
            unread_shown: UNREAD_PAGE,
            ..FeedState::default()
        };
        self.read_feed_page(None, cx);
    }

    fn read_feed_page(&mut self, cursor: Option<String>, cx: &mut Context<Self>) {
        let Some(filter) = self.feed.filter.clone() else {
            self.feed.loaded = true;
            self.feed.exhausted = true;
            return;
        };
        let (sync, view, query) = (self.sync.clone(), self.feed.view(), self.feed.query.clone());
        let unread = self.feed.tab == Some(ActivityTab::Unread);
        self.feed.reading = Some(cx.spawn(async move |personal, cx| {
            let read = sync
                .read_activity(Some(view), &filter, unread, cursor)
                .await;
            let _ = personal.update(cx, |personal, cx| {
                let feed = &mut personal.feed;
                if feed.query != query {
                    return;
                }
                feed.reading = None;
                feed.loaded = true;
                match read {
                    Ok(page) => {
                        // What arrived while the page was read stays at the top.
                        for message in page.messages {
                            if !feed.messages.contains(&message.id) {
                                feed.messages.push(message.id);
                            }
                        }
                        feed.exhausted = page.next_cursor.is_none();
                        feed.next = page.next_cursor;
                        feed.problem = None;
                    }
                    Err(error) => {
                        feed.exhausted = true;
                        feed.next = None;
                        feed.problem =
                            Some(failure_text(&error, personal.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn feed_more(&mut self, cx: &mut Context<Self>) {
        if self.feed.reading.is_none()
            && let Some(next) = self.feed.next.clone()
        {
            self.read_feed_page(Some(next), cx);
            cx.notify();
        }
    }

    fn choose_tab(&mut self, tab: ActivityTab, cx: &mut Context<Self>) {
        self.sync.set_device_preference(&ACTIVITY_TAB, &tab);
        self.follow_feed(cx);
        cx.notify();
    }

    /// The feed's entries under its tab, newest first.
    fn entries(&self, cx: &App) -> Vec<Entry> {
        let store = self.sync.store();
        let held: Vec<&Message> = self
            .feed
            .messages
            .iter()
            .filter_map(|&id| self.held(&store, id, cx).ok().flatten())
            .collect();
        if self.feed.tab == Some(ActivityTab::Unread) {
            let hidden = hidden(&self.sync);
            let channels: Vec<UnreadPlace> = store
                .unread_channels()
                .into_iter()
                .filter(|unread| shows(&hidden, None, unread.community))
                .map(|unread| UnreadPlace {
                    key: String::new(),
                    channel: unread.channel,
                    newest: unread.last_message,
                })
                .collect();
            let threads = [ThreadReplies {
                key: "",
                replies: &held,
                exhausted: self.feed.exhausted,
            }];
            return unread_entries(&channels, &threads)
                .into_iter()
                // A thread read since its replies were is unread no longer.
                .filter(|entry| {
                    !entry.thread
                        || store
                            .thread_read(entry.channel)
                            .is_none_or(|read| entry.newest > read)
                })
                .map(|entry| match entry.thread {
                    true => Entry::Thread {
                        thread: entry.channel,
                        newest: entry.newest,
                    },
                    false => Entry::Channel {
                        channel: entry.channel,
                        newest: entry.newest,
                    },
                })
                .collect();
        }
        let keyed: Vec<(&str, &&Message)> = held.iter().map(|message| ("", message)).collect();
        fold_threads(&keyed, |_, channel| {
            store
                .channel(channel)
                .is_some_and(|held| held.parent_channel.is_some())
        })
        .into_iter()
        .map(|(_, message, thread)| match thread {
            true => Entry::Thread {
                thread: message.channel_id,
                newest: message.id,
            },
            false => Entry::Message(message.id),
        })
        .collect()
    }

    pub(super) fn activity_page(
        &mut self,
        column: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let tab = self.feed.tab.unwrap_or(ActivityTab::Unread);
        let selected = ActivityTab::ALL
            .iter()
            .position(|known| *known == tab)
            .unwrap_or(0);
        let tabs = TabBar::new("activity-tabs")
            .pill()
            .children(
                ActivityTab::ALL
                    .iter()
                    .map(|known| Tab::new().label(tab_name(*known))),
            )
            .selected_index(selected)
            .on_click(cx.listener(|personal, at: &usize, _, cx| {
                if let Some(tab) = ActivityTab::ALL.get(*at) {
                    personal.choose_tab(*tab, cx);
                }
            }));
        let problem = self.feed.problem.clone().map(|problem| {
            div()
                .id("activity-failed")
                .role(Role::Alert)
                .px_2()
                .text_sm()
                .text_color(tokens.danger)
                .child(tr::activity::failed_on(
                    tr::activity::this_server(),
                    problem,
                ))
        });
        let panel = if !self.feed.loaded {
            feed_skeleton(cx).into_any_element()
        } else {
            let mut entries = self.entries(cx);
            let unread_tab = tab == ActivityTab::Unread;
            let total = entries.len();
            if unread_tab {
                entries.truncate(self.feed.unread_shown);
            }
            for entry in &entries {
                if let Entry::Thread { thread, .. } = entry {
                    self.composer_for(*thread, window, cx);
                }
            }
            let drawn: Vec<AnyElement> = entries
                .iter()
                .filter_map(|entry| self.entry(entry, column, cx))
                .collect();
            let older = !self.feed.exhausted || (unread_tab && total > self.feed.unread_shown);
            let list = if drawn.is_empty() {
                let none = match (self.feed.filter.is_none(), tab) {
                    (true, _) => tr::activity::none_shown(),
                    (false, ActivityTab::Unread) => tr::activity::none_unread(),
                    (false, ActivityTab::Mentions) => tr::activity::none_mentions(),
                    (false, ActivityTab::Dms) => tr::activity::none_dms(),
                    (false, ActivityTab::Threads) => tr::activity::none_threads(),
                    (false, ActivityTab::All) => tr::activity::none(),
                };
                v_flex().child(
                    div()
                        .id("activity-none")
                        .test_support()
                        .aria_label(none.clone())
                        .px_2()
                        .text_sm()
                        .text_color(tokens.ink_muted)
                        .child(none),
                )
            } else {
                v_flex()
                    .gap_3()
                    .when(unread_tab, |panel| {
                        panel.child(
                            h_flex().justify_end().child(
                                Button::new("mark-all-read")
                                    .ghost()
                                    .small()
                                    .label(tr::activity::mark_all_read())
                                    .loading(self.feed.marking)
                                    .disabled(self.feed.marking)
                                    .on_click(cx.listener(|personal, _, window, cx| {
                                        personal.mark_all_read(window, cx)
                                    })),
                            ),
                        )
                    })
                    .child(
                        v_flex()
                            .id("activity-list")
                            .test_support()
                            .role(Role::List)
                            .aria_label(if unread_tab {
                                tr::activity::tab_unread()
                            } else {
                                tr::activity::heading()
                            })
                            .gap_1()
                            .children(drawn),
                    )
            };
            list.when(older, |panel| {
                panel.child(
                    div().flex().justify_center().child(
                        Button::new("activity-more")
                            .ghost()
                            .small()
                            .label(tr::activity::more())
                            .loading(self.feed.reading.is_some())
                            .on_click(cx.listener(move |personal, _, _, cx| {
                                if unread_tab {
                                    personal.feed.unread_shown += UNREAD_PAGE;
                                    if total <= personal.feed.unread_shown {
                                        personal.feed_more(cx);
                                    }
                                    cx.notify();
                                } else {
                                    personal.feed_more(cx);
                                }
                            })),
                    ),
                )
            })
            .into_any_element()
        };
        v_flex()
            .gap_3()
            .child(
                div()
                    .id("activity-tab-list")
                    .role(Role::Group)
                    .aria_label(tr::activity::tabs())
                    .child(tabs),
            )
            .child(
                v_flex()
                    .id("activity-panel")
                    .role(Role::TabPanel)
                    .aria_label(tab_name(tab))
                    .gap_3()
                    .children(problem)
                    .child(panel),
            )
            .into_any_element()
    }

    /// The message box of `thread`'s entry, made the first time it shows.
    fn composer_for(&mut self, thread: ChannelId, window: &mut Window, cx: &mut Context<Self>) {
        if self.composers.contains_key(&thread) {
            return;
        }
        let (sync, io, drafts) = (self.sync.clone(), self.io.clone(), self.drafts.clone());
        let composer = cx.new(|cx| {
            let mut composer = Composer::new(sync, io, drafts, thread, window, cx);
            composer.set_placeholder(tr::activity::reply_placeholder());
            composer
        });
        self.composers.insert(thread, composer);
    }

    fn entry(&self, entry: &Entry, column: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        match *entry {
            Entry::Message(id) => self.feed_item(id, column, cx),
            Entry::Channel { channel, newest } => self.channel_item(channel, newest, column, cx),
            Entry::Thread { thread, newest } => self.thread_item(thread, newest, column, cx),
        }
    }

    /// One message said outside any thread: where, whether it is unread, a way to it, and,
    /// while it is unread, Mark read.
    fn feed_item(&self, id: MessageId, column: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let store = self.sync.store();
        let message = self.held(&store, id, cx).ok()??;
        let channel = message.channel_id;
        let unread = store
            .read_state(channel)
            .is_none_or(|state| id > state.last_read);
        let place = channel_place(&store, channel, None);
        let actions = unread
            .then(|| mark_read_action(&self.sync, channel, id))
            .into_iter()
            .collect();
        let listed = Listed {
            id,
            message: Some(message),
            community: place.community,
            go: Some(place.destination_of(message)),
            place: Some(place.line),
            on_go: None,
            actions,
            unread,
            column,
        };
        Some(listed::row(
            listed,
            &self.bodies,
            &self.sync,
            &self.io,
            &self.navigate,
            cx,
        ))
    }

    /// The messages of an entry's window: its latest page, read here when the store's window
    /// does not reach it. `None` while it is read; `Err` when that read failed.
    fn latest_window(&self, channel: ChannelId, cx: &App) -> Result<Option<Vec<MessageId>>, ()> {
        if let Some(window) = self.sync.store().messages(channel)
            && window.at_latest
        {
            return Ok(Some(window.ids.clone()));
        }
        let mut latest = self.latest.borrow_mut();
        match latest.get(&channel) {
            Some(Latest::Failed) => return Err(()),
            Some(Latest::Reading) => return Ok(None),
            None => {}
        }
        latest.insert(channel, Latest::Reading);
        let (load, this) = (self.sync.load_latest(channel), self.this.clone());
        cx.spawn(async move |cx| {
            let read = load.await;
            let _ = this.update(cx, |personal, cx| {
                match read {
                    Ok(()) => personal.latest.borrow_mut().remove(&channel),
                    Err(_) => personal.latest.borrow_mut().insert(channel, Latest::Failed),
                };
                cx.notify();
            });
        })
        .detach();
        Ok(None)
    }

    /// A channel or DM with something unread: where it is, how many of its messages are unread
    /// as far as its window reaches, a way to it, Mark read, and its latest unread messages,
    /// oldest first. If the window cannot be read, `newest` alone is shown.
    fn channel_item(
        &self,
        channel: ChannelId,
        newest: MessageId,
        column: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let window = self.latest_window(channel, cx);
        let store = self.sync.store();
        let place = channel_place(&store, channel, None);
        let last_read = store.read_state(channel).map(|state| state.last_read);
        let (shown, count) = match &window {
            Ok(Some(ids)) => {
                let unread: Vec<MessageId> = ids
                    .iter()
                    .copied()
                    .filter(|id| last_read.is_none_or(|read| *id > read))
                    .collect();
                let has_older = store.messages(channel).is_some_and(|held| held.has_older);
                // Every message the window holds is unread and it has older ones: there may
                // be more.
                let count = (!unread.is_empty()).then(|| {
                    if has_older && unread.len() == ids.len() {
                        tr::activity::unread_count_or_more(unread.len())
                    } else {
                        tr::activity::unread_count(unread.len())
                    }
                });
                let at = unread.len().saturating_sub(ENTRY_MESSAGES_SHOWN);
                (Some(unread[at..].to_vec()), count)
            }
            Ok(None) => (None, None),
            Err(()) => (Some(vec![newest]), None),
        };
        let destination = place.place.map(|_| place.destination(channel, None));
        let head = self.entry_head(
            &format!("channel-{}", channel.0),
            true,
            place.line.clone(),
            count,
            destination,
            channel,
            newest,
            false,
            cx,
        );
        let community = place.community;
        drop(store);
        let messages = match shown {
            None => entry_skeleton(tr::activity::loading_unread(), cx),
            Some(ids) => self.entry_messages(
                &format!("channel-{}-messages", channel.0),
                tr::activity::latest_unread(),
                &ids,
                community,
                column,
                cx,
            ),
        };
        Some(
            v_flex()
                .id(SharedString::from(format!("entry-{}", channel.0)))
                .test_support()
                .role(Role::ListItem)
                .aria_label(place.line)
                .gap_1()
                .py_1p5()
                .child(head)
                .child(messages)
                .into_any_element(),
        )
    }

    /// A thread with replies in the feed: where the thread is, whether its newest reply is
    /// unread, a way to it, Mark read, its latest replies whoever wrote them, oldest first, and
    /// its message box, so the reader answers without leaving. A thread deleted since, or left
    /// with no replies, leaves the feed.
    fn thread_item(
        &self,
        thread: ChannelId,
        newest: MessageId,
        column: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.sync.store().channel_removed(thread) {
            return None;
        }
        let replies = match self.latest_window(thread, cx) {
            Ok(Some(ids)) => {
                let at = ids.len().saturating_sub(ENTRY_MESSAGES_SHOWN);
                Some(ids[at..].to_vec())
            }
            Ok(None) => None,
            Err(()) => Some(vec![newest]),
        };
        if replies.as_ref().is_some_and(Vec::is_empty) {
            return None;
        }
        let store = self.sync.store();
        let place = channel_place(&store, thread, None);
        let unread = store.thread_read(thread).is_none_or(|read| newest > read);
        let destination = place
            .thread
            .zip(place.place)
            .map(|_| place.destination(thread, None));
        let community = place.community;
        drop(store);
        let head = self.entry_head(
            &format!("thread-{}", thread.0),
            unread,
            place.line.clone(),
            None,
            destination,
            thread,
            newest,
            true,
            cx,
        );
        let messages = match replies {
            None => entry_skeleton(tr::activity::loading_replies(), cx),
            Some(ids) => self.entry_messages(
                &format!("thread-{}-replies", thread.0),
                tr::activity::latest_replies(),
                &ids,
                community,
                column,
                cx,
            ),
        };
        Some(
            v_flex()
                .id(SharedString::from(format!("entry-{}", thread.0)))
                .test_support()
                .role(Role::ListItem)
                .aria_label(place.line)
                .gap_1()
                .py_1p5()
                .child(head)
                .child(messages)
                .children(
                    self.composers
                        .get(&thread)
                        .map(|composer| div().px_2().child(composer.clone())),
                )
                .into_any_element(),
        )
    }

    /// An entry's messages, under a line along their start edge; one gone since leaves it.
    fn entry_messages(
        &self,
        id: &str,
        label: String,
        ids: &[MessageId],
        community: Option<CommunityId>,
        column: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let rows: Vec<AnyElement> = ids
            .iter()
            .filter_map(|&id| {
                let message = {
                    let store = self.sync.store();
                    match self.held(&store, id, cx) {
                        Err(()) => return None,
                        Ok(message) => message.is_some(),
                    }
                };
                let store = self.sync.store();
                let listed = Listed {
                    id,
                    message: message.then(|| store.message(id)).flatten(),
                    community,
                    place: None,
                    go: None,
                    on_go: None,
                    actions: Vec::new(),
                    unread: false,
                    column: column - 16.,
                };
                let row = listed::row(
                    listed,
                    &self.bodies,
                    &self.sync,
                    &self.io,
                    &self.navigate,
                    cx,
                );
                Some(row)
            })
            .collect();
        v_flex()
            .id(SharedString::from(id.to_owned()))
            .test_support()
            .role(Role::List)
            .aria_label(label)
            .ms(px(8.), cx)
            .gap_1()
            .border_s(px(2.), cx)
            .border_color(tokens.line)
            .children(rows)
            .into_any_element()
    }

    /// The head of a channel's or thread's entry: whether it is unread, where it is, its count,
    /// and its actions, which right-clicking it offers by name too (`EntryMenu`).
    #[allow(clippy::too_many_arguments)]
    fn entry_head(
        &self,
        id: &str,
        unread: bool,
        place: String,
        count: Option<String>,
        destination: Option<aspen_client_core::route::Destination>,
        channel: ChannelId,
        newest: MessageId,
        thread: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let mark_read = unread.then(|| mark_read_action(&self.sync, channel, newest));
        let menu_mark = mark_read.clone();
        let (navigate, menu_destination) = (self.navigate.clone(), destination.clone());
        let sync = self.sync.clone();
        let label = place.clone();
        div()
            .id(SharedString::from(format!("{id}-head")))
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_2()
                    .px_2()
                    .when(unread, |head| head.child(unread_mark(cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.ink_muted)
                            .child(place),
                    )
                    .children(count.map(|count| {
                        div()
                            .id(SharedString::from(format!("{id}-count")))
                            .test_support()
                            .aria_label(count.clone())
                            .flex_none()
                            .text_xs()
                            .text_color(tokens.ink_muted)
                            .child(count)
                    }))
                    .children(destination.map(|destination| {
                        go_link(
                            SharedString::from(format!("{id}-go")),
                            destination,
                            None,
                            &self.navigate,
                            cx,
                        )
                    }))
                    .children(mark_read.as_ref().map(RowAction::button)),
            )
            .named_context_menu(label, move |menu, _, _| {
                let following = thread && sync.store().follows(channel);
                let menu = match menu_destination.clone() {
                    Some(destination) => {
                        let navigate = navigate.clone();
                        menu.item(
                            PopupMenuItem::new(tr::pins::jump())
                                .icon(Icon::ArrowBendDownRight.along_text())
                                .on_click(move |_, window, cx| {
                                    navigate(destination.clone(), window, cx)
                                }),
                        )
                    }
                    None => menu,
                };
                let menu = match &menu_mark {
                    Some(action) => menu.item(action.item()),
                    None => menu,
                };
                let sync = sync.clone();
                menu.when(thread, move |menu| {
                    menu.item(
                        PopupMenuItem::new(if following {
                            tr::threads::unfollow()
                        } else {
                            tr::threads::follow()
                        })
                        .icon(if following {
                            Icon::BellSlash
                        } else {
                            Icon::BellRinging
                        })
                        .on_click(move |_, window, cx| {
                            set_following(&sync, channel, !following, window, cx)
                        }),
                    )
                })
            })
            .into_any_element()
    }

    /// Marks every entry shown and every thread read so far read, then reads the feed afresh,
    /// since more threads may wait behind those read.
    fn mark_all_read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.feed.marking {
            return;
        }
        let positions: Vec<ReadPosition> = self
            .entries(cx)
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Channel { channel, newest } => Some((channel, newest)),
                Entry::Thread { thread, newest } => Some((thread, newest)),
                Entry::Message(_) => None,
            })
            .map(|(channel, last_read)| ReadPosition { channel, last_read })
            .collect();
        self.feed.marking = true;
        cx.notify();
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |personal, cx| {
            let marked = sync.mark_many_read(positions).await;
            let _ = personal.update_in(cx, |personal, window, cx| {
                if let Err(error) = marked {
                    say_failure(&personal.sync, &error, window, cx);
                }
                personal.feed.marking = false;
                personal.feed.reloads += 1;
                personal.follow_feed(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// What the feed shows, chosen in the rail (`ActivityFilters.tsx`): the deployment, and
    /// within it the reader's DMs and each of their communities. What is left out is
    /// remembered on this device.
    pub(super) fn filters(&self, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let open = self.filters_open;
        let hidden = hidden(&self.sync);
        let communities: Vec<(CommunityId, String)> = self
            .sync
            .store()
            .communities()
            .iter()
            .map(|community| (community.id, community.name.clone()))
            .collect();
        let deployment = FeedPart::Deployment { domain: None };
        let shown = !hidden.contains(&hidden_key(deployment));
        let choice = |id: String, part: FeedPart, label: String, disabled: bool| {
            let key = hidden_key(part);
            let checked = !hidden.contains(&key);
            let sync = self.sync.clone();
            Checkbox::new(SharedString::from(id))
                .label(label)
                .checked(checked)
                .disabled(disabled)
                .small()
                .on_click(move |checked, _, _| {
                    let mut hidden: HashSet<String> = sync
                        .preferences()
                        .device(&ACTIVITY_HIDDEN)
                        .into_iter()
                        .collect();
                    if *checked {
                        hidden.remove(&key);
                    } else {
                        hidden.insert(key.clone());
                    }
                    let mut hidden: Vec<String> = hidden.into_iter().collect();
                    hidden.sort();
                    sync.set_device_preference(&ACTIVITY_HIDDEN, &hidden);
                })
                .w_full()
                .min_w_0()
                .text_color(tokens.ink)
        };
        let deployment_choice = choice(
            "show-deployment".into(),
            deployment,
            tr::activity::this_server(),
            false,
        );
        let dms_choice = choice(
            "show-dms".into(),
            FeedPart::Dms { domain: None },
            tr::activity::dms(),
            !shown,
        );
        let community_choices: Vec<_> = communities
            .into_iter()
            .map(|(community, name)| {
                choice(
                    format!("show-community-{}", community.0),
                    FeedPart::Community {
                        domain: None,
                        community,
                    },
                    name,
                    !shown,
                )
            })
            .collect();
        v_flex()
            .pt_2()
            .min_w_0()
            .child(
                div()
                    .id("activity-filters-heading")
                    .role(Role::Heading)
                    .aria_level(2)
                    .child(
                        h_flex()
                            .id("activity-filters-toggle")
                            .test_support()
                            .role(Role::Button)
                            .aria_label(tr::activity::show())
                            .aria_expanded(open)
                            .tab_index(0)
                            .flex_row_dir(cx)
                            .items_center()
                            .gap_1()
                            .px_1()
                            .py_1()
                            .rounded_sm()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.ink_muted)
                            .cursor_pointer()
                            .hover(|toggle| toggle.text_color(tokens.ink))
                            .focus_visible(|toggle| toggle.border_1().border_color(tokens.accent))
                            .on_click(cx.listener(|personal, _, _, cx| {
                                personal.filters_open = !personal.filters_open;
                                cx.notify();
                            }))
                            .on_key_down(cx.listener(|personal, event: &KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    personal.filters_open = !personal.filters_open;
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }))
                            .child(
                                KitIcon::new(if open {
                                    Icon::CaretDown
                                } else {
                                    Icon::CaretRight
                                })
                                .size(px(12.))
                                .flex_none(),
                            )
                            .child(tr::activity::show().to_uppercase()),
                    ),
            )
            .when(open, |filters| {
                filters.child(
                    v_flex()
                        .id("activity-filters")
                        .role(Role::Group)
                        .aria_label(tr::activity::this_server())
                        .gap_1()
                        .py_1()
                        .min_w_0()
                        .child(deployment_choice)
                        .child(
                            v_flex()
                                .gap_1()
                                .ps(px(20.), cx)
                                .min_w_0()
                                .child(dms_choice)
                                .children(community_choices),
                        ),
                )
            })
            .into_any_element()
    }

    /// Passes what the store changed on to each thread entry's message box.
    pub(super) fn composers_changed(
        &mut self,
        topics: &[aspen_client_core::store::Topic],
        cx: &mut Context<Self>,
    ) {
        for composer in self.composers.values() {
            composer.update(cx, |composer, cx| composer.changed(topics, cx));
        }
    }
}

/// Mark read, which moves the reader's position in `channel`, a channel, DM, or thread, up to
/// `message`.
fn mark_read_action(sync: &Sync, channel: ChannelId, message: MessageId) -> RowAction {
    let sync = sync.clone();
    RowAction {
        id: format!("mark-read-{}", message.0).into(),
        label: tr::activity::mark_read().into(),
        icon: Icon::Check,
        run: Rc::new(move |_, _| sync.mark_read(channel, message)),
    }
}

/// Follows `thread`, or stops following it; a refusal is said.
fn set_following(
    sync: &Sync,
    thread: ChannelId,
    following: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let sync = sync.clone();
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = sync.set_following(thread, following).await {
                let _ = cx.update(|window, cx| say_failure(&sync, &error, window, cx));
            }
        })
        .detach();
}

/// What stands for the feed while its first page is read, named for assistive technology by
/// what it waits for.
fn feed_skeleton(cx: &App) -> Stateful<Div> {
    let _ = cx;
    v_flex()
        .id("activity-loading")
        .role(Role::Status)
        .aria_label(tr::activity::loading())
        .gap_1()
        .children((0..4).map(row_skeleton))
}

fn entry_skeleton(label: String, cx: &App) -> AnyElement {
    v_flex()
        .id(SharedString::from(format!("loading-{label}")))
        .role(Role::Status)
        .aria_label(label)
        .gap_1()
        .ms(px(8.), cx)
        .border_s(px(2.), cx)
        .border_color(cx.tokens().line)
        .child(row_skeleton(0))
        .child(row_skeleton(1))
        .into_any_element()
}

/// What stands in for a listed message while it is read, sized like one.
pub(super) fn row_skeleton(at: usize) -> AnyElement {
    h_flex()
        .gap_2()
        .px_2()
        .py_1p5()
        .child(Skeleton::new().size(px(24.)).flex_none().rounded_full())
        .child(
            v_flex()
                .flex_1()
                .gap_1p5()
                .child(Skeleton::new().h(px(14.)).w(px(if at.is_multiple_of(2) {
                    96.
                } else {
                    64.
                })))
                .child(Skeleton::new().h(px(14.)).w(relative(0.8))),
        )
        .into_any_element()
}
