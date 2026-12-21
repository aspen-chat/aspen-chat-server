//! The reader's message text size and spacing (`MESSAGE_TEXT_SIZE`, `MESSAGE_SPACING`), which
//! messages and the message box are drawn at while the rest of the app keeps its own, on top of the
//! system's text size (`system_text_size`); see `client/docs/architecture/preferences.md`. They are
//! the front account's, as every account preference is, whichever deployment a conversation is on.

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

/// The front account's message text size and spacing, once its preferences are read.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FrontMessageText {
    size: f32,
    spacing: f32,
}

impl Global for FrontMessageText {}

/// Follows the account's message text size and spacing, once its preferences are read; until
/// then they stay as they were. Called for the account in front of the window, whose
/// preferences the app follows, as `motion::follow_account` is.
pub fn follow_account(sync: &Sync, cx: &mut App) {
    let preferences = sync.preferences();
    if !preferences.account_loaded() {
        return;
    }
    let front = FrontMessageText {
        size: f32::from(preferences.account(&MESSAGE_TEXT_SIZE)),
        spacing: preferences.account(&MESSAGE_SPACING) as f32,
    };
    drop(preferences);
    if cx.try_global::<FrontMessageText>() != Some(&front) {
        cx.set_global(front);
        cx.refresh_windows();
    }
}

/// Calls `changed` on `view` whenever what [`MessageText::current`] reads changes: the front
/// account's choice, or the system's text size.
pub fn observe<V: 'static>(
    cx: &mut Context<V>,
    changed: impl Fn(&mut V, &mut Context<V>) + Clone + 'static,
) -> [Subscription; 2] {
    let system = changed.clone();
    [
        cx.observe_global::<FrontMessageText>(move |view, cx| changed(view, cx)),
        cx.observe_global::<crate::system_text_size::SystemTextSize>(move |view, cx| {
            system(view, cx)
        }),
    ]
}

/// How the reader chose to have messages drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MessageText {
    /// Body text's size, in pixels at a rem of 16: one of `MESSAGE_TEXT_SIZES`.
    size: f32,
    /// What line heights are multiplied by: one of `MESSAGE_SPACINGS`.
    spacing: f32,
    /// The system's text size (`system_text_size`), which the window scales all text by and so
    /// what is sized to match text is multiplied by too.
    system: f32,
}

impl Default for MessageText {
    fn default() -> Self {
        Self {
            size: NORMAL_SIZE,
            spacing: 1.,
            system: 1.,
        }
    }
}

impl MessageText {
    /// The front account's size and spacing at the system's text size: the default until the
    /// front account's preferences are read.
    pub fn current(cx: &App) -> Self {
        let front = cx.try_global::<FrontMessageText>();
        Self {
            size: front.map_or(NORMAL_SIZE, |front| front.size),
            spacing: front.map_or(1., |front| front.spacing),
            system: crate::system_text_size::factor(cx),
        }
    }

    /// Text at the size the rest of the app is drawn at, at the system's text size: what is not
    /// a message but is drawn as message text is (a document, a reported message's evidence).
    pub fn plain(cx: &App) -> Self {
        Self {
            system: crate::system_text_size::factor(cx),
            ..Self::default()
        }
    }

    /// This at `size` (one of `MESSAGE_TEXT_SIZES`) and `spacing` (one of `MESSAGE_SPACINGS`),
    /// as Settings shows a size before it is chosen.
    pub fn at(self, size: u8, spacing: f64) -> Self {
        Self {
            size: f32::from(size),
            spacing: spacing as f32,
            ..self
        }
    }

    /// Whether `topics` may have changed the front account's size or spacing, which
    /// [`follow_account`] reads.
    pub fn changed(topics: &[Topic]) -> bool {
        topics.iter().any(|topic| {
            matches!(topic, Topic::Preference(key)
                if key.as_str() == MESSAGE_TEXT_SIZE.key || key.as_str() == MESSAGE_SPACING.key)
        })
    }

    /// What text sized in rems is multiplied by within [`MessageText::scaled`], where the
    /// window's own scale (the system's) multiplies it again.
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
        rems(size.0 * self.factor() * self.system)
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

    /// The height of a line of [`MessageText::field`]'s text, before the window rounds it to a
    /// whole pixel.
    pub fn field_line_height(self) -> Rems {
        rems(BODY.0 * self.field_factor() * self.system * LINE_HEIGHT * self.spacing)
    }

    /// What [`MessageText::field`] multiplies its text's size by: the message text size's, but
    /// never smaller than a rem.
    fn field_factor(self) -> f32 {
        self.factor().max(1.)
    }

    /// Draws `field` (the message box, a message being edited) with its text at the message
    /// text size but never below a rem, 16 pixels, as every Aspen client draws it
    /// (`message-box-text` in the TypeScript client, where iOS would zoom into a smaller field).
    /// Its own scale, inside the list's, is the one in force.
    pub fn field(self, field: impl Styled + IntoElement) -> Scaled {
        Scaled {
            scale: TextScale {
                size: self.field_factor(),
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
            system: 1.,
        };
        assert_eq!(wide.sized(BODY), rems(1.25));
        let gap = wide.paragraph_gap(BODY).0;
        assert!((gap - 1.25 * (1.5 * 1.4 - 1.)).abs() < 1e-6, "{gap}");
    }

    /// Message text is drawn at the TypeScript client's size: `.message-text` is `text-base`,
    /// a rem, and its code `0.875em` of that.
    /// What is sized to match message text grows with the system's text size too, as the text
    /// the window draws does.
    #[test]
    fn the_systems_text_size_multiplies_the_readers() {
        let larger = MessageText {
            size: 20.,
            spacing: 1.,
            system: 1.5,
        };
        assert_eq!(larger.sized(BODY), rems(1.875));
        assert_eq!(larger.line_height(BODY), rems(1.875 * 1.5));
        assert_eq!(larger.factor(), 1.25, "the window's scale does the rest");
    }

    #[test]
    fn bodies_are_a_rem_and_their_code_seven_eighths_of_one() {
        assert_eq!(BODY, rems(1.));
        assert_eq!(super::CODE, rems(0.875));
    }
}
