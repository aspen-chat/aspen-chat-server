//! The bars at the head of the panes: the community's name over its channels (`SidebarHeader`)
//! and the open channel's over the conversation (`ChannelHeader.tsx`). Every pane's head bar is
//! at least as tall as the others and centres what it holds, so the rules under bars side by side
//! meet in one line.

use super::Home;
use crate::icons::Icon;
use crate::theme::ActiveTokens as _;
use aspen_client_core::channel_list::{GlyphKind, glyph_kind};
use aspen_client_core::i18n::tr;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::Icon as KitIcon;
use gpui_kit::*;

/// The least height of a pane's head bar, its rule included (`pane-head-height`): the taller of
/// its title's 1.5rem line and its 1.75rem icon buttons, in 0.75rem of padding above and below,
/// over a 1px rule.
pub(super) fn head_height(window: &Window) -> Pixels {
    window.rem_size() * 3.25 + px(1.)
}

impl Home {
    /// The community's name, heading its channels.
    pub(super) fn sidebar_header(&self, window: &Window, cx: &App) -> AnyElement {
        let tokens = cx.tokens();
        let name = self
            .community
            .and_then(|community| {
                self.sync
                    .store()
                    .community(community)
                    .map(|community| community.name.clone())
            })
            .unwrap_or_default();
        div()
            .flex_row_dir(cx)
            .flex_none()
            .min_h(head_height(window))
            .items_center()
            .gap_2()
            .py_2()
            .ps(px(16.), cx)
            .pe(px(24.), cx)
            .border_b_1()
            .border_color(tokens.line)
            .child(
                div()
                    .id("community-heading")
                    .role(Role::Heading)
                    .aria_level(1)
                    .aria_label(name.clone())
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .into_any_element()
    }

    /// The open channel's glyph and name, and how many of those who may view it are online.
    pub(super) fn channel_header(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        let tokens = cx.tokens();
        let (name, ty, online) = {
            let store = self.sync.store();
            let channel = store.channel(self.channel?)?;
            (
                channel.name.clone(),
                channel.ty,
                store.channel_online(channel.id),
            )
        };
        let glyph = match glyph_kind(ty) {
            GlyphKind::Text => Icon::Hash,
            GlyphKind::Voice => Icon::SpeakerHigh,
            GlyphKind::Plugin => Icon::PuzzlePiece,
            GlyphKind::Other => Icon::CircleDashed,
        };
        Some(
            div()
                .flex_row_dir(cx)
                .flex_none()
                .min_h(head_height(window))
                .items_center()
                .gap_3()
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(tokens.line)
                .child(
                    div()
                        .id("channel-heading")
                        .role(Role::Heading)
                        .aria_level(2)
                        .aria_label(name.clone())
                        .flex_row_dir(cx)
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(
                            KitIcon::new(glyph)
                                .size(px(18.))
                                .flex_none()
                                .text_color(tokens.ink_faint),
                        )
                        .child(div().min_w_0().truncate().child(name)),
                )
                .children(online.map(|count| {
                    div()
                        .flex_row_dir(cx)
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .text_sm()
                        .text_color(tokens.ink_muted)
                        .child(div().size(px(10.)).rounded_full().bg(tokens.online))
                        .child(tr::channel_online(count))
                }))
                .into_any_element(),
        )
    }
}
