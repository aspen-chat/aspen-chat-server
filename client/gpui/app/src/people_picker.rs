//! A dialog for choosing people the caller shares a community with (`PeoplePicker.tsx`): whom to
//! start a DM with, whom to add to a group, or whom to offer a bot to. Those excluded (a group's
//! people, say) are left out, and at most `max` may be chosen. Confirming runs `confirm` with the
//! choice; the dialog closes once that succeeds and says why otherwise.

use crate::dialogs::{self, Enter};
use crate::failure::failure_text;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::{handle_of, shown_name};
use aspen_client_core::net::Error;
use aspen_client_core::sync::Sync;
use aspen_wire::UserId;
use futures::future::LocalBoxFuture;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, WindowExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// What confirming does with the people chosen.
pub type Confirm =
    Rc<dyn Fn(Vec<UserId>, &mut Window, &mut App) -> LocalBoxFuture<'static, Result<(), Error>>>;

/// What the dialog says and allows.
pub struct Choosing {
    pub heading: String,
    /// A note under the heading, above the people (`PeoplePicker.tsx`'s `above`).
    pub above: Option<String>,
    pub confirm_label: String,
    pub pending_label: String,
    pub exclude: Vec<UserId>,
    /// How many may be chosen; none until the deployment has said how many a group holds.
    pub max: usize,
    pub confirm: Confirm,
}

/// Opens the dialog over the window.
pub fn open(choosing: Choosing, sync: &Sync, window: &mut Window, cx: &mut App) {
    let heading = choosing.heading.clone();
    let picker = cx.new(|cx| PeoplePicker::new(choosing, sync.clone(), window, cx));
    dialogs::open(window, cx, Enter::Nothing, move |dialog, _, _| {
        dialog.title(heading.clone()).child(picker.clone())
    });
}

struct PeoplePicker {
    choosing: Choosing,
    sync: Sync,
    search: Entity<InputState>,
    chosen: Vec<UserId>,
    pending: bool,
    error: Option<String>,
    _search: Subscription,
}

impl PeoplePicker {
    fn new(choosing: Choosing, sync: Sync, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr::dms::search()));
        search.update(cx, |search, cx| search.focus(window, cx));
        let events = cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify());
        PeoplePicker {
            choosing,
            sync,
            search,
            chosen: Vec::new(),
            pending: false,
            error: None,
            _search: events,
        }
    }

    /// Everyone offered that the search matches, by name, then by id where two share one.
    fn offered(&self, cx: &App) -> Vec<(UserId, String, String)> {
        let needle = self.search.read(cx).value().trim().to_lowercase();
        let store = self.sync.store();
        let mut offered: Vec<(UserId, String, String)> = store
            .people()
            .into_iter()
            .filter(|id| !self.choosing.exclude.contains(id))
            .filter_map(|id| store.user(id))
            .filter(|user| !user.system)
            .map(|user| (user.id, shown_name(user).to_owned(), handle_of(user)))
            .filter(|(_, name, handle)| {
                needle.is_empty()
                    || name.to_lowercase().contains(&needle)
                    || handle.to_lowercase().contains(&needle)
            })
            .collect();
        offered.sort_by(|a, b| {
            a.1.to_lowercase()
                .cmp(&b.1.to_lowercase())
                .then(a.0.cmp(&b.0))
        });
        offered
    }

    fn toggle(&mut self, user: UserId, cx: &mut Context<Self>) {
        if let Some(at) = self.chosen.iter().position(|chosen| *chosen == user) {
            self.chosen.remove(at);
        } else if self.chosen.len() < self.choosing.max {
            self.chosen.push(user);
        }
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending || self.chosen.is_empty() {
            return;
        }
        self.pending = true;
        self.error = None;
        let done = (self.choosing.confirm)(self.chosen.clone(), window, cx);
        cx.spawn_in(window, async move |picker, cx| {
            let done = done.await;
            let _ = picker.update_in(cx, |picker, window, cx| {
                picker.pending = false;
                match done {
                    Ok(()) => window.close_dialog(cx),
                    Err(error) => {
                        picker.error = Some(failure_text(&error, picker.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for PeoplePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let offered = self.offered(cx);
        let full = self.chosen.len() >= self.choosing.max;
        let rows: Vec<AnyElement> = offered
            .into_iter()
            .map(|(id, name, handle)| {
                let chosen = self.chosen.contains(&id);
                Checkbox::new(SharedString::from(format!("person-{id}")))
                    .checked(chosen)
                    .disabled(full && !chosen)
                    .label(format!("{name} ({handle})"))
                    .on_click(cx.listener(move |picker, _: &bool, _, cx| picker.toggle(id, cx)))
                    .into_any_element()
            })
            .collect();
        let none = rows.is_empty();
        v_flex()
            .gap_3()
            .children(self.choosing.above.clone().map(|above| {
                crate::spoken::said("people-above", above)
                    .text_sm()
                    .text_color(tokens.ink_muted)
                    .test_support()
            }))
            .child(Input::new(&self.search).aria_label(tr::dms::search()))
            .child(
                v_flex()
                    .id("people")
                    .role(Role::Group)
                    .aria_label(tr::dms::people())
                    .gap_2()
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .children(rows)
                    .when(none, |list| {
                        list.child(
                            div()
                                .text_sm()
                                .text_color(tokens.ink_muted)
                                .child(tr::dms::no_people()),
                        )
                    }),
            )
            .when(full && self.choosing.max > 0, |body| {
                body.child(
                    div()
                        .text_sm()
                        .text_color(tokens.ink_muted)
                        .child(tr::dms::too_many(self.choosing.max as u64 + 1)),
                )
            })
            .children(self.error.clone().map(|error| {
                div()
                    .id("people-failed")
                    .role(Role::Alert)
                    .text_sm()
                    .text_color(tokens.danger)
                    .child(error)
            }))
            .child(
                div().child(
                    Button::new("people-confirm")
                        .primary()
                        .label(if self.pending {
                            self.choosing.pending_label.clone()
                        } else {
                            self.choosing.confirm_label.clone()
                        })
                        .disabled(self.pending || self.chosen.is_empty())
                        .on_click(cx.listener(|picker, _, window, cx| picker.confirm(window, cx))),
                ),
            )
    }
}
