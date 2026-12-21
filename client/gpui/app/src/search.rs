//! Message search (`SearchDialog.tsx`): the channel and DM headers' search control and the
//! dialog it opens, searching the messages the reader may read in the channel or DM it was opened
//! from, its community, this server, or, while the account uses several, every deployment it
//! uses, each through its own sync, by words, what they hold, whom they tag, and, within a
//! community, who wrote them.
//!
//! A deployment reads only so far back in one request, so a search that has found nothing is
//! asked again from where it read to (`Sync::search_until_found`), the wait saying how far back
//! it has got and offering to stop. Each result is a plain-text preview, its tags read as names
//! and each spoiler as a word for one, since nothing in a result can be revealed, linking to the
//! message where it was said, on its own deployment. Several deployments' results are put in one
//! list by `aspen_client_core::search::merge`, which shows nothing older than where a deployment
//! with more to give has read to.

use crate::blocking::hidden_message;
use crate::dialogs::{self, Enter, InLargeDialog as _, LargeDialog as _};
use crate::failure::failure_text;
use crate::heard::{Teller, joined};
use crate::home::{Source, Sources};
use crate::icons::Icon;
use crate::layout::{IconButton as _, accent_words};
use crate::listed;
use crate::manage::picker::MemberPicker;
use crate::navigate::Navigate;
use crate::theme::ActiveTokens as _;
use aspen_client_api::MessageHolding;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::place::channel_place;
use aspen_client_core::route::Destination;
use aspen_client_core::search::{SourceResults, merge, position_time};
use aspen_client_core::sync::{GiveUp, MessageSearch, Sync};
use aspen_client_io::Io;
use aspen_wire::message::MessageKind;
use aspen_wire::message_enum::Message;
use aspen_wire::{ChannelId, CommunityId, MessageId, UserId};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{
    Button, ButtonVariants as _, Toggle, ToggleGroup, ToggleVariants as _,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;
use std::rc::Rc;

/// Where a search looks: the channel it was opened from, its community, this server, or every
/// deployment the account uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    Channel,
    Community,
    Server,
    Everywhere,
}

const HOLDINGS: [MessageHolding; 3] = [
    MessageHolding::Attachment,
    MessageHolding::Image,
    MessageHolding::Poll,
];

/// How wide the dialog is, and the most its results grow to before they scroll.
const WIDTH: f32 = 560.;
const RESULTS_HEIGHT: f32 = 400.;

/// The place a search was opened from.
#[derive(Clone)]
pub struct Opened {
    pub channel: ChannelId,
    /// The channel's name, or the DM's title.
    pub name: String,
    /// The channel's community; `None` for a DM.
    pub community: Option<CommunityId>,
}

/// The header's search control, opening the search of `opened`, made on the deployment `sync` is
/// of, or on every one of `sources`.
pub fn button(
    sync: &Sync,
    sources: &Sources,
    io: &Io,
    navigate: &Navigate,
    opened: Opened,
) -> impl IntoElement + use<> {
    let label: SharedString = tr::search::open().into();
    let (sync, sources, io, navigate) =
        (sync.clone(), sources.clone(), io.clone(), navigate.clone());
    Button::new("search-open")
        .ghost()
        .in_a_bar(Icon::MagnifyingGlass, 20., 4.)
        .accessibility_label(label.clone())
        .tooltip(label)
        .on_click(move |_, window, cx| {
            let panel = cx.new(|cx| {
                SearchPanel::new(
                    sync.clone(),
                    sources.clone(),
                    io.clone(),
                    navigate.clone(),
                    opened.clone(),
                    window,
                    cx,
                )
            });
            let words = panel.read(cx).words.clone();
            let enter = Enter::submits(&panel, |panel, window, cx| panel.search(false, window, cx));
            dialogs::open(window, cx, enter, move |dialog, _, _| {
                dialog
                    .title(tr::search::heading())
                    .w(px(WIDTH))
                    .large_around({
                        let panel = panel.clone();
                        move || panel.clone().into_any_element()
                    })
            });
            words.update(cx, |words, cx| words.focus(window, cx));
        })
}

