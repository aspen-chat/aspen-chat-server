//! Tooltips on elements that are not gpui-kit Buttons, each of which reads its tooltip from the
//! same string as what assistive technology reads of it, so the two never disagree. A Button
//! holds that itself; everything else goes through [`Tip`], and the app's `clippy.toml` refuses
//! `StatefulInteractiveElement::tooltip` anywhere else.

use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{SharedString, StatefulInteractiveElement};

pub trait Tip: StatefulInteractiveElement {
    /// Names an element that draws no words of its own (an icon-only control, a mark) by the text
    /// its tooltip shows, as `aria-label` and the TypeScript client's `Tooltip` do there.
    fn named_tip(self, name: impl Into<SharedString>) -> Self {
        let name = name.into();
        tip(self.aria_label(name.clone()), name)
    }

    /// Gives an element that draws words of its own a tooltip saying more, which assistive
    /// technology reads as its description, as a browser reads a `title`.
    fn described_tip(self, description: impl Into<SharedString>) -> Self {
        let description = description.into();
        tip(self.aria_description(description.clone()), description)
    }
}

impl<E: StatefulInteractiveElement> Tip for E {}

#[expect(
    clippy::disallowed_methods,
    reason = "the one place the app builds a tooltip on an element"
)]
fn tip<E: StatefulInteractiveElement>(element: E, text: SharedString) -> E {
    // A finger hovers nothing, and held on the element would have the tooltip in place of what
    // holding it opens.
    if crate::layout::touch_only() {
        return element;
    }
    element.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
}
