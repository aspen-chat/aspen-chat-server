//! The reader's message text size and spacing (`MESSAGE_TEXT_SIZE`, `MESSAGE_SPACING`), which
//! messages and the message box are drawn at while the rest of the app keeps its own; see
//! `client/docs/architecture/preferences.md`.

use aspen_client_core::preferences::{MESSAGE_SPACING, MESSAGE_TEXT_SIZE};
use aspen_client_core::store::Topic;
use aspen_client_core::sync::Sync;
use gpui_kit::*;

/// The text size at which messages are drawn as the rest of the app is, `MESSAGE_TEXT_SIZE`'s
/// fallback: body text a rem in size.
const NORMAL_SIZE: f32 = 16.;

/// A line's height for its text's size at the normal spacing, which the line spacing multiplies
/// and paragraphs part by (`.message-text` and `.message-body` in the TypeScript client).
pub const LINE_HEIGHT: f32 = 1.5;

/// The size of a message's body text and its author's name, a rem (`.message-text`'s
/// `text-base` in the TypeScript client), which the reader's size scales.
pub const BODY: Rems = rems(1.);

/// The size of a code block's text and a text attachment's lines: seven eighths of the body's
/// (`0.875em` in `.message-body code` and `.text-attachment pre code`).
pub const CODE: Rems = rems(BODY.0 * 0.875);

/// How the reader chose to have messages drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MessageText {
    /// Body text's size, in pixels at a rem of 16: one of `MESSAGE_TEXT_SIZES`.
    size: f32,
    /// What line heights are multiplied by: one of `MESSAGE_SPACINGS`.
    spacing: f32,
}

impl Default for MessageText {
    fn default() -> Self {
        Self {
            size: NORMAL_SIZE,
            spacing: 1.,
        }
    }
}

impl MessageText {
    pub fn of(sync: &Sync) -> Self {
        let preferences = sync.preferences();
        Self::new(
            preferences.account(&MESSAGE_TEXT_SIZE),
            preferences.account(&MESSAGE_SPACING),
        )
    }

    /// At `size` (one of `MESSAGE_TEXT_SIZES`) and `spacing` (one of `MESSAGE_SPACINGS`).
    pub fn new(size: u8, spacing: f64) -> Self {
        Self {
            size: f32::from(size),
            spacing: spacing as f32,
        }
    }

    /// Whether `topics` may have changed what [`MessageText::of`] reads.
    pub fn changed(topics: &[Topic]) -> bool {
        topics.iter().any(|topic| {
            matches!(topic, Topic::Preference(key)
                if key.as_str() == MESSAGE_TEXT_SIZE.key || key.as_str() == MESSAGE_SPACING.key)
        })
    }

    /// What text sized in rems is multiplied by.
    fn factor(self) -> f32 {
        self.size / NORMAL_SIZE
    }

    /// Draws `child` with its text at this size and spacing: text sized in rems grows or shrinks
    /// and its lines part as spaced, while spacing, borders, and pictures keep their sizes, as a
    /// platform's own text size leaves them. Text sized in pixels is left as it is.
    pub fn scaled(self, child: impl IntoElement) -> Scaled {
        Scaled {
            scale: TextScale {
                size: self.factor(),
                line_height: self.spacing,
            },
            child: child.into_any_element(),
        }
    }

    /// `size` as text of that size is drawn in [`MessageText::scaled`], for what is sized to
    /// match text rather than drawn as text (a custom emoji's picture, an estimate).
    pub fn sized(self, size: Rems) -> Rems {
        rems(size.0 * self.factor())
    }

    /// The height of a line of text `size` in rems, as [`LINE_HEIGHT`] sets it and the spacing
    /// spreads it.
    pub fn line_height(self, size: Rems) -> Rems {
        rems(self.sized(size).0 * LINE_HEIGHT * self.spacing)
    }

    /// How far apart a message's paragraphs of text `size` stand: what a line's height adds to
    /// its text, half the text's size at the normal spacing.
    pub fn paragraph_gap(self, size: Rems) -> Rems {
        rems(self.line_height(size).0 - self.sized(size).0)
    }

    /// Draws `field` (the message box, a message being edited) with its text at the message
    /// text size but never below a rem, 16 pixels, as every Aspen client draws it
    /// (`message-box-text` in the TypeScript client, where iOS would zoom into a smaller field).
    /// Its own scale, inside the list's, is the one in force.
    pub fn field(self, field: impl Styled + IntoElement) -> Scaled {
        Scaled {
            scale: TextScale {
                size: self.factor().max(1.),
                line_height: self.spacing,
            },
            child: field
                .text_base()
                .line_height(relative(LINE_HEIGHT))
                .into_any_element(),
        }
    }
}

/// What [`MessageText::scaled`] draws: its child, with the window's text scaled in each of the
/// child's phases.
pub struct Scaled {
    scale: TextScale,
    child: AnyElement,
}

impl Element for Scaled {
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
        let child = &mut self.child;
        let layout = window.with_text_scale(self.scale, |window| child.request_layout(window, cx));
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let child = &mut self.child;
        window.with_text_scale(self.scale, |window| child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let child = &mut self.child;
        window.with_text_scale(self.scale, |window| child.paint(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::{BODY, MessageText};
    use gpui_kit::rems;

    #[test]
    fn paragraphs_part_by_what_a_line_adds() {
        let normal = MessageText::default();
        assert_eq!(normal.paragraph_gap(BODY), rems(0.5));
        let wide = MessageText {
            size: 20.,
            spacing: 1.4,
        };
        assert_eq!(wide.sized(BODY), rems(1.25));
        let gap = wide.paragraph_gap(BODY).0;
        assert!((gap - 1.25 * (1.5 * 1.4 - 1.)).abs() < 1e-6, "{gap}");
    }

    /// Message text is drawn at the TypeScript client's size: `.message-text` is `text-base`,
    /// a rem, and its code `0.875em` of that.
    #[test]
    fn bodies_are_a_rem_and_their_code_seven_eighths_of_one() {
        assert_eq!(BODY, rems(1.));
        assert_eq!(super::CODE, rems(0.875));
    }
}
