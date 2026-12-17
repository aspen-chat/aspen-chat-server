//! What trails a message's end (`MessageBody`'s `last` and `Trailed`): its saved mark, and in a
//! conversation a grouped message's time, drawn after whatever the message ends with. A
//! conversation's rows and the messages listed out of their channel (a channel's pins, saved
//! messages, the activity feed) place them alike.

use crate::markdown::{self, AfterMark, GroupTime};
use crate::message_actions;
use aspen_wire::MessageId;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

/// What a message ends with, which what trails it follows (`MessageBody`'s `last`).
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

/// What trails a message's end: its saved mark where it is drawn, and its time where it is shown,
/// placed after what the message ends with.
pub struct Tail {
    message: MessageId,
    ending: Ending,
    saved: bool,
    time: Option<GroupTime>,
    trail: Option<Rc<Trail>>,
}

impl Tail {
    /// Nothing yet trailing `message`, which ends with `ending`.
    pub fn new(message: MessageId, ending: Ending) -> Tail {
        Tail {
            message,
            ending,
            saved: false,
            time: None,
            trail: None,
        }
    }

    /// With the saved mark where `drawn`.
    pub fn saved(self, drawn: bool) -> Tail {
        Tail {
            saved: drawn,
            ..self
        }
    }

    /// With a grouped message's time, where given.
    pub fn time(self, time: Option<GroupTime>) -> Tail {
        Tail { time, ..self }
    }

    /// Measured by `trail`, where the row's actions are drawn, so what trails a block drops
    /// clear of them ([`Trail`]).
    pub fn measured_by(self, trail: Option<Rc<Trail>>) -> Tail {
        Tail { trail, ..self }
    }

    /// Whether anything trails a block the message ends with, rather than its text or nothing,
    /// which is all a [`Trail`] has to measure.
    pub fn trails_a_block(&self) -> bool {
        self.ending != Ending::Text && (self.saved || self.time.is_some())
    }

    /// What follows the text's last word, the text being what the message ends with.
    pub fn after_text(&self) -> Vec<AfterMark> {
        let mut after = Vec::new();
        if self.ending != Ending::Text {
            return after;
        }
        if self.saved {
            after.push(AfterMark::Saved);
        }
        if let Some(time) = &self.time {
            after.push(AfterMark::Time(time.clone()));
        }
        after
    }

    /// `block`, the part of the message that is `part`, with what trails the message beside it
    /// where it is what the message ends with. A `card` keeps its own width ([`trailed`]).
    pub fn place(&self, part: Ending, block: AnyElement, card: bool, cx: &App) -> AnyElement {
        let mut trailing = Vec::new();
        if self.ending == part {
            if self.saved {
                trailing.push(message_actions::saved_mark(
                    ElementId::Name(format!("saved-{}", self.message.0).into()),
                    cx,
                ));
            }
            if let Some(time) = &self.time {
                trailing.push(markdown::time_mark(
                    ElementId::Name(format!("time-{}", self.message.0).into()),
                    time,
                    cx,
                ));
            }
        }
        trailed(block, card, trailing, self.trail.as_ref(), cx)
    }
}

/// `block`, a part of a message, with `trailing` after it where given (`Trailed` in
/// `MessageBody.tsx`): beside the block's top where the line has room, and under it where it has
/// not. A `card` keeps the width it has alone, up to 32rem, and gives way only when the line is
/// narrower than that and the trailing together; anything else is as wide as what it holds.
/// Where the row's actions are drawn, `trail` measures the block and the trailing, and beside the
/// block the trailing is drawn as far below where it rests as `trail` says, which moves nothing
/// else: it is placed as it would be without the drop.
fn trailed(
    block: AnyElement,
    card: bool,
    trailing: Vec<AnyElement>,
    trail: Option<&Rc<Trail>>,
    cx: &App,
) -> AnyElement {
    if trailing.is_empty() {
        return block;
    }
    // Each measure covers what holds it, pinned to its corner: left where it would flow, it would
    // lie under the block rather than over it.
    let measured = |place: fn(&Trail) -> &Cell<Bounds<Pixels>>| {
        trail.map(|trail| {
            let trail = trail.clone();
            canvas(
                move |bounds, _, _| place(&trail).set(bounds),
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        })
    };
    let drop = trail.and_then(|trail| trail.drop.get());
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
                .child(block)
                .children(measured(|trail| &trail.block)),
        )
        // Level with the block's top edge, below the margin every block opens with.
        .child(
            div()
                .mt_1()
                .when_some(drop, |line, drop| line.relative().top(drop))
                .flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_x_1()
                .children(trailing)
                .children(measured(|trail| &trail.trailing)),
        )
        .into_any_element()
}

/// The room between the bottom of a row's actions and the time and saved mark dropped under them.
const TRAILING_CLEARANCE: Pixels = px(2.);

/// Where a row's actions, the block its time and saved mark trail, and those were last drawn,
/// and how far below where they rest those are drawn to clear the actions (`actionsPlace` in
/// `MessageItem.tsx`), which is only where they sit beside the block and reach across under the
/// actions. Under the block, where the line has no room beside it, they are clear already. The
/// drop moves them as drawn, never as laid out, so showing the actions moves nothing else.
#[derive(Default)]
pub struct Trail {
    block: Cell<Bounds<Pixels>>,
    trailing: Cell<Bounds<Pixels>>,
    drop: Cell<Option<Pixels>>,
}

impl Trail {
    /// Measures the row's actions, which are prepainted after the block and its trailing, and
    /// draws `view` again when the drop they call for changes. A drop changes nothing's layout,
    /// the trailing's own included, so it settles in one frame.
    pub fn measure_bar<V: 'static>(self: Rc<Self>, view: WeakEntity<V>) -> impl IntoElement {
        canvas(
            move |bar, _, cx| {
                let drop = self.drop_under(bar);
                if drop != self.drop.get() {
                    self.drop.set(drop);
                    cx.defer(move |cx| {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        // The bar's bottom edge, outside its border, which offsets measured from inside it
        // reach by the border's width.
        .absolute()
        .left(-message_actions::BAR_BORDER)
        .right(-message_actions::BAR_BORDER)
        .bottom(-message_actions::BAR_BORDER)
        .h_0()
    }

    fn drop_under(&self, bar: Bounds<Pixels>) -> Option<Pixels> {
        let (block, trailing) = (self.block.get(), self.trailing.get());
        // Beside the block, on either side of it as the line runs, rather than wrapped under it.
        let beside = trailing.left() >= block.right() - px(0.5)
            || trailing.right() <= block.left() + px(0.5);
        let under_bar = trailing.right() > bar.left() && trailing.left() < bar.right();
        // Where the trailing rests: it was measured as drawn, the drop it was given included.
        let rests = trailing.top() - self.drop.get().unwrap_or_default();
        let drop = bar.bottom() + TRAILING_CLEARANCE - rests;
        (beside && under_bar && drop > px(0.)).then_some(drop)
    }
}
