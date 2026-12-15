//! Text that assistive technology reads. A string drawn as a div's child makes no node of the
//! accessibility tree in GPUI, so text a screen reader must find is drawn through these, which
//! give it a node named by the text it draws.

use gpui_kit::*;

/// `text` as a paragraph that assistive technology reads. The caller ends it with
/// `test_support`, after its styles, so UI tests find it by its words.
pub fn said(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(text.clone())
        .child(text)
}

/// `text` as a heading of `level` (1 for a screen's title, 2 for its sections, and so on), which
/// a screen reader names and moves between headings by.
pub fn heading(
    id: impl Into<ElementId>,
    level: usize,
    text: impl Into<SharedString>,
) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Heading)
        .aria_level(level)
        .aria_label(text.clone())
        .child(text)
}
