//! Where a saved message's mark is drawn, after whatever the message ends with (`MessageBody`'s
//! `last` and `Trailed`): a conversation's rows and the messages listed out of their channel (a
//! channel's pins, saved messages, the activity feed) place it alike.

use crate::message_actions;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// What a message ends with, which its saved mark follows (`MessageBody`'s `last`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    Text,
    Poll,
    PluginCard,
    Media,
    Cards,
}

impl Ending {
    /// The last of what a message shows: its link cards, below its files and pictures, below a
    /// plugin's card, below its poll, below its text.
    pub fn of(cards: bool, media: bool, plugin_card: bool, poll: bool) -> Ending {
        if cards {
            Ending::Cards
        } else if media {
            Ending::Media
        } else if plugin_card {
            Ending::PluginCard
        } else if poll {
            Ending::Poll
        } else {
            Ending::Text
        }
    }
}

/// The saved mark of a message, placed after what it ends with, or drawn nowhere.
pub struct SavedTail {
    id: SharedString,
    ending: Ending,
    drawn: bool,
}

impl SavedTail {
    /// The mark of a message that ends with `ending`, drawn where `drawn` under `id`.
    pub fn new(id: impl Into<SharedString>, ending: Ending, drawn: bool) -> SavedTail {
        SavedTail {
            id: id.into(),
            ending,
            drawn,
        }
    }

    /// Whether the mark follows the text's last word (`markdown::AfterMark::Saved`), the text
    /// being what the message ends with.
    pub fn after_text(&self) -> bool {
        self.drawn && self.ending == Ending::Text
    }

    /// `block`, the part of the message that is `part`, with the mark beside it where it is
    /// what the message ends with. A `card` keeps its own width ([`trailed`]).
    pub fn trail(&self, part: Ending, block: AnyElement, card: bool, cx: &App) -> AnyElement {
        let mark = (self.drawn && self.ending == part)
            .then(|| message_actions::saved_mark(ElementId::Name(self.id.clone()), cx));
        trailed(block, card, mark, cx)
    }
}

/// `block`, a part of a message, with `trailing` after it where given (`Trailed` in
/// `MessageBody.tsx`): beside the block's top where the line has room, and under it where it has
/// not. A `card` keeps the width it has alone, up to 32rem, and gives way only when the line is
/// narrower than that and the trailing together; anything else is as wide as what it holds.
fn trailed(block: AnyElement, card: bool, trailing: Option<AnyElement>, cx: &App) -> AnyElement {
    let Some(trailing) = trailing else {
        return block;
    };
    div()
        .flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_start()
        .gap_x_2()
        .child(
            div()
                .min_w_0()
                .when(card, |block| {
                    block.flex_grow(0.).flex_shrink(1.).flex_basis(rems(32.))
                })
                .child(block),
        )
        // Level with the block's top edge, below the margin every block opens with.
        .child(
            div()
                .mt_1()
                .flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_x_1()
                .child(trailing),
        )
        .into_any_element()
}
