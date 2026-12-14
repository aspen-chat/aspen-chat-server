//! The marks the rail and the channel list draw on what holds something unread or is muted
//! (`MentionBadge.tsx`, `MuteBell.tsx`, and the rail's `UnreadDot`).

use crate::icons::Icon;
use crate::theme::ActiveTokens as _;
use aspen_client_core::channel_list::badge_text;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::Icon as KitIcon;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;

/// The count of unread messages that tag the reader, in a red pill; nothing for none. What it
/// counts is said in the accessible name of the row it is on, so it is hidden from assistive
/// technology.
pub fn mention_badge(count: i64, cx: &App) -> Option<Div> {
    if count <= 0 {
        return None;
    }
    let tokens = cx.tokens();
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(px(18.))
            .min_w(px(18.))
            .px_1()
            .rounded_full()
            .bg(tokens.danger)
            .text_color(tokens.accent_contrast)
            .text_size(px(11.))
            .line_height(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(badge_text(count)),
    )
}

/// The rail's mark of an entry with something unread: a dot at its start edge, half under the
/// entry's picture. It goes before the picture among the entry's children, so the picture is
/// drawn over it.
pub fn unread_dot(cx: &App) -> Div {
    div()
        .absolute()
        .inset_s(px(-4.), cx)
        .top(px(20.))
        .size(px(8.))
        .rounded_full()
        .bg(cx.tokens().ink)
}

/// The bell a muted channel carries in its list. Its tooltip, and its name for assistive
/// technology, say until when it is muted and whether the mute is its category's. It is a stop of
/// the Tab key, so the keyboard reaches what it says too.
pub fn mute_bell(id: impl Into<ElementId>, text: SharedString, cx: &App) -> Stateful<Div> {
    let tooltip = text.clone();
    div()
        .id(id)
        .flex_none()
        .rounded_sm()
        .tab_index(0)
        .role(Role::Image)
        .aria_label(text)
        .focus_visible(|style| style.border_1().border_color(cx.tokens().accent))
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .child(
            KitIcon::new(Icon::BellSlash)
                .size(px(14.))
                .text_color(cx.tokens().ink_faint),
        )
}
