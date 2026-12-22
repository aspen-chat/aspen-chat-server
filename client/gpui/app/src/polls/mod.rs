//! A poll in its message (`PollCard.tsx`): the question, one bar per answer showing its share of
//! the votes, the reader's own choices, and how long voting stays open. Voting is a toggle on
//! each answer while the poll is open; the tally comes from the deployment's events, each
//! carrying the poll's totals (`aspen_client_core::polls`). A poll that takes write-ins lists
//! them after its creator's options, each noting who wrote it in, and offers a field to add one
//! to anyone who has not. A poll that names its voters lists who voted for each answer, a page at
//! a time ([`VotersDialog`]). Its creator, and whoever may manage messages, may close it early.
//!
//! The card is an entity kept while its message is drawn ([`card`]), so what is typed in the
//! write-in field and a request on its way outlive a redraw of the list.

pub mod create;

use crate::avatar::{AvatarSize, avatar};
use crate::confirm::Confirm;
use crate::copy_id::{CopyIdButton, IdThing};
use crate::dialogs::{self, Enter};
use crate::failure::{failure_text, say_failure};
use crate::icons::{Icon, Weight};
use crate::layout::IconButton as _;
use crate::person_chip::name_in;
use crate::spoken;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::WriteInRequestLabel;
use aspen_client_core::i18n::tr;
use aspen_client_core::polls::{self, Choice};
use aspen_client_core::store::Missing;
use aspen_client_core::sync::Sync;
use aspen_wire::message_enum::Poll;
use aspen_wire::permissions::Permissions;
use aspen_wire::{CommunityId, PollId, UserId};
use futures::FutureExt as _;
use gpui_kit::base::{A11yDisabledExt as _, LogicalStyledExt as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Icon as KitIcon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// The widest a card is drawn (`max-w-lg`).
const CARD_WIDTH: Rems = rems(32.);
/// The side of a small icon button (gpui-kit draws one `size_6`), kept free on rows without one.
const REMOVE_BUTTON: Pixels = px(24.);

/// Lays out again the row a card is drawn in, whose height its own state changed.
pub type OnResize = Rc<dyn Fn(&mut App)>;

/// The card of `poll`, kept while it is drawn in consecutive frames under its parent's id.
pub fn card(poll: PollId, sync: &Sync, on_resize: OnResize) -> impl IntoElement {
    Slot {
        poll,
        sync: sync.clone(),
        on_resize,
    }
}

#[derive(IntoElement)]
struct Slot {
    poll: PollId,
    sync: Sync,
    on_resize: OnResize,
}

impl RenderOnce for Slot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Slot {
            poll,
            sync,
            on_resize,
        } = self;
        window.use_keyed_state(
            SharedString::from(format!("poll-{poll}")),
            cx,
            move |window, cx| PollCard::new(sync, poll, on_resize, window, cx),
        )
    }
}

pub struct PollCard {
    sync: Sync,
    poll: PollId,
    write_in: Entity<InputState>,
    adding: bool,
    /// Why the last write-in failed, shown until the next try.
    write_in_error: Option<String>,
    closing: bool,
    /// Whether the poll was open when last drawn; its closing on its own changes the card's
    /// height, which no event tells the row of.
    was_open: Option<bool>,
    /// The wait before the time left is drawn again.
    ticking: Option<Task<()>>,
    on_resize: OnResize,
    _write_in: Subscription,
}

