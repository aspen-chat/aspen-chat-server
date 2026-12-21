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
/// `current` raised from the rest.
pub fn row<E>(row: E, current: bool, cx: &App) -> E
where
    E: Styled + InteractiveElement + IntoElement,
{
    let tokens = cx.tokens();
    row.flex_row_dir(cx)
        .items_center()
        .gap_2()
        .px_2()
        .py(px(6.))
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
        .focus_visible(|row| row.border_1().border_color(tokens.accent))
}

/// A row's icon, before its name.
pub fn icon(icon: Icon) -> KitIcon {
    KitIcon::new(icon).size(px(18.)).flex_none()
}
