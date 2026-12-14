//! The reaction chips under a message (`ReactionChips` in the TypeScript client's
//! `Reactions.tsx`): most popular first, at most `VISIBLE_REACTIONS`, then a chip counting the
//! rest. A chip shows the emoji and how many reacted with it, names who in its tooltip, and adds
//! or takes back the reader's own reaction when pressed. A custom emoji shows its picture.

use crate::custom_emoji::{Glyph, TEXT_BOX};
use aspen_client_core::emoji::custom_id_of;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::store::{EmojiReactions, RecordStore};
use aspen_client_core::sync::Sync;
use aspen_wire::{CommunityId, MessageId};
use gpui_kit::component::button::Button;
use gpui_kit::component::{Disableable as _, Selectable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// How many emoji show as chips under a message; the rest are counted in a "+N" chip.
const VISIBLE_REACTIONS: usize = 20;

/// What the chips of one message read and act through.
pub struct Chips<'a> {
    pub message: MessageId,
    pub store: &'a RecordStore,
    /// The community whose nicknames and emoji the reactions are named by; `None` in a DM.
    pub community: Option<CommunityId>,
    /// Whether the reader may add reactions here; without it they may only take theirs back.
    pub can_react: bool,
    pub sync: &'a Sync,
    /// Whether the deployment's files may be read over plain HTTP (`media_url`).
    pub loopback: bool,
}

impl Chips<'_> {
    /// The chips of the message's reactions; `None` when it has none.
    pub fn draw(&self, cx: &App) -> Option<AnyElement> {
        let reactions = self.store.reactions(self.message)?;
        if reactions.is_empty() {
            return None;
        }
        // Most popular first; a stable sort keeps equally popular ones in the order first used.
        let mut entries: Vec<(&String, &EmojiReactions)> = reactions.iter().collect();
        entries.sort_by_key(|(_, reactions)| std::cmp::Reverse(reactions.count));
        let hidden = entries.len().saturating_sub(VISIBLE_REACTIONS);
        let chips = entries
            .into_iter()
            .take(VISIBLE_REACTIONS)
            .enumerate()
            .map(|(at, (emoji, reactions))| self.chip(at, emoji, reactions, cx));
        Some(
            h_flex()
                .id("reactions")
                .role(Role::List)
                .aria_label(tr::reactions_label())
                .flex_wrap()
                .gap_1()
                .mt_1()
                .children(chips)
                .when(hidden > 0, |row| {
                    let more = tr::more_reactions(hidden as u64);
                    // The list of everyone who reacted is not drawn yet; the chip only counts
                    // them.
                    row.child(
                        Button::new("more-reactions")
                            .outline()
                            .compact()
                            .rounded(px(999.))
                            .label(format!("+{hidden}"))
                            .accessibility_label(more.clone())
                            .tooltip(more),
                    )
                })
                .into_any_element(),
        )
    }

    fn chip(&self, at: usize, emoji: &str, reactions: &EmojiReactions, cx: &App) -> Button {
        let store = self.store;
        let glyph = custom_id_of(emoji)
            .map(|id| Glyph::of(id, self.community, store, self.sync, self.loopback));
        let named = match &glyph {
            None => emoji.to_owned(),
            Some(glyph) => glyph.spoken(),
        };
        // An emoji glyph is drawn as text; a custom emoji's picture in the box one takes in
        // text this size (`text_sm`).
        let shown = match &glyph {
            None => named.clone().into_any_element(),
            Some(glyph) => div()
                .flex_none()
                .size(rems(TEXT_BOX * 0.875))
                .child(glyph.draw(cx))
                .into_any_element(),
        };
        let names = reactions
            .users
            .iter()
            .map(|user| {
                self.community
                    .and_then(|community| store.nickname(community, *user))
                    .map(str::to_owned)
                    .or_else(|| store.user(*user).map(|user| shown_name(user).to_owned()))
                    .unwrap_or_else(tr::unknown_user)
            })
            .collect::<Vec<_>>();
        let more = i64::from(reactions.count) - names.len() as i64;
        let names = names.join(", ");
        let who = if more > 0 {
            tr::reacted_by_more(names, more, &named)
        } else {
            tr::reacted_by(names, &named)
        };
        let label = if reactions.me {
            tr::you_reacted_with(&named)
        } else {
            tr::react_with(&named)
        };
        let (message, mine, sync, emoji) = (
            self.message,
            reactions.me,
            self.sync.clone(),
            emoji.to_owned(),
        );
        Button::new(("reaction", at))
            .outline()
            .compact()
            .rounded(px(999.))
            .selected(mine)
            .toggled(mine)
            .disabled(!mine && !self.can_react)
            .accessibility_label(label)
            .tooltip(who)
            .child(
                h_flex()
                    .gap_1()
                    .child(shown)
                    .child(reactions.count.to_string()),
            )
            .on_click(move |_, _, cx| {
                let (sync, emoji) = (sync.clone(), emoji.clone());
                cx.spawn(async move |_| {
                    let done = if mine {
                        sync.remove_reaction(message, emoji).await
                    } else {
                        sync.add_reaction(message, emoji).await
                    };
                    if let Err(error) = done {
                        log::warn!("changing a reaction failed: {error}");
                    }
                })
                .detach();
            })
    }
}
