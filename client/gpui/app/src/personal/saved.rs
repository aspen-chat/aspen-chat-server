//! Saved messages (`SavedScreen.tsx`): every message the reader saved on every deployment they
//! use, newest save first, `SAVED_PAGE` at a time with Show more, each with a way to go to it and
//! to remove it. The saves are held whole from the start (`RecordStore::saves`); their messages
//! are read a page at a time per deployment, by its cursor, as far as its saves among those
//! shown. A message the reader may no longer read leaves the list. Another deployment's are
//! drawn through it, placed "on {domain}", and go there.

use super::Personal;
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::layout::accent_words;
use crate::listed::{self, Listed, RowAction, RowStops};
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::SavedMessage;
use aspen_client_core::i18n::tr;
use aspen_client_core::place::channel_place;
use aspen_client_core::sync::SAVED_PAGE;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;
use std::rc::Rc;

/// How far the saved messages are shown, and how far each deployment's are read.
pub(super) struct SavedState {
    /// How many saves, newest first, are shown.
    shown: usize,
    /// Each deployment's read, by domain (`None` for the home).
    reads: HashMap<Option<String>, SavedRead>,
    /// The keyboard's way through the list, made as it is first drawn.
    stops: Option<Entity<RowStops>>,
}

impl Default for SavedState {
    fn default() -> SavedState {
        SavedState {
            shown: SAVED_PAGE as usize,
            reads: HashMap::new(),
            stops: None,
        }
    }
}

/// How far one deployment's saved messages have been read.
#[derive(Default)]
struct SavedRead {
    /// How many of its saves, newest first, have had their messages read.
    count: usize,
    /// The cursor the last page gave for the one after it.
    cursor: Option<String>,
    /// Whether the last page said it was the last, or failed.
    exhausted: bool,
    problem: Option<String>,
    reading: Option<Task<()>>,
}

impl Personal {
    /// Every deployment's saves, newest save first, each with its deployment's domain. Save ids
    /// are UUIDv7s, ordered by time, so ids from different deployments compare.
    fn saves(&self) -> Vec<(Option<String>, SavedMessage)> {
        let mut saves: Vec<(Option<String>, SavedMessage)> = self
            .scopes()
            .into_iter()
            .flat_map(|scope| {
                let domain = scope.domain.map(str::to_owned);
                scope
                    .sync
                    .store()
                    .saves()
                    .into_iter()
                    .map(move |save| (domain.clone(), save))
            })
            .collect();
        saves.sort_by_key(|(_, save)| std::cmp::Reverse(save.id));
        saves
    }

    /// Reads the next page of each deployment's saved messages while fewer of its saves have had
    /// their messages read than are shown.
    pub(super) fn follow_saved(&mut self, cx: &mut Context<Self>) {
        let mut needed: HashMap<Option<String>, usize> = HashMap::new();
        for (domain, _) in self.saves().into_iter().take(self.saved.shown) {
            *needed.entry(domain).or_default() += 1;
        }
        for (domain, count) in needed {
            let Some(sync) = self
                .scope(domain.as_deref())
                .map(|scope| scope.sync.clone())
            else {
                continue;
            };
            let read = self.saved.reads.entry(domain.clone()).or_default();
            if count <= read.count || read.exhausted || read.reading.is_some() {
                continue;
            }
            let cursor = read.cursor.clone();
            read.reading = Some(cx.spawn(async move |personal, cx| {
                let page = sync.load_saved_messages(cursor).await;
                let _ = personal.update(cx, |personal, cx| {
                    let read = personal.saved.reads.entry(domain).or_default();
                    read.reading = None;
                    match page {
                        Ok(page) => {
                            read.count += page.messages.len();
                            read.exhausted = page.next_cursor.is_none();
                            read.cursor = page.next_cursor;
                            read.problem = None;
                        }
                        Err(error) => {
                            read.exhausted = true;
                            read.problem = Some(failure_text(&error, sync.client().base_url()));
                        }
                    }
                    personal.follow_saved(cx);
                    cx.notify();
                });
            }));
        }
    }