impl PollCard {
    fn new(
        sync: Sync,
        poll: PollId,
        on_resize: OnResize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let write_in = cx.new(|cx| InputState::new(window, cx).placeholder(tr::poll::write_in()));
        let watch = cx.subscribe_in(
            &write_in,
            window,
            |card, input, event, window, cx| match event {
                InputEvent::PressEnter { .. } => card.add_write_in(window, cx),
                InputEvent::Change => {
                    // What was refused is being corrected: the refusal no longer applies.
                    card.write_in_error = None;
                    let max = card
                        .sync
                        .client()
                        .known_limits()
                        .map(|limits| limits.poll_option_chars as usize);
                    keep_line_within(input, max, window, cx);
                    cx.notify();
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        PollCard {
            sync,
            poll,
            write_in,
            adding: false,
            write_in_error: None,
            closing: false,
            was_open: None,
            ticking: None,
            on_resize,
            _write_in: watch,
        }
    }

    fn resized(&self, cx: &mut Context<Self>) {
        let on_resize = self.on_resize.clone();
        cx.defer(move |cx| on_resize(cx));
    }

    /// Draws the card again when its time left next reads differently (`usePollNow`), on the
    /// deployment's clock.
    fn keep_time(&mut self, cx: &mut Context<Self>) {
        if self.ticking.is_some() {
            return;
        }
        let now = self.sync.client().server_now_ms();
        let Some(after) = self
            .sync
            .store()
            .poll(self.poll)
            .and_then(|poll| polls::refresh_after(poll, now))
        else {
            return;
        };
        self.ticking = Some(cx.spawn(async move |card, cx| {
            cx.background_executor().timer(after).await;
            let _ = card.update(cx, |card, cx| {
                card.ticking = None;
                cx.notify();
            });
        }));
    }

    fn vote(&mut self, index: u32, mine: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (sync, poll) = (self.sync.clone(), self.poll);
        cx.spawn_in(window, async move |card, cx| {
            let done = if mine {
                sync.unvote(poll, index).await
            } else {
                sync.vote(poll, index).await
            };
            if let Err(error) = done {
                let _ = card.update_in(cx, |card, window, cx| {
                    say_failure(&card.sync, &error, window, cx)
                });
            }
        })
        .detach();
    }

    fn add_write_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let written = self.write_in.read(cx).value().trim().to_owned();
        if self.adding || written.is_empty() {
            return;
        }
        let label = match WriteInRequestLabel::try_from(written) {
            Ok(label) => label,
            Err(error) => {
                self.write_in_error = Some(error.to_string());
                self.resized(cx);
                cx.notify();
                return;
            }
        };
        self.adding = true;
        self.write_in_error = None;
        let (sync, poll) = (self.sync.clone(), self.poll);
        cx.spawn_in(window, async move |card, cx| {
            let added = sync.write_in(poll, label).await;
            let _ = card.update_in(cx, |card, window, cx| {
                card.adding = false;
                match added {
                    Ok(_) => card
                        .write_in
                        .update(cx, |input, cx| input.set_value("", window, cx)),
                    Err(error) => {
                        card.write_in_error =
                            Some(failure_text(&error, card.sync.client().base_url()));
                        card.resized(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.closing = true;
        let (sync, poll) = (self.sync.clone(), self.poll);
        cx.spawn_in(window, async move |card, cx| {
            let closed = sync.close_poll(poll).await;
            let _ = card.update_in(cx, |card, window, cx| {
                card.closing = false;
                if let Err(error) = closed {
                    say_failure(&card.sync, &error, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// One answer: a toggle that votes for it, drawn as a bar of its share; then, on a poll that
    /// names its voters, the way to everyone who voted for it, and, on a write-in the reader may
    /// take off, the way to remove it.
    fn choice_row(
        &self,
        poll: &Poll,
        choice: &Choice,
        reader: &Reader,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let index = choice.index;
        let mine = reader.votes.contains(&index);
        let at = usize::try_from(index).unwrap_or(usize::MAX);
        let result = poll.results.get(at);
        let count = result.map_or(0, |result| result.count);
        let voters = result.and_then(|result| result.voters.clone());
        let share = polls::share_percent(poll, index);
        let name = choice.name();
        let named = |user: UserId| name_in(user, reader.community, &self.sync);
        let note = choice.write_in.then(|| match choice.written_by {
            Some(writer) => tr::poll::written_in_by(named(writer)),
            None => tr::poll::written_in(),
        });
        // The tally names an answer's first few voters; the rest are counted, and listed on
        // asking.
        let voted_by = voters
            .as_ref()
            .filter(|voters| !voters.is_empty())
            .map(|voters| {
                let names = voters
                    .iter()
                    .map(|voter| named(*voter))
                    .collect::<Vec<_>>()
                    .join(", ");
                let unnamed = (count as usize).saturating_sub(voters.len());
                if unnamed > 0 {
                    tr::poll::voted_by_more(names, unnamed)
                } else {
                    tr::poll::voted_by(names)
                }
            });
        let removable = reader.may_remove(poll, choice);
        let label = if mine {
            tr::poll::unvote(&name)
        } else {
            tr::poll::vote(&name)
        };
        let open = reader.open;
        let toggle = h_flex()
            .id(("poll-choice", index as usize))
            .relative()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_2()
            .overflow_hidden()
            .rounded_md()
            .border_1()
            .border_color(if mine { tokens.accent } else { tokens.line })
            .px_3()
            .py_1p5()
            .text_sm()
            .text_color(tokens.ink)
            .when(open, |toggle| {
                toggle
                    .cursor_pointer()
                    .hover(|style| style.bg(tokens.surface_hover))
            })
            .test_support()
            .role(Role::Button)
            .aria_toggled(if mine {
                accesskit::Toggled::True
            } else {
                accesskit::Toggled::False
            })
            .aria_label(label)
            .aria_description(tr::poll::option_label(&name, count))
            .when(open, |toggle| {
                toggle.tab_index(0).on_click(
                    cx.listener(move |card, _, window, cx| card.vote(index, mine, window, cx)),
                )
            })
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .inset_s(px(0.), cx)
                    .w(relative(share as f32 / 100.))
                    .bg(if mine {
                        tokens.accent_soft
                    } else {
                        tokens.surface_sunken
                    })
                    // The share's extent at 3:1 on the card (`--color-poll-bar`), which the soft
                    // fill alone is not. It lies in the row's padding, under no text.
                    .child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .right_0()
                            .h(rems(0.1875))
                            .bg(if mine {
                                tokens.poll_bar_mine
                            } else {
                                tokens.poll_bar
                            }),
                    ),
            )
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .when(mine, |line| {
                                line.child(
                                    KitIcon::new(Icon::Check.weight(Weight::Bold)).size(px(14.)),
                                )
                            })
                            .children(choice.emoji.clone().map(|emoji| {
                                div()
                                    .flex_none()
                                    .text_base()
                                    .line_height(rems(1.))
                                    .child(emoji)
                            }))
                            .child(div().min_w_0().truncate().child(choice.label.clone())),
                    )
                    .children(note.map(|note| {
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(tokens.ink_faint)
                            .child(note)
                    }))
                    .children(voted_by.map(|voted_by| {
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(tokens.ink_muted)
                            .child(voted_by)
                    })),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .text_color(tokens.ink_muted)
                    .child(format!("{share}%")),
            )
            .a11y_disabled(!open);
        let sync = self.sync.clone();
        let community = reader.community;
        h_flex()
            .w_full()
            .gap_1()
            .child(toggle)
            // Shown on every answer of a poll that names its voters, so the rows line up.
            .when(voters.is_some(), |row| {
                let (label, poll) = (name.clone(), poll.id);
                let see = tr::poll::see_voters(&name);
                row.child(
                    Button::new(("poll-voters", index as usize))
                        .ghost()
                        .flex_none()
                        .around(Icon::Users, 16., 6.)
                        .accessibility_label(see.clone())
                        .tooltip(see)
                        .on_click(move |_, window, cx| {
                            open_voters(
                                &sync,
                                poll,
                                index,
                                label.clone(),
                                count,
                                community,
                                window,
                                cx,
                            )
                        }),
                )
            })
            // A card with any answer the reader may take off keeps that button's room on every
            // row, so the answers stay one width.
            .when(reader.removals && !removable, |row| {
                row.child(div().flex_none().size(REMOVE_BUTTON))
            })
            .when(removable, |row| {
                let remove = tr::poll::remove_write_in(&choice.label);
                let (sync, poll, option) = (self.sync.clone(), poll.id, choice.label.clone());
                row.child(
                    Button::new(("poll-remove", index as usize))
                        .ghost()
                        .flex_none()
                        .around(Icon::X, 16., 6.)
                        .accessibility_label(remove.clone())
                        .tooltip(remove)
                        .on_click(move |_, window, cx| {
                            confirm_removal(&sync, poll, index, &option, window, cx)
                        }),
                )
            })
            .into_any_element()
    }
}

/// What the reader may do with a poll, and what they did.
struct Reader {
    me: Option<UserId>,
    community: Option<CommunityId>,
    open: bool,
    moderates: bool,
    votes: Vec<u32>,
    write_ins: Vec<u32>,
    /// Whether any answer of the poll is one the reader may take off.
    removals: bool,
}

impl Reader {
    /// Write-ins are taken off by whoever wrote them, the poll's creator, and moderators, while
    /// the poll is open.
    fn may_remove(&self, poll: &Poll, choice: &Choice) -> bool {
        self.open
            && choice.write_in
            && (self.moderates
                || self.write_ins.contains(&choice.index)
                || self
                    .me
                    .is_some_and(|me| choice.written_by == Some(me) || poll.created_by == me))
    }
}

impl Render for PollCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let store = self.sync.store();
        let Some(poll) = store.poll(self.poll).cloned() else {
            if store.missing(Missing::Poll(self.poll)) {
                return div()
                    .mt_1()
                    .text_sm()
                    .text_color(tokens.ink_faint)
                    .child(tr::poll::unavailable())
                    .into_any_element();
            }
            drop(store);
            self.sync.ensure_poll(self.poll);
            return frame(cx)
                .id("poll-loading")
                .role(Role::ProgressIndicator)
                .aria_label(tr::loading())
                .aria_busy(true)
                .child(waiting::skeleton().h(px(16.)).w(relative(0.66)))
                .children((0..3).map(|_| waiting::skeleton().h(px(36.)).w_full()))
                .into_any_element();
        };
        let now = self.sync.client().server_now_ms();
        let open = polls::is_open(&poll, now);
        let me = store.my_user_id();
        let mut reader = Reader {
            me,
            community: store
                .channel(poll.channel_id)
                .and_then(|channel| channel.community),
            open,
            moderates: store
                .channel_access(poll.channel_id)
                .contains(Permissions::MANAGE_MESSAGES),
            votes: store.my_votes(self.poll).iter().copied().collect(),
            write_ins: store.my_write_ins(self.poll).iter().copied().collect(),
            removals: false,
        };
        let choices = polls::choices(&poll, |writer| store.silenced(writer));
        drop(store);
        reader.removals = choices
            .iter()
            .any(|choice| reader.may_remove(&poll, choice));
        if self.was_open.is_some_and(|was| was != open) {
            self.resized(cx);
        }
        self.was_open = Some(open);
        self.keep_time(cx);
        let may_write_in = open
            && poll.allow_write_ins
            && reader.write_ins.is_empty()
            && self
                .sync
                .client()
                .known_limits()
                .is_some_and(|limits| poll.write_ins.len() < limits.poll_write_ins as usize);
        let may_close = open && (me == Some(poll.created_by) || reader.moderates);
        let rows: Vec<AnyElement> = choices
            .iter()
            .map(|choice| self.choice_row(&poll, choice, &reader, cx))
            .collect();
        let total = polls::total_votes(&poll);
        let when = if open {
            tr::poll::closes_in(polls::remaining_text(
                poll.closes_at.timestamp_millis(),
                now,
            ))
        } else {
            tr::poll::closed()
        };
        let written = self.write_in.read(cx).value().trim().to_owned();
        frame(cx)
            .id("poll")
            .role(Role::Group)
            .aria_label(tr::poll::label(&poll.question))
            .test_support()
            .child(
                spoken::heading("poll-question", 3, poll.question.clone())
                    .font_weight(FontWeight::MEDIUM),
            )
            .child(
                v_flex()
                    .id("poll-choices")
                    .role(Role::List)
                    .gap_1p5()
                    .children(rows),
            )
            .when(may_write_in, |card| {
                card.child(
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex()
                                .gap_1p5()
                                .child(div().flex_1().min_w_0().child(
                                    Input::new(&self.write_in).aria_label(tr::poll::write_in()),
                                ))
                                .child(
                                    Button::new("poll-write-in")
                                        .outline()
                                        .flex_none()
                                        .label(if self.adding {
                                            tr::poll::write_in_adding()
                                        } else {
                                            tr::poll::write_in_submit()
                                        })
                                        .disabled(self.adding || written.is_empty())
                                        .on_click(cx.listener(|card, _, window, cx| {
                                            card.add_write_in(window, cx)
                                        })),
                                ),
                        )
                        .children(self.write_in_error.clone().map(|error| {
                            div()
                                .id("poll-write-in-failed")
                                .role(Role::Alert)
                                .text_xs()
                                .text_color(tokens.danger)
                                .child(error)
                        })),
                )
            })
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x_3()
                    .text_xs()
                    .text_color(tokens.ink_faint)
                    .child(tr::poll::votes_total(total))
                    .when(poll.multiple_choice, |line| {
                        line.child(tr::poll::multiple_tag())
                    })
                    .when(poll.anonymous, |line| line.child(tr::poll::anonymous_tag()))
                    .child(when)
                    .when(may_close, |line| {
                        line.child(
                            Button::new("poll-close")
                                .ghost()
                                .xsmall()
                                .px_1p5()
                                .label(if self.closing {
                                    tr::poll::closing()
                                } else {
                                    tr::poll::close()
                                })
                                .disabled(self.closing)
                                .tooltip(tr::poll::close_hint())
                                .on_click(
                                    cx.listener(|card, _, window, cx| card.close(window, cx)),
                                ),
                        )
                    })
                    .when(crate::copy_id::on(&self.sync), |line| {
                        line.child(div().ml_auto().child(CopyIdButton::new(
                            "poll-id",
                            poll.id.0,
                            IdThing::Poll,
                        )))
                    }),
            )
            .into_any_element()
    }
}

/// The card's box, in which both a poll and its stand-in are drawn.
fn frame(cx: &App) -> Div {
    let tokens = cx.tokens();
    v_flex()
        .mt_1()
        .w_full()
        .max_w(CARD_WIDTH)
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(tokens.line)
        .bg(tokens.surface_raised)
}

/// Cuts what `input` holds to `max` characters, the most the deployment takes.
fn keep_line_within(
    input: &Entity<InputState>,
    max: Option<usize>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(max) = max else {
        return;
    };
    let value = input.read(cx).value().to_string();
    if let Some((cut, _)) = value.char_indices().nth(max) {
        let kept = value[..cut].to_owned();
        input.update(cx, |input, cx| input.set_value(kept, window, cx));
    }
}

/// Asks before taking the write-in at `index` off `poll`, since every vote for it goes too.
fn confirm_removal(
    sync: &Sync,
    poll: PollId,
    index: u32,
    option: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let work: crate::manage::Send<()> = Rc::new(move |sync: Sync, ()| {
        async move { sync.remove_write_in(poll, index).await }.boxed_local()
    });
    let confirm = Confirm::new(
        sync,
        tr::poll::remove_write_in_hint(option).into(),
        tr::poll::remove().into(),
        Some(tr::poll::removing().into()),
        work,
    );
    crate::confirm::open(
        tr::poll::remove_write_in_heading().into(),
        confirm,
        window,
        cx,
    );
}

/// Shows everyone who voted for the answer at `index`, named `label`, earliest first. An answer
/// nobody has voted for asks the deployment nothing.
#[allow(clippy::too_many_arguments)]
fn open_voters(
    sync: &Sync,
    poll: PollId,
    index: u32,
    label: String,
    count: u32,
    community: Option<CommunityId>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = tr::poll::voters_heading(&label);
    let dialog = cx.new(|cx| {
        let mut dialog = VotersDialog {
            sync: sync.clone(),
            poll,
            index,
            label,
            community,
            voters: Vec::new(),
            next: None,
            read: count == 0,
            loading: None,
            error: None,
        };
        if count > 0 {
            dialog.read_more(cx);
        }
        dialog
    });
    dialogs::open(window, cx, Enter::Nothing, move |modal, _, _| {
        modal.title(title.clone()).w(px(440.)).child(dialog.clone())
    });
}

/// Who voted for one answer, as read so far.
struct VotersDialog {
    sync: Sync,
    poll: PollId,
    index: u32,
    label: String,
    community: Option<CommunityId>,
    voters: Vec<UserId>,
    /// The cursor of the next page; `None` once the last is read.
    next: Option<String>,
    read: bool,
    loading: Option<Task<()>>,
    error: Option<String>,
}

impl VotersDialog {
    fn read_more(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_some() || (self.read && self.next.is_none()) {
            return;
        }
        self.error = None;
        let (sync, poll, index, cursor) =
            (self.sync.clone(), self.poll, self.index, self.next.clone());
        self.loading = Some(cx.spawn(async move |dialog, cx| {
            let page = sync.load_voters(poll, index, cursor).await;
            let _ = dialog.update(cx, |dialog, cx| {
                dialog.loading = None;
                match page {
                    Ok(page) => {
                        dialog.read = true;
                        for user in page.data {
                            if !dialog.voters.contains(&user.id) {
                                dialog.voters.push(user.id);
                            }
                        }
                        dialog.next = page.next_cursor;
                    }
                    Err(error) => {
                        dialog.error = Some(failure_text(&error, dialog.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for VotersDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let loading = self.loading.is_some();
        let rows: Vec<AnyElement> = self
            .voters
            .iter()
            .enumerate()
            .map(|(at, voter)| {
                let name = name_in(*voter, self.community, &self.sync);
                let icon = self.sync.store().user(*voter).and_then(|user| user.icon);
                h_flex()
                    .id(("poll-voter", at))
                    .role(Role::ListItem)
                    .aria_label(name.clone())
                    .test_support()
                    .gap_2()
                    .px_1()
                    .py_1()
                    .text_sm()
                    .child(avatar(&name, icon, AvatarSize::Sm, &self.sync, cx))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .into_any_element()
            })
            .collect();
        let nobody = !loading && self.error.is_none() && self.read && self.voters.is_empty();
        v_flex()
            .id("poll-voters-list")
            .max_h(px(384.))
            .overflow_y_scroll()
            .gap_1()
            .child(
                v_flex()
                    .id("poll-voters")
                    .role(Role::List)
                    .aria_label(tr::poll::voters_heading(&self.label))
                    .children(rows),
            )
            .when(nobody, |list| {
                list.child(
                    div()
                        .px_1()
                        .text_sm()
                        .text_color(tokens.ink_muted)
                        .child(tr::poll::no_votes_for(&self.label)),
                )
            })
            .when(loading, |list| {
                let count = if self.voters.is_empty() { 5 } else { 2 };
                list.children((0..count).map(|_| waiting::skeleton().h(px(24.)).w_full()))
            })
            .children(self.error.clone().map(|error| {
                div()
                    .id("poll-voters-failed")
                    .role(Role::Alert)
                    .px_1()
                    .text_sm()
                    .text_color(tokens.danger)
                    .child(error)
            }))
            .when(!loading && self.next.is_some(), |list| {
                list.child(
                    Button::new("poll-voters-more")
                        .outline()
                        .label(tr::show_more())
                        .on_click(cx.listener(|dialog, _, _, cx| dialog.read_more(cx))),
                )
            })
    }
}
