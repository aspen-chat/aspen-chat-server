//! Emoji in the message box (`useEmojiCompletion`): a colon and two or more characters of a
//! name offer the community's own emoji and every unicode emoji that answers to it, by their
//! names in the reader's language (`core::composer::emoji`), in the box's one suggestion list
//! (`completions`). A unicode pick writes its glyph; a custom pick writes `:name:`, remembered as
//! that emoji (`PickedText`), so it is sent as the emoji picked whatever shares its name. What
//! the emoji keyboard picks goes in where the caret is, written the same way ([`insert_emoji`]).
//!
//! [`insert_emoji`]: Composer::insert_emoji

use super::Composer;
use super::completions::Row;
use crate::custom_emoji::Glyph;
use aspen_client_core::composer::emoji::{
    EmojiSuggestion, MAX_SUGGESTIONS, asks, emoji_suggestions, keyboard_pick,
};
use aspen_client_core::composer::picks::splice;
use aspen_client_core::emoji::data;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::store::RecordStore;
use aspen_client_markup::custom_emoji::query_at;
use aspen_client_markup::mentions::Query;
use aspen_wire::message_enum::CustomEmoji;
use gpui_kit::*;

/// What the box remembers of emoji completion between edits.
#[derive(Default)]
pub struct EmojiCompleting {
    /// The chosen suggestion, by its place in the list.
    pub(super) active: usize,
    /// Where the `:` word the list was dismissed at begins; it stays closed there.
    pub(super) dismissed_at: Option<usize>,
}

impl EmojiCompleting {
    /// Forgets where the list was dismissed, once the box holds other text.
    pub fn reset(&mut self) {
        self.active = 0;
        self.dismissed_at = None;
    }
}

/// The emoji offered at the caret.
pub struct EmojiCompletions {
    pub query: Query,
    pub shown: Vec<EmojiSuggestion>,
    pub current: usize,
}

impl Composer {
    /// The community's own emoji, which the box offers and looks up a `:name:` typed by hand
    /// among; none in a DM.
    pub(super) fn custom_emoji<'a>(&self, store: &'a RecordStore) -> Vec<&'a CustomEmoji> {
        self.community(store)
            .map(|community| store.custom_emoji(community))
            .unwrap_or_default()
    }

    /// What the `:` word at the caret may be, unless the list was dismissed there, the word is
    /// too short, or nothing fits. The names are unpacked in the reader's language the first
    /// time they are asked for.
    pub(super) fn emoji_completions(&self, store: &RecordStore) -> Option<EmojiCompletions> {
        let query = query_at(&self.written.text, self.caret)?;
        if !asks(&query.query) || self.emoji_completing.dismissed_at == Some(query.start) {
            return None;
        }
        let names = data::names(i18n::shown().emoji);
        let shown = emoji_suggestions(&query.query, &self.custom_emoji(store), Some(names));
        if shown.is_empty() {
            return None;
        }
        let current = self.emoji_completing.active.min(shown.len() - 1);
        Some(EmojiCompletions {
            query,
            shown,
            current,
        })
    }

    /// Writes `suggestion` over the `:` word and a space after it, a custom emoji remembered as
    /// what it is, with the caret after the space.
    pub(super) fn pick_emoji(
        &mut self,
        query: Query,
        suggestion: EmojiSuggestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (start, end) = (query.start, self.caret);
        let text = suggestion.text();
        self.written = splice(&self.written, start, end, &text, suggestion.target(), " ");
        self.caret = start + text.len() + 1;
        self.emoji_completing.active = 0;
        let written = format!("{text} ");
        self.input.update(cx, |input, cx| {
            input.set_selected_range(start..end, cx);
            input.replace(written, window, cx);
        });
        self.focus(window, cx);
        cx.notify();
    }

    /// Puts `emoji`, as the keyboard names it (a glyph, or a custom emoji's reference), into
    /// the box where its caret is, in place of whatever is selected, and leaves the caret after
    /// it: a custom emoji as `:name:`, a pick of it.
    pub fn insert_emoji(&mut self, emoji: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (shown, target) = {
            let store = self.sync.store();
            keyboard_pick(emoji, &self.custom_emoji(&store))
        };
        let selected = self.input.read(cx).selected_range();
        let (start, end) = (selected.start, selected.end);
        self.written = splice(&self.written, start, end, &shown, target, "");
        self.caret = start + shown.len();
        let caret = self.caret;
        self.input.update(cx, |input, cx| {
            input.set_selected_range(start..end, cx);
            input.replace(shown, window, cx);
            input.set_selected_range(caret..caret, cx);
        });
        self.after_edit(cx);
    }

    /// The rows of the list for `completions`: each custom emoji's picture, or the glyph.
    pub(super) fn emoji_rows(
        &self,
        completions: &EmojiCompletions,
        cx: &mut Context<Self>,
    ) -> Vec<Row> {
        let store = self.sync.store();
        let community = self.community(&store);
        let loopback = self.sync.client().loopback_plain_text();
        completions
            .shown
            .iter()
            .take(MAX_SUGGESTIONS)
            .map(|suggestion| {
                let (leading, detail) = match suggestion {
                    EmojiSuggestion::Custom { id, .. } => (
                        div()
                            .flex_none()
                            .size_6()
                            .child(
                                Glyph::of(*id, community, &store, &self.sync, loopback).draw(cx),
                            )
                            .into_any_element(),
                        Some(tr::emoji::custom_detail()),
                    ),
                    EmojiSuggestion::Unicode { glyph, .. } => (
                        div()
                            .flex_none()
                            .w_6()
                            .text_xl()
                            .line_height(rems(1.5))
                            .child(*glyph)
                            .into_any_element(),
                        None,
                    ),
                };
                let (query, chosen) = (completions.query.clone(), suggestion.clone());
                Row {
                    label: suggestion.label(),
                    detail,
                    leading,
                    pick: Box::new(move |composer, window, cx| {
                        composer.pick_emoji(query.clone(), chosen.clone(), window, cx)
                    }),
                }
            })
            .collect()
    }
}
