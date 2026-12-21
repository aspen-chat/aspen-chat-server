//! The look of a rail: a list of places standing beside the one that is open, as the dashboard's
//! tabs and Settings' sections do. What a row is to assistive technology, and the keys that move
//! between rows, are its list's own.

use crate::icons::Icon;
use crate::theme::ActiveTokens as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::Icon as KitIcon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// `row` as a rail draws it, its icon and name along the way text runs, and the one that is
/// `current` raised from the rest. The border that shows the keyboard's focus is always there, so
/// no row moves as the focus does.
pub fn row<E>(row: E, current: bool, cx: &App) -> E
where
    E: Styled + InteractiveElement + IntoElement,
{
    let tokens = cx.tokens();
    row.flex_row_dir(cx)
        .items_center()
        .gap_2()
        .px_2()
        .py(px(5.))
        .border_1()
        .border_color(transparent_black())
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .map(|row| {
            if current {
                row.bg(tokens.surface_raised)
                    .text_color(tokens.accent)
                    .font_weight(FontWeight::MEDIUM)
                    .shadow_sm()
            } else {
                row.text_color(tokens.ink_muted)
                    .hover(|row| row.bg(tokens.surface_hover).text_color(tokens.ink))
            }
        })
        .focus_visible(|row| row.border_color(tokens.accent))
}

/// A row's icon, before its name.
pub fn icon(icon: Icon) -> KitIcon {
    KitIcon::new(icon).size(px(18.)).flex_none()
}

#[cfg(test)]
mod tests {
    use super::row;
    use crate::theme;
    use gpui_kit::component::Root;
    use gpui_kit::test::{TestSupportExt as _, TestWindowExt as _};
    use gpui_kit::{
        AppContext as _, Context, FocusHandle, InteractiveElement as _, IntoElement,
        ParentElement as _, Render, Styled as _, TestAppContext, VisualTestContext, Window,
        WindowAppearance, div,
    };

    struct Rail([FocusHandle; 2]);

    impl Render for Rail {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_col()
                .children(["first", "second"].map(|id| {
                    let at = usize::from(id == "second");
                    let place = div().id(id).test_support().track_focus(&self.0[at]);
                    row(place, at == 0, cx).child(div().id((id, 0usize)).child(id).test_support())
                }))
        }
    }

    /// The focus shows without moving its row, what is in it, or the row after it.
    #[gpui_kit::test]
    fn no_row_moves_as_it_is_focused(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::apply(theme::Choices::default(), WindowAppearance::Light, cx);
        });
        let handles = cx.update(|cx| [cx.focus_handle(), cx.focus_handle()]);
        let first = handles[0].clone();
        let rail = cx.new(|_| Rail(handles));
        let (_, cx) = cx.add_window_view(|window, cx| Root::new(rail, window, cx));
        let places = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.render_frame(cx);
                let row = window.find("first");
                (
                    row.try_focused(),
                    [
                        row.bounds(),
                        window.find(("first", 0usize)).bounds(),
                        window.find("second").bounds(),
                    ],
                )
            })
        };
        let (_, before) = places(cx);
        // A key pressed is what makes the focus one to show.
        cx.simulate_keystrokes("a");
        cx.update(|window, cx| window.focus(&first, cx));
        let (focused, after) = places(cx);
        assert_eq!(focused, Ok(Some(true)));
        assert!(cx.update(|window, _| window.last_input_was_keyboard()));
        assert_eq!(before, after);
    }
}
