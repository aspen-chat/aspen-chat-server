//! The activity feed (`ActivityScreen.tsx`): what is said where the reader reads, on every
//! deployment they use, newest first, under the tab chosen (`ACTIVITY_TAB`). Unread lists
//! places, a channel or thread to an entry; the other tabs list the messages of one of each
//! deployment's views, merged as search merges (`aspen_client_core::search::merge`), a thread's
//! replies folded into one entry. Another deployment's entries are drawn and acted on through
//! it, placed "on {domain}", and go there. What it shows is narrowed in the rail
//! (`ACTIVITY_HIDDEN`), and showing it marks nothing read: only Mark read and Mark all read do.

use super::{Latest, Personal, Scope, hidden, tab_name};
use crate::composer::Composer;
use crate::failure::{failure_text, say_failure};
use crate::heard::joined;
use crate::icons::Icon;
use crate::layout::accent_words;
use crate::listed::{self, Listed, RowAction, RowStops, go_link, item, stop_at, unread_mark};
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
use aspen_client_core::search::{SourceResults, merge};
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::Sync;
use aspen_wire::message_enum::Message;
use aspen_wire::{ChannelId, CommunityId, MessageId};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable as _, Icon as KitIcon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;
use std::rc::Rc;

/// What has been read of the feed under one tab and filter: each deployment's part.
#[derive(Default)]
pub(super) struct FeedState {
    /// What the feed was read for: the tab, what is hidden, each deployment and its
    /// communities, and how many times it was read afresh. A page read for anything else is
    /// dropped when it comes.
    query: Option<String>,
    tab: Option<ActivityTab>,
    /// Each deployment's part, in the order of [`Personal::scopes`].
    parts: Vec<PartRead>,
    reloads: u64,
    /// How many of the Unread tab's entries are shown.
    unread_shown: usize,
    marking: bool,
    /// The keyboard's way through the entries, made as they are first drawn.
    stops: Option<Entity<RowStops>>,
}

/// What has been read of one deployment's feed, newest first.
#[derive(Default)]
struct PartRead {
    /// `None` for the home.
    domain: Option<String>,
    /// What it is read for; `None` when the rail leaves the whole deployment out.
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
}

impl FeedState {
    /// The deployment's view the tab reads: the Unread tab reads followed threads' unread
    /// replies.
    fn view(&self) -> ActivityView {
        self.tab
            .and_then(ActivityTab::view)
            .unwrap_or(ActivityView::Threads)
    }

    /// Whether every deployment's first page has come; until then the feed stands in skeleton.
    fn loaded(&self) -> bool {
        self.parts.iter().all(|part| part.loaded)
    }

    fn reading(&self) -> bool {
        self.parts.iter().any(|part| part.reading.is_some())
    }

    /// Whether any deployment has older pages to give.
    fn more_to_read(&self) -> bool {
        self.parts.iter().any(|part| !part.exhausted)
    }

    /// Whether the rail leaves out every deployment.
    fn everything_hidden(&self) -> bool {
        !self.parts.is_empty() && self.parts.iter().all(|part| part.filter.is_none())
    }

    fn part(&mut self, domain: Option<&str>) -> Option<&mut PartRead> {
        self.parts
            .iter_mut()
            .find(|part| part.domain.as_deref() == domain)
    }

