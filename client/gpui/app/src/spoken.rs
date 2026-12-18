//! Text that assistive technology reads as more than the words it is. A string drawn as a div's
//! child is read where it stands, unless what it is drawn in says it already
//! (`forks/gpui`'s `say_text`); text that a test finds by its words, that something else points
//! to, or that has a place among headings or in a list, is drawn through these.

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

/// `child` as item `at` of a list (`Role::List`), whose children assistive technology counts and
/// moves between only as items.
pub fn item(at: usize, child: impl IntoElement) -> Stateful<Div> {
    div().id(("item", at)).role(Role::ListItem).child(child)
}

/// What is in a row of a list that one is chosen from and whose rows hold controls of their own
/// (`Role::Row` in a `Role::Grid`; an option of a list box may hold none): its `name`, with its
/// `swatch` before it, for the controls to be drawn after.
pub fn row_cell(name: impl Into<SharedString>, swatch: Option<Div>) -> Stateful<Div> {
    div()
        .id("cell")
        .role(Role::GridCell)
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .children(swatch)
        .child(said("name", name).flex_1().min_w_0().truncate())
}
