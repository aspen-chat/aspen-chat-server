//! What covers something in a message that its author marked a spoiler until the reader reveals it
//! (`SpoilerCover` in `SpoilerCard.tsx`): a card, an attachment, a picture in the gallery.

use crate::icons::{Icon, Weight};
use aspen_client_core::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

type OnReveal = Box<dyn Fn(&mut Window, &mut App)>;

/// `covered`, laid out for its room and neither drawn nor said, under a button that covers all of
/// it. Covered as it is, nothing in it can be pressed, reached with Tab, or heard: only the button,
/// which says there is a spoiler to reveal and not what is in it.
#[derive(IntoElement)]
pub struct SpoilerCover {
    id: ElementId,
    covered: AnyElement,
    blurred: Option<AnyElement>,
    compact: bool,
    on_reveal: OnReveal,
}

impl SpoilerCover {
    pub fn new(
        id: impl Into<ElementId>,
        covered: impl IntoElement,
        on_reveal: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        SpoilerCover {
            id: id.into(),
            covered: covered.into_any_element(),
            blurred: None,
            compact: false,
            on_reveal: Box::new(on_reveal),
        }
    }

    /// Draws `blurred`, a blur of what is covered, for the cover, which is otherwise plain.
    pub fn blurred(mut self, blurred: impl IntoElement) -> Self {
        self.blurred = Some(blurred.into_any_element());
        self
    }

    /// Draws the button's words without their pill, for a cover as small as a line of text, which
    /// is kept wide enough to hold them.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }
}

impl RenderOnce for SpoilerCover {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (compact, on_reveal) = (self.compact, self.on_reveal);
        let ground = div().absolute().inset_0().overflow_hidden();
        let ground = match self.blurred {
            Some(blurred) => ground.child(blurred),
            None => ground.bg(theme.muted),
        };
        let words = h_flex()
            .gap_1p5()
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .map(|words| match compact {
                true => words.text_color(theme.foreground),
                false => words
                    .rounded_full()
                    .px_3()
                    .py_1p5()
                    .bg(gpui_kit::black().opacity(0.7))
                    .text_color(gpui_kit::white())
                    .shadow_sm(),
            })
            .child(gpui_kit::component::Icon::new(Icon::Eye.weight(Weight::Bold)).size_4())
            .child(tr::reveal_spoiler_card());
        div()
            .relative()
            .max_w_full()
            .overflow_hidden()
            .rounded_md()
            .when(compact, |cover| cover.min_w(rems(9.)))
            .child(
                div()
                    .id((self.id.clone(), "covered"))
                    .aria_hidden(true)
                    .invisible()
                    .child(self.covered),
            )
            .child(ground)
            .child(
                div().absolute().inset_0().child(
                    Button::new(self.id)
                        .text()
                        .size_full()
                        .rounded(px(6.))
                        .accessibility_label(tr::reveal_spoiler_card())
                        .child(words)
                        .on_click(move |_, window, cx| on_reveal(window, cx)),
                ),
            )
    }
}