    pub(super) fn saved_page(
        &mut self,
        column: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let stops = self
            .saved
            .stops
            .get_or_insert_with(|| cx.new(|cx| RowStops::new(window, cx)))
            .clone();
        let saves = self.saves();
        let mut failed: Vec<(Option<String>, String)> = self
            .saved
            .reads
            .iter()
            .filter_map(|(domain, read)| Some((domain.clone(), read.problem.clone()?)))
            .collect();
        failed.sort();
        let problems = failed.into_iter().map(|(domain, problem)| {
            div()
                .id(SharedString::from(format!(
                    "saved-failed-{}",
                    domain.as_deref().unwrap_or("home")
                )))
                .role(Role::Alert)
                .px_2()
                .text_sm()
                .text_color(tokens.danger)
                .child(tr::saved::failed_on(
                    domain.unwrap_or_else(tr::activity::this_server),
                    problem,
                ))
        });
        if saves.is_empty() {
            stops.update(cx, |stops, cx| stops.drew(Vec::new(), window, cx));
            return v_flex()
                .gap_3()
                .children(problems)
                .child(
                    div()
                        .id("saved-none")
                        .test_support()
                        .track_focus(stops.read(cx).nothing())
                        .aria_label(tr::saved::none())
                        .px_2()
                        .text_sm()
                        .text_color(tokens.ink_muted)
                        .child(tr::saved::none()),
                )
                .into_any_element();
        }
        let shown = self.saved.shown;
        let more = saves.len() > shown;
        // Where each save stands among its deployment's, which says whether its page was read.
        let mut placed: HashMap<Option<String>, usize> = HashMap::new();
        let mut drawn = Vec::new();
        let rows: Vec<AnyElement> = saves
            .iter()
            .take(shown)
            .filter_map(|(domain, save)| {
                let scope = self.scope(domain.as_deref())?;
                let at = placed.entry(domain.clone()).or_default();
                let read = self.saved.reads.get(domain);
                let paged = read.is_some_and(|read| *at < read.count || read.exhausted);
                *at += 1;
                let store = scope.sync.store();
                // Its message comes with its page, or on its own once the page did not bring it.
                let message = match store.message(save.message) {
                    Some(message) => Some(message),
                    None if !paged => None,
                    None => scope.on_demand.held(&store, save.message, cx).ok()?,
                };
                let place = message
                    .map(|message| channel_place(&store, message.channel_id, domain.as_deref()));
                let (sync, id) = (scope.sync.clone(), save.message);
                let key =
                    SharedString::from(format!("{}-{}", domain.as_deref().unwrap_or("home"), id.0));
                let focus = stops.update(cx, |stops, cx| stops.focus_of(&key, cx));
                drawn.push(key.clone());
                let remove = RowAction {
                    id: format!("unsave-{key}").into(),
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
                        go: message.zip(place.as_ref()).map(|(message, place)| {
                            place.destination_of(message).at(domain.as_deref())
                        }),
                        place: place.map(|place| place.line),
                        on_go: None,
                        actions: vec![remove],
                        unread: false,
                        column,
                        focus: Some(focus),
                    },
                    scope.bodies,
                    scope.sync,
                    &self.io,
                    &self.navigate,
                    cx,
                ))
            })
            .collect();
        stops.update(cx, |stops, cx| stops.drew(drawn, window, cx));
        let reading =
            self.saved.reads.values().any(|read| read.reading.is_some()) && rows.is_empty();
        v_flex()
            .gap_3()
            .children(problems)
            .when(reading, |page| {
                page.child(
                    waiting::waiting("saved-loading", tr::saved::loading())
                        .gap_1()
                        .children((0..3).map(crate::listed::row_skeleton)),
                )
            })
            .child(
                RowStops::moves(&stops, v_flex())
                    .id("saved-list")
                    .test_support()
                    .role(Role::List)
                    .aria_label(tr::saved::heading())
                    // Said as focus comes into the list, not from row to row.
                    .aria_description(tr::heard::moving())
                    .gap_1()
                    .children(rows),
            )
            .when(more, |page| {
                page.child(
                    div().flex().justify_center().child(
                        Button::new("saved-more")
                            .custom(accent_words(cx))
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
