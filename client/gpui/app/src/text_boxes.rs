//! The boxes a message draws behind parts of its text: inline code, a spoiler, and a tag or a
//! link to a place in the app (`.message-body code` and `.spoiler` in `styles.css`, `Mention.tsx`).
//! A run's own background is square and as tall as its row; these are rounded, no taller than
//! what they hold, and may have a border, drawn in each row the text wraps over.

use crate::message_text;
use crate::theme::Tokens;
use gpui_kit::*;
use std::ops::Range;

/// How far a box's corners are rounded.
const RADIUS: Pixels = px(4.);

/// How far a tag's or an app link's box ([`TextBox::chip`]) reaches past its text on either side,
/// in the text's size.
pub const CHIP_REACH: f32 = 0.125;

/// The room inline code takes at each end, which its box ([`TextBox::code`]) is drawn over:
/// `.message-body code`'s `0.3em` padding of its text, which is [`message_text::CODE`] to the
/// line's [`message_text::BODY`], and its `1px` border. Its text is drawn at the line's size, which
/// a run cannot change.
pub const CODE_EDGES: RunSpacing = RunSpacing {
    letter: 0.,
    edge: 0.3 * message_text::CODE.0 / message_text::BODY.0,
    edge_px: px(1.),
};

/// What is drawn behind `range`, bytes of the text.
#[derive(Debug, Clone, PartialEq)]
pub struct TextBox {
    range: Range<usize>,
    ground: Hsla,
    border: Option<Hsla>,
    /// How far it reaches past the text on either side, and how tall it is, both in the text's
    /// size. Where the text takes no more room for it, it reaches less than the space beside it is
    /// wide; inline code takes the room its box is drawn over ([`CODE_EDGES`]).
    reach: f32,
    height: f32,
}

impl TextBox {
    pub fn code(range: Range<usize>, tokens: &Tokens) -> Self {
        TextBox {
            range,
            ground: tokens.surface_sunken.into(),
            border: Some(tokens.line.into()),
            reach: 0.,
            height: 1.4,
        }
    }

    /// A tag counted, or a link to a place in the app.
    pub fn chip(range: Range<usize>, tokens: &Tokens) -> Self {
        TextBox {
            range,
            ground: tokens.accent_soft.into(),
            border: None,
            reach: CHIP_REACH,
            height: 1.3,
        }
    }

    /// A solid block over what a `concealed` spoiler hides, a faint tint once it is revealed.
    pub fn spoiler(range: Range<usize>, concealed: bool, tokens: &Tokens) -> Self {
        let ground = if concealed {
            tokens.ink
        } else {
            tokens.surface_sunken
        };
        TextBox {
            range,
            ground: ground.into(),
            border: None,
            reach: 0.15,
            height: 1.3,
        }
    }
}

/// `child`, which draws text laid out as `layout`, over `boxes`, a later one over an earlier.
pub struct BoxedText {
    layout: TextLayout,
    boxes: Vec<TextBox>,
    child: AnyElement,
}

impl BoxedText {
    pub fn new(layout: TextLayout, boxes: Vec<TextBox>, child: impl IntoElement) -> Self {
        BoxedText {
            layout,
            boxes,
            child: child.into_any_element(),
        }
    }
}

impl Element for BoxedText {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let em = window.text_style().font_size.to_pixels(window.rem_size());
        for each in &self.boxes {
            let height = em * each.height;
            let reach = em * each.reach;
            for row in self.layout.row_bounds(each.range.clone()) {
                // The space a row ends with hangs past the line's edge, where no box goes.
                let left = (row.left() - reach).max(bounds.left() - reach);
                let right = (row.right() + reach).min(bounds.right() + reach);
                let height = height.min(row.size.height);
                let drawn = Bounds::new(
                    point(left, row.top() + (row.size.height - height) / 2.),
                    size((right - left).max(px(0.)), height),
                );
                window.paint_quad(quad(
                    drawn,
                    RADIUS,
                    each.ground,
                    px(if each.border.is_some() { 1. } else { 0. }),
                    each.border.unwrap_or(transparent_black()),
                    BorderStyle::Solid,
                ));
            }
        }
        self.child.paint(window, cx);
    }
}