    /// Puts `message`, which arrived on the deployment named `domain` (`None` for the home)
    /// through `sync`, at the top of that deployment's part if its view holds it by the
    /// deployment's rule and the filter shows it; whether it did.
    pub(super) fn arrived(
        &mut self,
        message: &Message,
        domain: Option<&str>,
        sync: &Sync,
        hidden: &HashSet<String>,
    ) -> bool {
        if !self.loaded() {
            return false;
        }
        let view = self.view();
        let Some(part) = self.part(domain) else {
            return false;
        };
        if part.filter.is_none() || part.messages.contains(&message.id) {
            return false;
        }
        let store = sync.store();
        if !store.in_activity(message, view) {
            return false;
        }
        let community = place_community(&store, message.channel_id);
        if !shows(hidden, domain, community) {
            return false;
        }
        part.messages.insert(0, message.id);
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

/// An entry of the feed, as drawn, on the deployment named `domain` (`None` for the home).
struct Entry {
    domain: Option<String>,
    item: Item,
}

enum Item {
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

impl Entry {
    /// What the feed's focus knows it by ([`RowStops`]): its deployment and its message, channel,
    /// or thread, whose ids no two of its entries share.
    fn key(&self) -> SharedString {
        let id = match self.item {
            Item::Message(id) => id.0,
            Item::Channel { channel, .. } => channel.0,
            Item::Thread { thread, .. } => thread.0,
        };
        format!("{}-{id}", self.domain.as_deref().unwrap_or("home")).into()
    }
}

/// The domain a merged list's key names: the home's key is empty, as `merge` keys it.
fn domain_of(key: &str) -> Option<String> {
    (!key.is_empty()).then(|| key.to_owned())
}

impl Personal {
    /// Reads the feed afresh when the tab, the filter, the deployments, or their communities
    /// changed since it was read.
    pub(super) fn follow_feed(&mut self, cx: &mut Context<Self>) {
        let tab = self.sync.preferences().device(&ACTIVITY_TAB);
        let hidden = hidden(&self.sync);
        let view = tab.view().unwrap_or(ActivityView::Threads);
        let deployments: Vec<(Option<String>, Vec<CommunityId>)> = self
            .scopes()
            .into_iter()
            .map(|scope| {
                let communities = scope
                    .sync
                    .store()
                    .communities()
                    .iter()
                    .map(|community| community.id)
                    .collect();
                (scope.domain.map(str::to_owned), communities)
            })
            .collect();
        let mut hidden_list: Vec<&String> = hidden.iter().collect();
        hidden_list.sort();
        let query = format!(
            "{tab:?}|{}|{}|{}",
            hidden_list
                .iter()
                .map(|key| key.as_str())
                .collect::<Vec<_>>()
                .join(","),
            deployments
                .iter()
                .map(|(domain, communities)| format!(
                    "{}:{}",
                    domain.as_deref().unwrap_or(""),
                    communities
                        .iter()
                        .map(|community| community.0.to_string())
                        .collect::<Vec<_>>()
                        .join(",")
                ))
                .collect::<Vec<_>>()
                .join(";"),
            self.feed.reloads
        );
        if self.feed.query.as_deref() == Some(query.as_str()) {
            return;
        }
        // What was done to the bodies of the feed read before is not kept.
        for bodies in
            std::iter::once(&self.bodies).chain(self.abroad.values().map(|abroad| &abroad.bodies))
        {
            bodies.update(cx, |bodies, _| bodies.retain(&HashSet::new()));
        }
        let domains: Vec<Option<String>> = deployments
            .iter()
            .map(|(domain, _)| domain.clone())
            .collect();
        self.feed = FeedState {
            query: Some(query),
            tab: Some(tab),
            parts: deployments
                .into_iter()
                .map(|(domain, communities)| PartRead {
                    filter: read_filter(&hidden, domain.as_deref(), &communities, Some(view)),
                    domain,
                    ..PartRead::default()
                })
                .collect(),
            reloads: self.feed.reloads,
            unread_shown: UNREAD_PAGE,
            marking: false,
            stops: self.feed.stops.take(),
        };
        for domain in domains {
            self.read_feed_page(domain, None, cx);
        }
    }

    /// Reads the page of the deployment named `domain` that `cursor` asks for, the first
    /// without one. A page that cannot be read leaves what was read as it is, with the problem,
    /// and ends that deployment's part.
    fn read_feed_page(
        &mut self,
        domain: Option<String>,
        cursor: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(sync) = self
            .scope(domain.as_deref())
            .map(|scope| scope.sync.clone())
        else {
            return;
        };
        let (view, query) = (self.feed.view(), self.feed.query.clone());
        let unread = self.feed.tab == Some(ActivityTab::Unread);
        let Some(part) = self.feed.part(domain.as_deref()) else {
            return;
        };
        let Some(filter) = part.filter.clone() else {
            part.loaded = true;
            part.exhausted = true;
            return;
        };
        part.reading = Some(cx.spawn(async move |personal, cx| {
            let read = sync
                .read_activity(Some(view), &filter, unread, cursor)
                .await;
            let _ = personal.update(cx, |personal, cx| {
                if personal.feed.query != query {
                    return;
                }
                let Some(part) = personal.feed.part(domain.as_deref()) else {
                    return;
                };
                part.reading = None;
                part.loaded = true;
                match read {
                    Ok(page) => {
                        // What arrived while the page was read stays at the top.
                        for message in page.messages {
                            if !part.messages.contains(&message.id) {
                                part.messages.push(message.id);
                            }
                        }
                        part.exhausted = page.next_cursor.is_none();
                        part.next = page.next_cursor;
                        part.problem = None;
                    }
                    Err(error) => {
                        part.exhausted = true;
                        part.next = None;
                        part.problem = Some(failure_text(&error, sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Reads the next page of every deployment that has one.
    fn feed_more(&mut self, cx: &mut Context<Self>) {
        if self.feed.reading() {
            return;
        }
        let next: Vec<(Option<String>, String)> = self
            .feed
            .parts
            .iter()
            .filter_map(|part| Some((part.domain.clone(), part.next.clone()?)))
            .collect();
        for (domain, cursor) in next {
            self.read_feed_page(domain, Some(cursor), cx);
        }
        cx.notify();
    }

    fn choose_tab(&mut self, tab: ActivityTab, cx: &mut Context<Self>) {
        self.sync.set_device_preference(&ACTIVITY_TAB, &tab);
        self.follow_feed(cx);
        cx.notify();
    }

    /// The feed's entries under its tab, newest first, across every deployment.
    fn entries(&self, cx: &App) -> Vec<Entry> {
        let joined: Vec<(&PartRead, Scope<'_>)> = self
            .feed
            .parts
            .iter()
            .filter_map(|part| Some((part, self.scope(part.domain.as_deref())?)))
            .collect();
        let stores: Vec<_> = joined.iter().map(|(_, scope)| scope.sync.store()).collect();
        let keys: Vec<&str> = joined
            .iter()
            .map(|(part, _)| part.domain.as_deref().unwrap_or(""))
            .collect();
        let store_of = |key: &str| {
            keys.iter()
                .position(|known| *known == key)
                .map(|at| &*stores[at])
        };
        let held: Vec<Vec<&Message>> = joined
            .iter()
            .zip(&stores)
            .map(|((part, scope), store)| {
                part.messages
                    .iter()
                    .filter_map(|&id| scope.on_demand.held(store, id, cx).ok().flatten())
                    .collect()
            })
            .collect();
        if self.feed.tab == Some(ActivityTab::Unread) {
            let hidden = hidden(&self.sync);
            let channels: Vec<UnreadPlace> = keys
                .iter()
                .zip(&stores)
                .flat_map(|(key, store)| {
                    let domain = domain_of(key);
                    store
                        .unread_channels()
                        .into_iter()
                        .filter(|unread| shows(&hidden, domain.as_deref(), unread.community))
                        .map(|unread| UnreadPlace {
                            key: (*key).to_owned(),
                            channel: unread.channel,
                            newest: unread.last_message,
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            let threads: Vec<ThreadReplies<&Message>> = joined
                .iter()
                .zip(&keys)
                .zip(&held)
                .map(|(((part, _), key), held)| ThreadReplies {
                    key,
                    replies: held,
                    exhausted: part.exhausted,
                })
                .collect();
            return unread_entries(&channels, &threads)
                .into_iter()
                // A thread read since its replies were is unread no longer.
                .filter(|entry| {
                    !entry.thread
                        || store_of(&entry.key)
                            .and_then(|store| store.thread_read(entry.channel))
                            .is_none_or(|read| entry.newest > read)
                })
                .map(|entry| Entry {
                    domain: domain_of(&entry.key),
                    item: match entry.thread {
                        true => Item::Thread {
                            thread: entry.channel,
                            newest: entry.newest,
                        },
                        false => Item::Channel {
                            channel: entry.channel,
                            newest: entry.newest,
                        },
                    },
                })
                .collect();
        }
        let sources: Vec<SourceResults<&Message>> = joined
            .iter()
            .zip(&keys)
            .zip(&held)
            .map(|(((part, _), key), held)| SourceResults {
                key,
                messages: held,
                exhausted: part.exhausted,
                read_to: None,
            })
            .collect();
        fold_threads(&merge(&sources), |key, channel| {
            store_of(key)
                .and_then(|store| store.channel(channel))
                .is_some_and(|held| held.parent_channel.is_some())
        })
        .into_iter()
        .map(|(key, message, thread)| Entry {
            domain: domain_of(key),
            item: match thread {
                true => Item::Thread {
                    thread: message.channel_id,
                    newest: message.id,
                },
                false => Item::Message(message.id),
            },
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
        let stops = self
            .feed
            .stops
            .get_or_insert_with(|| cx.new(|cx| RowStops::new(window, cx)))
            .clone();
        let tab = self.feed.tab.unwrap_or(ActivityTab::Unread);
        let selected = ActivityTab::ALL
            .iter()
            .position(|known| *known == tab)
            .unwrap_or(0);
        let tabs = TabBar::new("activity-tabs")
            .pill()
            .wraps()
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
        let problems: Vec<Stateful<Div>> = self
            .feed
            .parts
            .iter()
            .filter_map(|part| {
                let problem = part.problem.clone()?;
                Some(
                    div()
                        .id(SharedString::from(format!(
                            "activity-failed-{}",
                            part.domain.as_deref().unwrap_or("home")
                        )))
                        .role(Role::Alert)
                        .px_2()
                        .text_sm()
                        .text_color(tokens.danger)
                        .child(tr::activity::failed_on(
                            part.domain
                                .clone()
                                .unwrap_or_else(tr::activity::this_server),
                            problem,
                        )),
                )
            })
            .collect();
        let panel = if !self.feed.loaded() {
            feed_skeleton().into_any_element()
        } else {
            let mut entries = self.entries(cx);
            let unread_tab = tab == ActivityTab::Unread;
            let total = entries.len();
            if unread_tab {
                entries.truncate(self.feed.unread_shown);
            }
            let threads: Vec<(Option<String>, Sync, ChannelId)> = entries
                .iter()
                .filter_map(|entry| match entry.item {
                    Item::Thread { thread, .. } => {
                        let sync = self.scope(entry.domain.as_deref())?.sync.clone();
                        Some((entry.domain.clone(), sync, thread))
                    }
                    Item::Message(_) | Item::Channel { .. } => None,
                })
                .collect();
            for (domain, sync, thread) in threads {
                self.composer_for(domain, sync, thread, window, cx);
            }
            let mut keys = Vec::new();
            let drawn: Vec<AnyElement> = entries
                .iter()
                .filter_map(|entry| {
                    let key = entry.key();
                    let focus = stops.update(cx, |stops, cx| stops.focus_of(&key, cx));
                    let drawn = self.entry(entry, focus, column, cx)?;
                    keys.push(key);
                    Some(drawn)
                })
                .collect();
            stops.update(cx, |stops, cx| stops.drew(keys, window, cx));
            let older = self.feed.more_to_read() || (unread_tab && total > self.feed.unread_shown);
            let list = if drawn.is_empty() {
                let none = match (self.feed.everything_hidden(), tab) {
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
                        .track_focus(stops.read(cx).nothing())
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
                                    .custom(accent_words(cx))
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
                        RowStops::moves(&stops, v_flex())
                            .id("activity-list")
                            .test_support()
                            .role(Role::List)
                            .aria_label(if unread_tab {
                                tr::activity::tab_unread()
                            } else {
                                tr::activity::heading()
                            })
                            // Said as focus comes into the list, not from row to row.
                            .aria_description(tr::heard::moving())
                            .gap_1()
                            .children(drawn),
                    )
            };
            list.when(older, |panel| {
                panel.child(
                    div().flex().justify_center().child(
                        Button::new("activity-more")
                            .custom(accent_words(cx))
                            .label(tr::activity::more())
                            .loading(self.feed.reading())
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
                    .children(problems)
                    .child(panel),
            )
            .into_any_element()
    }

    /// The message box of `thread`'s entry, on the deployment named `domain` and written
    /// through its `sync`, made the first time it shows.
    fn composer_for(
        &mut self,
        domain: Option<String>,
        sync: Sync,
        thread: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = (domain, thread);
        if self.composers.contains_key(&key) {
            return;
        }
        let (io, drafts, deployments) = (
            self.io.clone(),
            self.drafts.clone(),
            self.deployments.clone(),
        );
        let composer = cx.new(|cx| {
            let mut composer = Composer::new(sync, io, drafts, deployments, thread, window, cx);
            composer.set_placeholder(tr::activity::reply_placeholder());
            composer
        });
        self.composers.insert(key, composer);
    }

    /// The entry drawn, its focus `focus` ([`RowStops::focus_of`]).
    fn entry(
        &self,
        entry: &Entry,
        focus: FocusHandle,
        column: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let scope = self.scope(entry.domain.as_deref())?;
        match entry.item {
            Item::Message(id) => self.feed_item(scope, id, focus, column, cx),
            Item::Channel { channel, newest } => {
                self.channel_item(scope, channel, newest, focus, column, cx)
            }
            Item::Thread { thread, newest } => {
                self.thread_item(scope, thread, newest, focus, column, cx)
            }
        }
    }

    /// One message said outside any thread: where, whether it is unread, a way to it, and,
    /// while it is unread, Mark read.
    fn feed_item(
        &self,
        scope: Scope<'_>,
        id: MessageId,
        focus: FocusHandle,
        column: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let store = scope.sync.store();
        let message = scope.on_demand.held(&store, id, cx).ok()??;
        let channel = message.channel_id;
        let unread = store
            .read_state(channel)
            .is_none_or(|state| id > state.last_read);
        let place = channel_place(&store, channel, scope.domain);
        let actions = unread
            .then(|| mark_read_action(scope.sync, channel, id))
            .into_iter()
            .collect();
        let listed = Listed {
            id,
            message: Some(message),
            community: place.community,
            go: Some(place.destination_of(message).at(scope.domain)),
            place: Some(place.line),
            on_go: None,
            actions,
            unread,
            column,
            focus: Some(focus),
        };
        Some(listed::row(
            listed,
            scope.bodies,
            scope.sync,
            &self.io,
            &self.navigate,
            cx,
        ))
    }

    /// The messages of an entry's window: its latest page, read here when the store's window
    /// does not reach it. `None` while it is read; `Err` when that read failed.
    fn latest_window(
        &self,
        scope: Scope<'_>,
        channel: ChannelId,
        cx: &App,
    ) -> Result<Option<Vec<MessageId>>, ()> {
        if let Some(window) = scope.sync.store().messages(channel)
            && window.at_latest
        {
            return Ok(Some(window.ids.clone()));
        }
        let key = (scope.domain.map(str::to_owned), channel);
        let mut latest = self.latest.borrow_mut();
        match latest.get(&key) {
            Some(Latest::Failed) => return Err(()),
            Some(Latest::Reading) => return Ok(None),
            None => {}
        }
        latest.insert(key.clone(), Latest::Reading);
        let (load, this) = (scope.sync.load_latest(channel), self.this.clone());
        cx.spawn(async move |cx| {
            let read = load.await;
            let _ = this.update(cx, |personal, cx| {
                match read {
                    Ok(()) => personal.latest.borrow_mut().remove(&key),
                    Err(_) => personal.latest.borrow_mut().insert(key, Latest::Failed),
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
        scope: Scope<'_>,
        channel: ChannelId,
        newest: MessageId,
        focus: FocusHandle,
        column: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let window = self.latest_window(scope, channel, cx);
        let store = scope.sync.store();
        let place = channel_place(&store, channel, scope.domain);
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
        let destination = place
            .place
            .map(|_| place.destination(channel, None).at(scope.domain));
        let (head, said) = self.entry_head(
            scope,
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
                scope,
                &format!("channel-{}-messages", channel.0),
                tr::activity::latest_unread(),
                &ids,
                community,
                column,
                cx,
            ),
        };
        Some(item(
            SharedString::from(format!("entry-item-{}", channel.0)),
            v_flex()
                .id(SharedString::from(format!("entry-{}", channel.0)))
                .test_support()
                .role(Role::Article)
                .aria_label(said)
                .map(|entry| stop_at(entry, &focus, cx))
                .gap_1()
                .py_1p5()
                .child(head)
                .child(messages),
        ))
    }

    /// A thread with replies in the feed: where the thread is, whether its newest reply is
    /// unread, a way to it, Mark read, its latest replies whoever wrote them, oldest first, and
    /// its message box, so the reader answers without leaving. A thread deleted since, or left
    /// with no replies, leaves the feed.
    fn thread_item(
        &self,
        scope: Scope<'_>,
        thread: ChannelId,
        newest: MessageId,
        focus: FocusHandle,
        column: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if scope.sync.store().channel_removed(thread) {
            return None;
        }
        let replies = match self.latest_window(scope, thread, cx) {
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
        let store = scope.sync.store();
        let place = channel_place(&store, thread, scope.domain);
        let unread = store.thread_read(thread).is_none_or(|read| newest > read);
        let destination = place
            .thread
            .zip(place.place)
            .map(|_| place.destination(thread, None).at(scope.domain));
        let community = place.community;
        drop(store);
        let (head, said) = self.entry_head(
            scope,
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
                scope,
                &format!("thread-{}-replies", thread.0),
                tr::activity::latest_replies(),
                &ids,
                community,
                column,
                cx,
            ),
        };
        Some(item(
            SharedString::from(format!("entry-item-{}", thread.0)),
            v_flex()
                .id(SharedString::from(format!("entry-{}", thread.0)))
                .test_support()
                .role(Role::Article)
                .aria_label(said)
                .map(|entry| stop_at(entry, &focus, cx))
                .gap_1()
                .py_1p5()
                .child(head)
                .child(messages)
                .children(
                    self.composers
                        .get(&(scope.domain.map(str::to_owned), thread))
                        .map(|composer| {
                            // Up and Down in the box are its own, never the feed's.
                            div()
                                .px_2()
                                .on_key_down(|event, _, cx| {
                                    if matches!(event.keystroke.key.as_str(), "up" | "down") {
                                        cx.stop_propagation();
                                    }
                                })
                                .child(composer.clone())
                        }),
                ),
        ))
    }

    /// An entry's messages, under a line along their start edge; one gone since leaves it.
    #[allow(clippy::too_many_arguments)]
    fn entry_messages(
        &self,
        scope: Scope<'_>,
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
                    let store = scope.sync.store();
                    match scope.on_demand.held(&store, id, cx) {
                        Err(()) => return None,
                        Ok(message) => message.is_some(),
                    }
                };
                let store = scope.sync.store();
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
                    focus: None,
                };
                let row = listed::row(
                    listed,
                    scope.bodies,
                    scope.sync,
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
    /// and its actions, which right-clicking it offers by name too (`EntryMenu`); and what it
    /// says, which names the entry.
    #[allow(clippy::too_many_arguments)]
    fn entry_head(
        &self,
        scope: Scope<'_>,
        id: &str,
        unread: bool,
        place: String,
        count: Option<String>,
        destination: Option<aspen_client_core::route::Destination>,
        channel: ChannelId,
        newest: MessageId,
        thread: bool,
        cx: &mut Context<Self>,
    ) -> (AnyElement, String) {
        let tokens = cx.tokens();
        let mark_read = unread.then(|| mark_read_action(scope.sync, channel, newest));
        let menu_mark = mark_read.clone();
        let (navigate, menu_destination) = (self.navigate.clone(), destination.clone());
        let sync = scope.sync.clone();
        let label = place.clone();
        let said = joined(
            unread
                .then(tr::activity::unread)
                .into_iter()
                .chain([place.clone()])
                .chain(count.clone()),
        );
        let head = div()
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
                            None,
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
            .into_any_element();
        (head, said)
    }

    /// Marks every entry shown and every thread read so far read, each through its own
    /// deployment, then reads the feed afresh, since more threads may wait behind those read.
    fn mark_all_read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.feed.marking {
            return;
        }
        let entries = self.entries(cx);
        let marks: Vec<(Sync, Vec<ReadPosition>)> = self
            .scopes()
            .into_iter()
            .map(|scope| {
                let positions = entries
                    .iter()
                    .filter(|entry| entry.domain.as_deref() == scope.domain)
                    .filter_map(|entry| match entry.item {
                        Item::Channel { channel, newest } => Some((channel, newest)),
                        Item::Thread { thread, newest } => Some((thread, newest)),
                        Item::Message(_) => None,
                    })
                    .map(|(channel, last_read)| ReadPosition { channel, last_read })
                    .collect();
                (scope.sync.clone(), positions)
            })
            .filter(|(_, positions): &(Sync, Vec<ReadPosition>)| !positions.is_empty())
            .collect();
        self.feed.marking = true;
        cx.notify();
        cx.spawn_in(window, async move |personal, cx| {
            let marked =
                futures::future::join_all(marks.into_iter().map(|(sync, positions)| async move {
                    let marked = sync.mark_many_read(positions).await;
                    (sync, marked)
                }))
                .await;
            let _ = personal.update_in(cx, |personal, window, cx| {
                for (sync, marked) in marked {
                    if let Err(error) = marked {
                        say_failure(&sync, &error, window, cx);
                    }
                }
                personal.feed.marking = false;
                personal.feed.reloads += 1;
                personal.follow_feed(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// What the feed shows, chosen in the rail (`ActivityFilters.tsx`): each deployment, and
    /// within it the reader's DMs and each of their communities there. What is left out is
    /// remembered on this device.
    pub(super) fn filters(&self, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let open = self.filters_open;
        let groups: Vec<AnyElement> = self
            .scopes()
            .into_iter()
            .map(|scope| self.deployment_filters(scope, cx))
            .collect();
        v_flex()
            .pt_2()
            .min_w_0()
            .child(
                div()
                    .id("activity-filters-heading")
                    .role(Role::Heading)
                    .aria_level(2)
                    .aria_label(tr::activity::show())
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
                        .gap_2()
                        .min_w_0()
                        .children(groups),
                )
            })
            .into_any_element()
    }

    /// One deployment's filters: the deployment, and within it the reader's DMs and each of
    /// their communities there, which are disabled while the deployment is left out.
    fn deployment_filters(&self, scope: Scope<'_>, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let hidden = hidden(&self.sync);
        let domain = scope.domain;
        let communities: Vec<(CommunityId, String)> = scope
            .sync
            .store()
            .communities()
            .iter()
            .map(|community| (community.id, community.name.clone()))
            .collect();
        let deployment = FeedPart::Deployment { domain };
        let shown = !hidden.contains(&hidden_key(deployment));
        // The home's ids are bare; another deployment's name it.
        let id = |base: String| match domain {
            None => base,
            Some(domain) => format!("{base}-{domain}"),
        };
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
        let name = domain.map_or_else(tr::activity::this_server, str::to_owned);
        let deployment_choice = choice(
            id("show-deployment".into()),
            deployment,
            name.clone(),
            false,
        );
        let dms_choice = choice(
            id("show-dms".into()),
            FeedPart::Dms { domain },
            tr::activity::dms(),
            !shown,
        );
        let community_choices: Vec<_> = communities
            .into_iter()
            .map(|(community, name)| {
                choice(
                    id(format!("show-community-{}", community.0)),
                    FeedPart::Community { domain, community },
                    name,
                    !shown,
                )
            })
            .collect();
        v_flex()
            .id(SharedString::from(id("activity-filters-deployment".into())))
            .role(Role::Group)
            .aria_label(name)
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
            )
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
fn feed_skeleton() -> Stateful<Div> {
    v_flex()
        .id("activity-loading")
        .role(Role::Status)
        .aria_label(tr::activity::loading())
        .aria_busy(true)
        .gap_1()
        .children((0..4).map(listed::row_skeleton))
}

fn entry_skeleton(label: String, cx: &App) -> AnyElement {
    v_flex()
        .id(SharedString::from(format!("loading-{label}")))
        .role(Role::Status)
        .aria_label(label)
        .aria_busy(true)
        .gap_1()
        .ms(px(8.), cx)
        .border_s(px(2.), cx)
        .border_color(cx.tokens().line)
        .child(listed::row_skeleton(0))
        .child(listed::row_skeleton(1))
        .into_any_element()
}
