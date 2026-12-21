//! What of the caller's the deployment holds, above the box (`HeldMessages`): a message while a
//! preview of one of its files is made, or, the channel being busy, a message, edit, poll,
//! command, or echo waiting its turn for the channel's mana. Each waits, said so (one waiting
//! for mana may be cancelled), until it is posted, when it appears in the list, or dropped, when
//! it says why and offers to send it again where it can be, or let it go. A message sent while
//! its files were still uploading waits at the foot of the list instead, and is shown here only
//! once dropped.

use super::Composer;
use super::scheduled::line_of;
use crate::failure::failure_text;
use crate::heard::{joined, on_one_line};
use crate::icons::Icon;
use aspen_client_core::i18n::tr;
use aspen_client_core::store::{HeldEntry, HeldPlace, RecordStore, held_in_place};
use aspen_client_core::sync::can_send_held_again;
use aspen_wire::held::{HeldKind, HeldWaiting};
use aspen_wire::{CommunityId, HeldMessageId};
use gpui_kit::component::button::Button;
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Icon as Glyph, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;
use std::time::Duration;

/// One turn of the waiting spinner.
const SPIN: Duration = Duration::from_millis(1000);

/// A row's request in flight, and why its last one failed.
#[derive(Default)]
struct Row {
    pending: bool,
    error: Option<String>,
}

/// What the rows remember between draws.
#[derive(Default)]
pub struct Rows(HashMap<HeldMessageId, Row>);

impl Rows {
    /// Forgets the rows of held messages gone from `place`.
    pub fn retain(&mut self, store: &RecordStore, place: HeldPlace) {
        let held = store.held_messages(place);
        self.0
            .retain(|id, _| held.iter().any(|entry| entry.message.id == *id));
    }
}

/// The element id of a row's part `what`.
fn key(what: &str, id: HeldMessageId) -> ElementId {
    ElementId::Name(format!("{what}-{}", id.0).into())
}