/// What one deployment's search has found, and what asking it said when it failed.
struct Searched {
    /// The deployment searched, by domain; `None` for the one the dialog was opened on, outside a
    /// search of every deployment, and for the home within one.
    domain: Option<String>,
    sync: Sync,
    messages: Vec<Message>,
    /// Whether it has nothing older to give.
    exhausted: bool,
    /// Where its next page is asked for from; `None` before it has read anything.
    searched_to: Option<MessageId>,
    problem: Option<String>,
}

struct SearchPanel {
    sync: Sync,
    sources: Sources,
    io: Io,
    navigate: Navigate,
    opened: Opened,
    words: Entity<InputState>,
    scope: Scope,
    holding: Vec<MessageHolding>,
    tagging_me: bool,
    author: Option<UserId>,
    /// Who wrote a message is asked only within a community, where there are members to pick.
    picker: Option<Entity<MemberPicker>>,
    /// Each deployment searched, in the order of `sources`; `None` before a search.
    searched: Option<Vec<Searched>>,
    /// Whether `searched` is of every deployment.
    searched_everywhere: bool,
    /// The search under way, given up by a new one, by stopping, or by closing.
    pending: Option<(GiveUp, Task<()>)>,
    /// How far back the search under way has read, once a round of it found nothing.
    reading: Option<MessageId>,
    _words: Subscription,
}

