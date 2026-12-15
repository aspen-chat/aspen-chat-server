//! Message search (`SearchDialog.tsx`): the channel and DM headers' search control and the
//! dialog it opens, searching the messages the reader may read in the channel or DM it was opened
//! from, its community, or this server, by words, what they hold, whom they tag, and, within a
//! community, who wrote them.
//!
//! A deployment reads only so far back in one request, so a search that has found nothing is
//! asked again from where it read to (`Sync::search_until_found`), the wait saying how far back
//! it has got and offering to stop. Each result is a plain-text preview, its tags read as names
//! and each spoiler as a word for one, since nothing in a result can be revealed, linking to the
//! message where it was said. The client signs in to one deployment, so there is no searching
//! every deployment; merging several is `aspen_client_core::search::merge`'s.

use crate::failure::failure_text;
use crate::icons::Icon;
use crate::listed;
use crate::manage::picker::MemberPicker;
use crate::navigate::Navigate;
use crate::theme::ActiveTokens as _;
use aspen_client_api::MessageHolding;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::place::channel_place;
use aspen_client_core::search::position_time;
use aspen_client_core::sync::{GiveUp, MessageSearch, Sync};
use aspen_client_io::Io;
use aspen_client_markup::mask_spoilers;
use aspen_client_markup::reply_preview::decode_tags;
use aspen_wire::message::MessageKind;
use aspen_wire::message_enum::Message;
use aspen_wire::{ChannelId, CommunityId, MessageId, UserId};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{
    Button, ButtonVariants as _, Toggle, ToggleGroup, ToggleVariants as _,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// Where a search looks: the channel it was opened from, its community, or this server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    Channel,
    Community,
    Server,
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

/// The header's search control, opening the search of `opened`.
pub fn button(
    sync: &Sync,
    io: &Io,
    navigate: &Navigate,
    opened: Opened,
) -> impl IntoElement + use<> {
    let label: SharedString = tr::search::open().into();
    let (sync, io, navigate) = (sync.clone(), io.clone(), navigate.clone());
    Button::new("search-open")
        .ghost()
        .small()
        .icon(Icon::MagnifyingGlass)
        .accessibility_label(label.clone())
        .tooltip(label)
        .on_click(move |_, window, cx| {
            let panel = cx.new(|cx| {
                SearchPanel::new(
                    sync.clone(),
                    io.clone(),
                    navigate.clone(),
                    opened.clone(),
                    window,
                    cx,
                )
            });
            // Enter in a field confirms the dialog, which searches through `on_ok` and stays open.
            window.open_dialog(cx, move |dialog, _, _| {
                let searching = panel.clone();
                dialog
                    .title(tr::search::heading())
                    .w(px(WIDTH))
                    .child(panel.clone())
                    .on_ok(move |_, window, cx| {
                        searching.update(cx, |panel, cx| panel.search(false, window, cx));
                        false
                    })
            });
        })
}

/// What the search has found, and what asking it said when it failed.
struct Searched {
    messages: Vec<Message>,
    /// Whether it has nothing older to give.
    exhausted: bool,
    /// Where its next page is asked for from; `None` before it has read anything.
    searched_to: Option<MessageId>,
    problem: Option<String>,
}

struct SearchPanel {
    sync: Sync,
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
    searched: Option<Searched>,
    /// The search under way, given up by a new one, by stopping, or by closing.
    pending: Option<(GiveUp, Task<()>)>,
    /// How far back the search under way has read, once a round of it found nothing.
    reading: Option<MessageId>,
    _words: Subscription,
}

impl SearchPanel {
    fn new(
        sync: Sync,
        io: Io,
        navigate: Navigate,
        opened: Opened,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SearchPanel {
        let words = cx.new(|cx| InputState::new(window, cx));
        words.update(cx, |words, cx| words.focus(window, cx));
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
            io,
            navigate,
            opened,
            words,
            holding: Vec::new(),
            tagging_me: false,
            author: None,
            picker,
            searched: None,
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

    fn query(&self, cx: &App) -> MessageSearch {
        let text = self.text(cx);
        MessageSearch {
            text: (!text.is_empty()).then_some(text),
            holding: self.holding.clone(),
            author: self.author.filter(|_| self.by_author()),
            mentions: self
                .tagging_me
                .then(|| self.sync.store().my_user_id())
                .flatten(),
            community: self
                .opened
                .community
                .filter(|_| self.scope == Scope::Community),
            channel: (self.scope == Scope::Channel).then_some(self.opened.channel),
        }
    }

    /// Searches afresh, or, with `more`, for what is older than what was found, in place of any
    /// search under way. A search given up or failed part way keeps where it had read to, so it
    /// goes on from there when asked for more.
    fn search(&mut self, more: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        if let Some((give_up, _)) = self.pending.take() {
            give_up.give_up();
        }
        let (before, earlier) = match (&self.searched, more) {
            (Some(searched), true) => (searched.searched_to, searched.messages.clone()),
            _ => (None, Vec::new()),
        };
        let search = self.query(cx);
        let sync = self.sync.clone();
        let give_up = GiveUp::default();
        let given_up = give_up.clone();
        self.reading = None;
        let task = cx.spawn_in(window, async move |panel, cx| {
            let rounds = panel.clone();
            let mut round_cx = cx.clone();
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
            let _ = panel.update(cx, |panel, cx| {
                panel.searched = Some(match found {
                    Ok(page) => {
                        let mut messages = earlier;
                        messages.extend(page.messages);
                        Searched {
                            messages,
                            exhausted: !page.more,
                            searched_to: page.searched_to,
                            problem: None,
                        }
                    }
                    Err((error, reached)) => Searched {
                        messages: earlier,
                        exhausted: reached.is_none(),
                        searched_to: reached,
                        problem: Some(failure_text(&error, panel.sync.client().base_url())),
                    },
                });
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
                    .label(if pending {
                        tr::search::searching()
                    } else {
                        tr::search::submit()
                    })
                    .disabled(!self.ready(cx) || pending)
                    .on_click(cx.listener(|panel, _, window, cx| panel.search(false, window, cx))),
            )
    }

    /// One message found: who wrote it and when, where, and its text with its tags as names and
    /// each spoiler as a word for one, going to it in place (in its thread, for a reply).
    fn result(&self, message: &Message, cx: &App) -> AnyElement {
        let tokens = cx.tokens();
        let store = self.sync.store();
        let place = channel_place(&store, message.channel_id, None);
        let author = crate::replies::person_name(message.author, place.community, &store)
            .unwrap_or_else(tr::unknown_user);
        // Spoilers first: a name may hold what would read as a marker.
        let text = decode_tags(
            &mask_spoilers(&message.content, &tr::replies::spoiler()),
            |id| {
                uuid::Uuid::parse_str(id)
                    .ok()
                    .and_then(|id| store.user(UserId::from(id)))
                    .map(|user| user.name.clone())
            },
            |id| {
                uuid::Uuid::parse_str(id)
                    .ok()
                    .and_then(|id| store.role(id.into()))
                    .map(|role| role.name.clone())
            },
        );
        let name_color =
            crate::manage::colors::name_color(&self.sync, message.author, place.community, cx);
        drop(store);
        let sent = i18n::date_time(self.io.local_time(message.timestamp.timestamp_millis()));
        let destination = place.destination_of(message);
        let navigate = self.navigate.clone();
        let attachments = message.attachments.len();
        div()
            .id(SharedString::from(format!("result-item-{}", message.id.0)))
            .role(Role::ListItem)
            .child(
                v_flex()
                    .id(SharedString::from(format!("result-{}", message.id.0)))
                    .test_support()
                    .role(Role::Link)
                    .aria_label(format!("{}: {author}, {}", tr::search::jump(), place.line))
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
                    .when(!text.is_empty(), |row| {
                        row.child(div().line_clamp(3).whitespace_normal().child(text))
                    })
                    .when(message.kind == MessageKind::Poll, |row| {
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

    fn results(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tokens = cx.tokens();
        let pending = self.pending.is_some();
        let skeleton = |count: usize| {
            v_flex()
                .id("search-loading")
                .role(Role::Status)
                .aria_label(tr::loading())
                .gap_1()
                .children((0..count).map(listed::row_skeleton))
        };
        let Some(searched) = &self.searched else {
            return pending.then(|| skeleton(4).into_any_element());
        };
        let failure = searched.problem.clone().map(|problem| {
            div()
                .id("search-failed")
                .role(Role::Alert)
                .aria_label(tr::search::failed_on(tr::search::scope_server(), &problem))
                .rounded_md()
                .bg(tokens.danger_soft)
                .px_3()
                .py_2()
                .text_sm()
                .text_color(tokens.danger)
                .child(tr::search::failed_on(tr::search::scope_server(), &problem))
        });
        let list = if searched.messages.is_empty() {
            let nothing = match searched.searched_to.filter(|_| !searched.exhausted) {
                Some(back_to) => {
                    tr::search::none_back_to(i18n::date(self.io.local_time(position_time(back_to))))
                }
                None => tr::search::none(),
            };
            (searched.problem.is_none()).then(|| {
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
                    .children(
                        searched
                            .messages
                            .iter()
                            .map(|message| self.result(message, cx)),
                    )
                    .into_any_element(),
            )
        };
        let more = (!searched.exhausted).then(|| {
            Button::new("search-more")
                .ghost()
                .small()
                .label(tr::search::more())
                .disabled(pending)
                .on_click(cx.listener(|panel, _, window, cx| panel.search(true, window, cx)))
        });
        Some(
            v_flex()
                .gap_2()
                .children(failure)
                .children(list)
                .when(pending, |results| results.child(skeleton(2)))
                .children(more.map(|more| h_flex().justify_center().child(more)))
                .into_any_element(),
        )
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
                            .ghost()
                            .small()
                            .label(tr::search::stop())
                            .on_click(cx.listener(|panel, _, _, cx| panel.stop(cx))),
                    )
            });
        let results = self.results(cx);
        v_flex()
            .id("search-panel")
            .gap_4()
            .child(self.form(cx))
            .children(deeper)
            .children(results.map(|results| {
                div()
                    .id("search-scroll")
                    .max_h(px(RESULTS_HEIGHT))
                    .overflow_y_scroll()
                    .child(results)
            }))
    }
}