/// What a row says of what is held: its kind unless a message, its text as a scheduled row
/// writes it (spoilers hidden, tags and `community`'s emoji named), and how many files it
/// carries.
fn shown(entry: &HeldEntry, store: &RecordStore, community: Option<CommunityId>) -> String {
    let message = &entry.message;
    let kind = match message.kind {
        // A kind this build cannot name is shown by its text alone.
        HeldKind::Message | HeldKind::Unrecognized => None,
        HeldKind::Command => Some(tr::held::kind::command()),
        HeldKind::Edit => Some(tr::held::kind::edit()),
        HeldKind::Poll => Some(tr::held::kind::poll()),
        HeldKind::Echo => Some(tr::held::kind::echo()),
    };
    let content =
        (!message.content.is_empty()).then(|| line_of(&message.content, store, community));
    let files =
        (!message.attachments.is_empty()).then(|| tr::held::files(message.attachments.len()));
    [kind, content, files]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

impl Composer {
    pub(super) fn held_rows(
        &self,
        store: &RecordStore,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let entries: Vec<&HeldEntry> = store
            .held_messages(self.held_place())
            .into_iter()
            .filter(|entry| entry.failure.is_some() || !held_in_place(&entry.message))
            .collect();
        if entries.is_empty() {
            return None;
        }
        // Each rises into place as it appears (`HeldMessages`' `motion-rise`).
        let rows: Vec<AnyElement> = entries
            .into_iter()
            .map(|entry| {
                crate::motion::appear(
                    key("held-appearing", entry.message.id),
                    crate::motion::Appear::Rise,
                    self.held_row(entry, store, cx),
                    cx,
                )
                .into_any_element()
            })
            .collect();
        Some(
            v_flex()
                .id("held-messages")
                .role(Role::List)
                .aria_label(tr::held::label())
                .gap_1()
                .children(rows)
                .test_support()
                .into_any_element(),
        )
    }

    fn held_row(
        &self,
        entry: &HeldEntry,
        store: &RecordStore,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let id = entry.message.id;
        let row = self.held.0.get(&id);
        let pending = row.is_some_and(|row| row.pending);
        let error = row.and_then(|row| row.error.clone());
        let words = shown(entry, store, self.community(store));
        let status = match &entry.failure {
            None if entry.message.waiting == HeldWaiting::Mana => tr::held::waiting_for_channel(),
            None => tr::held::waiting(),
            Some(failure) => tr::held::failed(error.as_deref().unwrap_or(failure)),
        };
        let base = h_flex()
            .id(key("held", id))
            .role(Role::ListItem)
            // Named by what it says and what holds it, for its buttons to be told from another's.
            .aria_label(joined([on_one_line(&words), status.clone()]))
            .flex_wrap()
            .items_center()
            .gap_x_3()
            .gap_y_1()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .text_sm();
        let text = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(theme.muted_foreground)
            .child(words);
        match &entry.failure {
            None => {
                let for_mana = entry.message.waiting == HeldWaiting::Mana;
                base.child(
                    Glyph::new(Icon::CircleNotch)
                        .small()
                        .text_color(theme.muted_foreground)
                        .with_animation(
                            key("held-waiting", id),
                            Animation::new(SPIN).repeat(),
                            |icon, turn| icon.transform(Transformation::rotate(percentage(turn))),
                        ),
                )
                .child(text)
                .child(
                    div()
                        .id(key("held-status", id))
                        .role(Role::Status)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(status),
                )
                .when(for_mana, |row| {
                    row.child(
                        Button::new(key("held-cancel", id))
                            .outline()
                            .xsmall()
                            .label(tr::held::cancel())
                            .disabled(pending)
                            .on_click(
                                cx.listener(move |composer, _, _, cx| composer.cancel_held(id, cx)),
                            ),
                    )
                })
                .children(error.map(|error| {
                    div()
                        .id(key("held-failed", id))
                        .role(Role::Alert)
                        .w_full()
                        .text_xs()
                        .text_color(theme.danger)
                        .child(error)
                }))
                .into_any_element()
            }
            Some(_) => base
                .child(
                    Glyph::new(Icon::WarningCircle)
                        .small()
                        .text_color(theme.danger),
                )
                .child(text)
                .child(
                    div()
                        .id(key("held-failed", id))
                        .role(Role::Alert)
                        .w_full()
                        .text_xs()
                        .text_color(theme.danger)
                        .child(status),
                )
                .when(can_send_held_again(entry), |row| {
                    row.child(
                        Button::new(key("held-again", id))
                            .outline()
                            .xsmall()
                            .label(tr::held::send_again())
                            .disabled(pending)
                            .on_click(cx.listener(move |composer, _, _, cx| {
                                composer.send_held_again(id, cx)
                            })),
                    )
                })
                .child(
                    Button::new(key("held-discard", id))
                        .outline()
                        .xsmall()
                        .label(tr::held::discard())
                        .disabled(pending)
                        .on_click(
                            cx.listener(move |composer, _, _, _| composer.sync.discard_held(id)),
                        ),
                )
                .into_any_element(),
        }
    }

    fn cancel_held(&mut self, id: HeldMessageId, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        self.held_request(id, cx, async move { sync.cancel_held(id).await });
    }

    fn send_held_again(&mut self, id: HeldMessageId, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        self.held_request(
            id,
            cx,
            async move { sync.send_held_again(id).await.map(|_| ()) },
        );
    }

    /// Runs a row's request, its buttons waiting until it answers, and says why it failed.
    fn held_request(
        &mut self,
        id: HeldMessageId,
        cx: &mut Context<Self>,
        request: impl std::future::Future<Output = Result<(), aspen_client_core::net::Error>> + 'static,
    ) {
        let row = self.held.0.entry(id).or_default();
        if row.pending {
            return;
        }
        row.pending = true;
        row.error = None;
        cx.notify();
        cx.spawn(async move |composer, cx| {
            let result = request.await;
            let _ = composer.update(cx, |composer, cx| {
                let base_url = composer.sync.client().base_url().to_owned();
                let row = composer.held.0.entry(id).or_default();
                row.pending = false;
                row.error = result.err().map(|error| failure_text(&error, &base_url));
                cx.notify();
            });
        })
        .detach();
    }
}