impl SearchPanel {
    fn new(
        sync: Sync,
        sources: Sources,
        io: Io,
        navigate: Navigate,
        opened: Opened,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SearchPanel {
        let words = cx.new(|cx| InputState::new(window, cx));
        let subscription = cx.subscribe(&words, |_, _, event: &InputEvent, cx| match event {
            InputEvent::Change => cx.notify(),
            // Enter confirms the dialog, which searches.
            InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
        });
        let this = cx.entity().downgrade();
        let picker = opened.community.map(|community| {
            cx.new(|cx| {
                MemberPicker::new(
                    sync.clone(),
                    community,
                    tr::search::from().into(),
                    Vec::new(),
                    Rc::new(move |author, _, cx| {
                        let _ = this.update(cx, |panel, cx| {
                            panel.author = author;
                            cx.notify();
                        });
                    }),
                    window,
                    cx,
                )
                .offering_anyone(tr::search::from_anyone())
            })
        });
        SearchPanel {
            scope: if opened.community.is_some() {
                Scope::Community
            } else {
                Scope::Channel
            },
            sync,
            sources,
            io,
            navigate,
            opened,
            words,
            holding: Vec::new(),
            tagging_me: false,
            author: None,
            picker,
            searched: None,
            searched_everywhere: false,
            pending: None,
            reading: None,
            _words: subscription,
        }
    }

    fn by_author(&self) -> bool {
        self.opened.community.is_some() && matches!(self.scope, Scope::Channel | Scope::Community)
    }

    fn text(&self, cx: &App) -> String {
        self.words.read(cx).value().trim().to_owned()
    }

    /// Whether anything is asked for: the deployment refuses a search of nothing.
    fn ready(&self, cx: &App) -> bool {
        !self.text(cx).is_empty()
            || !self.holding.is_empty()
            || self.tagging_me
            || (self.by_author() && self.author.is_some())
    }

    /// What is asked of the deployment `sync` is of: whom tagging the reader names is the
    /// reader's account there.
    fn query(&self, sync: &Sync, cx: &App) -> MessageSearch {
        let text = self.text(cx);
        MessageSearch {
            text: (!text.is_empty()).then_some(text),
            holding: self.holding.clone(),
            author: self.author.filter(|_| self.by_author()),
            mentions: self.tagging_me.then(|| sync.store().my_user_id()).flatten(),
            community: self
                .opened
                .community
                .filter(|_| self.scope == Scope::Community),
            channel: (self.scope == Scope::Channel).then_some(self.opened.channel),
        }
    }

    /// Searches afresh, or, with `more`, for what is older than what was found, in place of any
    /// search under way: every deployment at once for a search of them all, each but those with
    /// nothing older to give when asked for more. A search given up or failed part way keeps where
    /// it had read to, so it goes on from there when asked for more.
    fn search(&mut self, more: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        if let Some((give_up, _)) = self.pending.take() {
            give_up.give_up();
        }
        let everywhere = self.scope == Scope::Everywhere;
        let searched: Vec<Searched> = match self.searched.take() {
            Some(searched) if more && self.searched_everywhere == everywhere => searched,
            _ if everywhere => (self.sources)()
                .into_iter()
                .map(|Source { domain, sync }| Searched::new(domain, sync))
                .collect(),
            _ => vec![Searched::new(None, self.sync.clone())],
        };
        self.searched_everywhere = everywhere;
        let asked: Vec<(usize, MessageSearch, Sync, Option<MessageId>)> = searched
            .iter()
            .enumerate()
            .filter(|(_, searched)| !searched.exhausted)
            .map(|(at, searched)| {
                let search = self.query(&searched.sync, cx);
                (at, search, searched.sync.clone(), searched.searched_to)
            })
            .collect();
        self.searched = Some(searched);
        let give_up = GiveUp::default();
        let given_up = give_up.clone();
        self.reading = None;
        let task = cx.spawn_in(window, async move |panel, cx| {
            let finds = asked.into_iter().map(|(at, search, sync, before)| {
                let (rounds, given_up) = (panel.clone(), given_up.clone());
                let mut round_cx = cx.clone();
                async move {
                    let found = sync
                        .search_until_found(
                            &search,
                            before,
                            move |searched_to| {
                                let _ = rounds.update(&mut round_cx, |panel, cx| {
                                    panel.reading = Some(searched_to);
                                    cx.notify();
                                });
                            },
                            &given_up,
                        )
                        .await;
                    (at, found)
                }
            });
            let found = futures::future::join_all(finds).await;
            let _ = panel.update(cx, |panel, cx| {
                if let Some(searched) = &mut panel.searched {
                    for (at, found) in found {
                        if let Some(searched) = searched.get_mut(at) {
                            searched.took(found);
                        }
                    }
                }
                panel.pending = None;
                panel.reading = None;
                cx.notify();
            });
        });
        self.pending = Some((give_up, task));
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some((give_up, _)) = &self.pending {
            give_up.give_up();
        }
        cx.notify();
    }

    fn scopes(&self) -> Vec<(Scope, String)> {
        let mut scopes = vec![(
            Scope::Channel,
            match self.opened.community {
                None => tr::search::scope_conversation(),
                Some(_) => tr::search::scope_channel(&self.opened.name),
            },
        )];
        if let Some(community) = self.opened.community {
            let name = self
                .sync
                .store()
                .community(community)
                .map(|community| community.name.clone())
                .unwrap_or_default();
            scopes.push((Scope::Community, tr::search::scope_community(name)));
        }
        scopes.push((Scope::Server, tr::search::scope_server()));
        if (self.sources)().len() > 1 {
            scopes.push((Scope::Everywhere, tr::search::scope_everywhere()));
        }
        scopes
    }

    fn form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let scopes = self.scopes();
        let chosen = scopes
            .iter()
            .position(|(scope, _)| *scope == self.scope)
            .unwrap_or(0);
        let kinds: Vec<Scope> = scopes.iter().map(|(scope, _)| *scope).collect();
        let pending = self.pending.is_some();
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(field_label(tr::search::text()))
                    .child(Input::new(&self.words).aria_label(tr::search::text()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(tokens.ink_muted)
                            .child(tr::search::text_hint()),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(field_label(tr::search::scope()))
                    .child(
                        ToggleGroup::new("search-scope")
                            .accessibility_label(tr::search::scope())
                            .single()
                            .outline()
                            .small()
                            .children(scopes.into_iter().enumerate().map(|(at, (_, label))| {
                                Toggle::new(("search-scope", at))
                                    .label(label)
                                    .checked(at == chosen)
                            }))
                            .on_click(cx.listener(move |panel, checked: &Vec<bool>, _, cx| {
                                // One is always chosen: pressing the chosen one keeps it.
                                if let Some(at) = checked.iter().position(|on| *on) {
                                    panel.scope = kinds[at];
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(field_label(tr::search::has()))
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .flex_wrap()
                            .gap_1()
                            .child(
                                ToggleGroup::new("search-has")
                                    .accessibility_label(tr::search::has())
                                    .outline()
                                    .small()
                                    .children(HOLDINGS.iter().enumerate().map(|(at, holding)| {
                                        Toggle::new(("search-has", at))
                                            .label(holding_label(*holding))
                                            .checked(self.holding.contains(holding))
                                    }))
                                    .on_click(cx.listener(|panel, checked: &Vec<bool>, _, cx| {
                                        panel.holding = HOLDINGS
                                            .iter()
                                            .zip(checked)
                                            .filter(|(_, on)| **on)
                                            .map(|(holding, _)| *holding)
                                            .collect();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Toggle::new("search-tagging-me")
                                    .outline()
                                    .small()
                                    .label(tr::search::tagging_me())
                                    .checked(self.tagging_me)
                                    .on_click(cx.listener(|panel, checked: &bool, _, cx| {
                                        panel.tagging_me = *checked;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .children(
                self.picker
                    .clone()
                    .filter(|_| self.by_author())
                    .map(|picker| picker.into_any_element()),
            )
            .child(
                Button::new("search-submit")
                    .primary()
                    .large()
                    .label(if pending {
                        tr::search::searching()
                    } else {
                        tr::search::submit()
                    })
                    .disabled(!self.ready(cx) || pending)
                    .on_click(cx.listener(|panel, _, window, cx| panel.search(false, window, cx))),
            )
    }

    /// One message found on the deployment `searched` is of: who wrote it and when, where (on
    /// which deployment, for another than the home), and its text as a line of it reads elsewhere
    /// (`composer::line_of`: tags and custom emoji as names, each spoiler as a word for one), or that it is
    /// blocked where the reader blocked its author, going
    /// to it in place (in its thread, for a reply) on its
    /// deployment.
    fn result(&self, searched: &Searched, message: &Message, cx: &App) -> AnyElement {
        let tokens = cx.tokens();
        let sync = &searched.sync;
        let store = sync.store();
        let place = channel_place(&store, message.channel_id, searched.domain.as_deref());
        let author = crate::replies::person_name(message.author, place.community, &store)
            .unwrap_or_else(tr::unknown_user);
        let blocked = store.silenced(message.author);
        let text = if blocked {
            String::new()
        } else {
            crate::composer::line_of(&message.content, &store, place.community)
        };
        let heard = Teller {
            store: &store,
            sync,
            community: place.community,
            hosts: &sync.known_hosts(),
            revealed: &HashSet::new(),
            revealed_files: None,
            loopback: sync.client().loopback_plain_text(),
            time: &|at| i18n::date_time(self.io.local_time(at)),
            document: &|message| Rc::new(aspen_client_markup::parse(&message.content)),
        }
        .quoted(message)
        .whole();
        let name_color =
            crate::manage::colors::name_color(sync, message.author, place.community, cx);
        drop(store);
        let sent = i18n::date_time(self.io.local_time(message.timestamp.timestamp_millis()));
        let destination = self.destination_of(searched, place.destination_of(message));
        let navigate = self.navigate.clone();
        let attachments = if blocked {
            0
        } else {
            message.attachments.len()
        };
        div()
            .id(SharedString::from(format!("result-item-{}", message.id.0)))
            .role(Role::ListItem)
            .child(
                v_flex()
                    .id(SharedString::from(format!("result-{}", message.id.0)))
                    .test_support()
                    .role(Role::Link)
                    .aria_label(joined([heard, place.line.clone()]))
                    .tab_index(0)
                    .gap_0p5()
                    .px_2()
                    .py_1p5()
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .hover(|row| row.bg(tokens.surface_hover))
                    .focus_visible(|row| row.border_1().border_color(tokens.accent))
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        navigate(destination.clone(), window, cx)
                    })
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .flex_wrap()
                            .items_baseline()
                            .gap_x_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .when_some(name_color, |name, color| name.text_color(color))
                                    .child(author.clone()),
                            )
                            .child(div().text_xs().text_color(tokens.ink_faint).child(sent)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(tokens.ink_muted)
                            .child(place.line.clone()),
                    )
                    .when(blocked, |row| row.child(hidden_message(cx)))
                    .when(!text.is_empty(), |row| {
                        row.child(
                            div()
                                .line_clamp(3)
                                .whitespace_normal()
                                .child(text.clone())
                                .test_text(text),
                        )
                    })
                    .when(message.kind == MessageKind::Poll && !blocked, |row| {
                        row.child(div().text_color(tokens.ink_muted).child(tr::search::poll()))
                    })
                    .when(attachments > 0, |row| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(tokens.ink_muted)
                                .child(tr::search::attachments(attachments)),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Where `to`, a route of the deployment `searched` is of, leads from the deployment shown:
    /// in a search of every deployment, the home's results go to the home by its name among
    /// deployments, since another may be shown.
    fn destination_of(&self, searched: &Searched, to: Destination) -> Destination {
        match (&searched.domain, self.searched_everywhere) {
            (Some(domain), _) => to.at(Some(domain)),
            (None, true) => {
                let home = (self.sources)()
                    .into_iter()
                    .find(|source| source.domain.is_none())
                    .and_then(|home| home.sync.federation_domain());
                to.at(home.as_deref())
            }
            (None, false) => to,
        }
    }

    fn results(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tokens = cx.tokens();
        let pending = self.pending.is_some();
        let skeleton = |count: usize| {
            v_flex()
                .id("search-loading")
                .role(Role::Status)
                .aria_label(tr::loading())
                .aria_busy(true)
                .gap_1()
                .children((0..count).map(listed::row_skeleton))
        };
        let Some(all) = &self.searched else {
            return pending.then(|| skeleton(4).into_any_element());
        };
        let failures = all.iter().filter_map(|searched| {
            let problem = searched.problem.clone()?;
            let failed = tr::search::failed_on(
                searched
                    .domain
                    .clone()
                    .unwrap_or_else(tr::search::scope_server),
                &problem,
            );
            Some(
                div()
                    .id(SharedString::from(format!(
                        "search-failed-{}",
                        searched.domain.as_deref().unwrap_or("here")
                    )))
                    .role(Role::Alert)
                    .aria_label(failed.clone())
                    .rounded_md()
                    .bg(tokens.danger_soft)
                    .px_3()
                    .py_2()
                    .text_sm()
                    .text_color(tokens.danger)
                    .child(failed),
            )
        });
        let keys: Vec<String> = all
            .iter()
            .map(|searched| searched.domain.clone().unwrap_or_default())
            .collect();
        let shown = merge(
            &all.iter()
                .zip(&keys)
                .map(|(searched, key)| SourceResults {
                    key,
                    messages: &searched.messages,
                    exhausted: searched.exhausted,
                    read_to: searched
                        .searched_to
                        .filter(|_| !searched.exhausted)
                        .map(position_time),
                })
                .collect::<Vec<_>>(),
        );
        let exhausted = all.iter().all(|searched| searched.exhausted);
        let failed = all.iter().any(|searched| searched.problem.is_some());
        let list = if shown.is_empty() {
            // How far back it read, where one deployment was searched.
            let back_to = match all.as_slice() {
                [searched] => searched.searched_to.filter(|_| !searched.exhausted),
                _ => None,
            };
            let nothing = match back_to {
                Some(back_to) => {
                    tr::search::none_back_to(i18n::date(self.io.local_time(position_time(back_to))))
                }
                None => tr::search::none(),
            };
            (!failed).then(|| {
                div()
                    .id("search-none")
                    .test_support()
                    .aria_label(nothing.clone())
                    .text_sm()
                    .text_color(tokens.ink_muted)
                    .child(nothing)
                    .into_any_element()
            })
        } else {
            Some(
                v_flex()
                    .id("search-results")
                    .test_support()
                    .role(Role::List)
                    .aria_label(tr::search::results())
                    .gap_1()
                    .children(shown.into_iter().filter_map(|(key, message)| {
                        let searched = all.iter().find(|searched| {
                            searched.domain.as_deref().unwrap_or_default() == key
                        })?;
                        Some(self.result(searched, message, cx))
                    }))
                    .into_any_element(),
            )
        };
        let more = (!exhausted).then(|| {
            Button::new("search-more")
                .custom(accent_words(cx))
                .label(tr::search::more())
                .disabled(pending)
                .on_click(cx.listener(|panel, _, window, cx| panel.search(true, window, cx)))
        });
        Some(
            v_flex()
                .gap_2()
                .children(failures)
                .children(list)
                .when(pending, |results| results.child(skeleton(2)))
                .children(more.map(|more| h_flex().justify_center().child(more)))
                .into_any_element(),
        )
    }
}

impl Searched {
    fn new(domain: Option<String>, sync: Sync) -> Searched {
        Searched {
            domain,
            sync,
            messages: Vec::new(),
            exhausted: false,
            searched_to: None,
            problem: None,
        }
    }

    /// Takes what a search of this deployment found, after what it had found before; one that
    /// failed keeps where it had read to.
    fn took(
        &mut self,
        found: Result<
            aspen_client_core::sync::SearchPage,
            (aspen_client_core::net::Error, Option<MessageId>),
        >,
    ) {
        match found {
            Ok(page) => {
                self.messages.extend(page.messages);
                self.exhausted = !page.more;
                self.searched_to = page.searched_to;
                self.problem = None;
            }
            Err((error, reached)) => {
                self.exhausted = reached.is_none();
                self.searched_to = reached;
                self.problem = Some(failure_text(&error, self.sync.client().base_url()));
            }
        }
    }
}

fn field_label(text: String) -> impl IntoElement {
    div().text_sm().font_weight(FontWeight::MEDIUM).child(text)
}

fn holding_label(holding: MessageHolding) -> String {
    match holding {
        MessageHolding::Attachment => tr::search::has_attachment(),
        MessageHolding::Image => tr::search::has_image(),
        MessageHolding::Poll => tr::search::has_poll(),
        // Only the holdings this build offers are ever named.
        MessageHolding::Unrecognized => String::new(),
    }
}

impl Render for SearchPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let deeper = self
            .reading
            .filter(|_| self.pending.is_some())
            .map(|reading| {
                let said =
                    tr::search::deeper(i18n::date(self.io.local_time(position_time(reading))));
                h_flex()
                    .flex_row_dir(cx)
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("search-deeper")
                            .role(Role::Status)
                            .aria_label(said.clone())
                            .text_sm()
                            .text_color(tokens.ink_muted)
                            .child(said),
                    )
                    .child(
                        Button::new("search-stop")
                            .custom(accent_words(cx))
                            .small()
                            .label(tr::search::stop())
                            .on_click(cx.listener(|panel, _, _, cx| panel.stop(cx))),
                    )
            });
        let results = self.results(cx);
        v_flex()
            .id("search-panel")
            .fills_large()
            .gap_4()
            .child(self.form(cx))
            .children(deeper)
            .children(results.map(|results| {
                div()
                    .id("search-scroll")
                    .scrolls_in_large(px(RESULTS_HEIGHT))
                    .overflow_y_scroll()
                    .child(results)
            }))
    }
}
