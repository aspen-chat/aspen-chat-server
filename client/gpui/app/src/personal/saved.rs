//! Saved messages (`SavedScreen.tsx`): every message the reader saved, newest save first,
//! `SAVED_PAGE` at a time with Show more, each with a way to go to it and to remove it. The saves
//! are held whole from the start (`RecordStore::saves`); their messages are read a page at a
//! time, by the deployment's cursor, as far as the saves shown. A message the reader may no
//! longer read leaves the list.

use super::Personal;
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::listed::{self, Listed, RowAction};
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::place::channel_place;
use aspen_client_core::sync::SAVED_PAGE;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::{Sizable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// How far the deployment's saved messages have been read.
pub(super) struct SavedState {
    /// How many saves, newest first, are shown.
    shown: usize,
    /// How many of its saves, newest first, have had their messages read.
    count: usize,
    /// The cursor the last page gave for the one after it.
    cursor: Option<String>,
    /// Whether the last page said it was the last, or failed.
    exhausted: bool,
    problem: Option<String>,
    reading: Option<Task<()>>,
}

impl Default for SavedState {
    fn default() -> SavedState {
        SavedState {
            shown: SAVED_PAGE as usize,
            count: 0,
            cursor: None,
            exhausted: false,
            problem: None,
            reading: None,
        }
    }
}

impl Personal {
    /// Reads the next page of saved messages while fewer have been read than are shown.
    pub(super) fn follow_saved(&mut self, cx: &mut Context<Self>) {
        let saves = self.sync.store().saves().len();
        let state = &self.saved;
        if saves.min(state.shown) <= state.count || state.exhausted || state.reading.is_some() {
            return;
        }
        let (sync, cursor) = (self.sync.clone(), state.cursor.clone());
        self.saved.reading = Some(cx.spawn(async move |personal, cx| {
            let read = sync.load_saved_messages(cursor).await;
            let _ = personal.update(cx, |personal, cx| {
                let state = &mut personal.saved;
                state.reading = None;
                match read {
                    Ok(page) => {
                        state.count += page.messages.len();
                        state.exhausted = page.next_cursor.is_none();
                        state.cursor = page.next_cursor;
                        state.problem = None;
                    }
                    Err(error) => {
                        state.exhausted = true;
                        state.problem =
                            Some(failure_text(&error, personal.sync.client().base_url()));
                    }
                }
                personal.follow_saved(cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn saved_page(&mut self, column: f32, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let saves = self.sync.store().saves();
        let state = &self.saved;
        let problem = state.problem.clone().map(|problem| {
            div()
                .id("saved-failed")
                .role(Role::Alert)
                .px_2()
                .text_sm()
                .text_color(tokens.danger)
                .child(tr::saved::failed_on(tr::activity::this_server(), problem))
        });
        if saves.is_empty() {
            return v_flex()
                .gap_3()
                .children(problem)
                .child(
                    div()
                        .id("saved-none")
                        .test_support()
                        .aria_label(tr::saved::none())
                        .px_2()
                        .text_sm()
                        .text_color(tokens.ink_muted)
                        .child(tr::saved::none()),
                )
                .into_any_element();
        }
        let more = saves.len() > state.shown;
        let rows: Vec<AnyElement> = {
            let store = self.sync.store();
            saves
                .iter()
                .take(state.shown)
                .enumerate()
                .filter_map(|(at, save)| {
                    // Its message comes with its page, or on its own once the page did not
                    // bring it.
                    let paged = at < state.count || state.exhausted;
                    let message = match store.message(save.message) {
                        Some(message) => Some(message),
                        None if !paged => None,
                        None => self.on_demand.held(&store, save.message, cx).ok()?,
                    };
                    let place =
                        message.map(|message| channel_place(&store, message.channel_id, None));
                    let (sync, id) = (self.sync.clone(), save.message);
                    let remove = RowAction {
                        id: format!("unsave-{}", id.0).into(),
                        label: tr::saved::remove().into(),
                        icon: Icon::X,
                        run: Rc::new(move |window, cx| {
                            crate::message_actions::set_saved(&sync, id, false, window, cx)
                        }),
                    };
                    Some(listed::row(
                        Listed {
                            id,
                            message,
                            community: place.as_ref().and_then(|place| place.community),
                            go: message
                                .zip(place.as_ref())
                                .map(|(message, place)| place.destination_of(message)),
                            place: place.map(|place| place.line),
                            on_go: None,
                            actions: vec![remove],
                            unread: false,
                            column,
                        },
                        &self.bodies,
                        &self.sync,
                        &self.io,
                        &self.navigate,
                        cx,
                    ))
                })
                .collect()
        };
        let reading = state.reading.is_some() && rows.is_empty();
        v_flex()
            .gap_3()
            .children(problem)
            .when(reading, |page| {
                page.child(Skeleton::new().h(px(48.)).w_full())
            })
            .child(
                v_flex()
                    .id("saved-list")
                    .test_support()
                    .role(Role::List)
                    .aria_label(tr::saved::heading())
                    .gap_1()
                    .children(rows),
            )
            .when(more, |page| {
                page.child(
                    div().flex().justify_center().child(
                        Button::new("saved-more")
                            .ghost()
                            .small()
                            .label(tr::saved::more())
                            .on_click(cx.listener(|personal, _, _, cx| {
                                personal.saved.shown += SAVED_PAGE as usize;
                                personal.follow_saved(cx);
                                cx.notify();
                            })),
                    ),
                )
            })
            .into_any_element()
    }
}
