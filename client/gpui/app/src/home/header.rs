//! The bars at the head of the panes: the one every list sidebar shares (`SidebarHeader`), over
//! the community's channels with its invites and settings and over the DMs, and the open
//! channel's over the conversation (`ChannelHeader.tsx`). Every pane's head bar is at least as
//! tall as the others and centres what it holds, so the rules under bars side by side meet in
//! one line.

use super::Home;
use crate::icons::Icon;
use crate::joining::bootstrapped;
use crate::joining::invites::{offers_invites, open_invites};
use crate::layout::IconButton as _;
use crate::manage::settings::open_settings;
use crate::plugins::glyph;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_core::channel_list::{GlyphKind, glyph_kind};
use aspen_client_core::i18n::tr;
use aspen_client_core::plugins::channel_mark;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// The least height of a pane's head bar, its rule included (`pane-head-height`): the taller of
/// its title's 1.5rem line and its 1.75rem icon buttons, in 0.75rem of padding above and below,
/// over a 1px rule.
pub(crate) fn head_height(window: &Window) -> Pixels {
    window.rem_size() * 3.25 + px(1.)
}

/// The bar heading every list sidebar (`SidebarHeader.tsx`): `title` as the page's heading,
/// `heading_id` naming it, drawn as `shown`, and `buttons` spaced apart at its end.
pub(super) fn sidebar_bar(
    heading_id: &'static str,
    title: String,
    shown: impl IntoElement,
    buttons: impl IntoIterator<Item = AnyElement>,
    window: &Window,
    cx: &App,
) -> Div {
    let tokens = cx.tokens();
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
                .id(heading_id)
                .role(Role::Heading)
                .aria_level(1)
                .aria_label(title)
                .min_w_0()
                .flex_1()
                .font_weight(FontWeight::SEMIBOLD)
                .child(shown),
        )
        .child(
            div()
                .flex_row_dir(cx)
                .flex_none()
                .items_center()
                .gap_4()
                .children(buttons),
        )
}

impl Home {
    /// The way back from what is open to the list it was chosen from, on a window showing one
    /// pane at a time: the community's channels, or the DMs.
    pub(super) fn back_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let label = if self.dms {
            tr::dms::back()
        } else {
            tr::back_to_channels()
        };
        Button::new("pane-back")
            .ghost()
            .in_a_bar(Icon::ArrowLeft.along_text(), 18., 4.)
            .accessibility_label(label.clone())
            .tooltip(label)
            .on_click(cx.listener(|home, _, window, cx| {
                home.open(None, window, cx);
                cx.notify();
            }))
            .into_any_element()
    }

    /// What the sidebar is titled, and so named as a region: the community's name, Direct
    /// messages, or the personal page's heading.
    pub(crate) fn sidebar_title(&self) -> String {
        if self.admin.is_some() {
            return tr::admin::title();
        }
        if self.personal.is_some() {
            return self.personal_page.heading();
        }
        if self.dms {
            return tr::dms::label();
        }
        self.community
            .and_then(|community| {
                self.sync
                    .store()
                    .community(community)
                    .map(|community| community.name.clone())
            })
            .unwrap_or_default()
    }

    /// The community's name, heading its channels.
    pub(super) fn sidebar_header(&self, window: &Window, cx: &App) -> AnyElement {
        let tokens = cx.tokens();
        let name = self.sidebar_title();
        // Someone here only by moderating the server holds no roles in it, not even everyone's.
        let moderating = self.community.is_some_and(|community| {
            let store = self.sync.store();
            let member = store
                .my_user_id()
                .and_then(|me| store.member_roles(community, me))
                .is_some();
            !member
                && store
                    .access(community)
                    .is_some_and(|access| access.moderator)
        });
        // Its name opens its settings, by a click or a right click, as the wrench does.
        let shown = self.community.map(|community| {
            let (sync, io) = (self.sync.clone(), self.io.clone());
            let (also, also_io) = (sync.clone(), io.clone());
            div()
                .id("community-name")
                .role(Role::Button)
                .aria_label(name.clone())
                .aria_description(tr::community_settings::open())
                .tab_index(0)
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .max_w_full()
                .rounded_sm()
                .cursor_pointer()
                .hover(|name| name.text_color(tokens.ink_muted))
                .focus_visible(|name| name.border_1().border_color(tokens.accent))
                .child(div().min_w_0().truncate().child(name.clone()))
                .child(
                    Icon::CaretDown
                        .sized(14.)
                        .flex_none()
                        .text_color(tokens.ink_faint),
                )
                .on_click(move |_, window, cx| open_settings(&sync, &io, community, window, cx))
                .on_mouse_down(MouseButton::Right, move |_, window, cx| {
                    open_settings(&also, &also_io, community, window, cx)
                })
        });
        let invite = self
            .community
            .filter(|community| offers_invites(&self.sync, *community))
            .map(|community| {
                let sync = self.sync.clone();
                Button::new("community-invite")
                    .ghost()
                    .in_a_bar(Icon::UserPlus, 18., 6.)
                    .accessibility_label(tr::invite_people())
                    .tooltip(tr::invite_people())
                    .on_click(move |_, window, cx| open_invites(&sync, community, window, cx))
                    .into_any_element()
            });
        let settings = self.community.map(|community| {
            let (sync, io) = (self.sync.clone(), self.io.clone());
            Button::new("community-settings")
                .ghost()
                .in_a_bar(Icon::Wrench, 18., 6.)
                .accessibility_label(tr::community_settings::open())
                .tooltip(tr::community_settings::open())
                .on_click(move |_, window, cx| open_settings(&sync, &io, community, window, cx))
                .into_any_element()
        });
        let bar = sidebar_bar(
            "community-heading",
            name.clone(),
            div().children(shown).when(
                self.community.is_none() && !bootstrapped(&self.sync),
                // As the list beneath it says what both wait for, this says nothing of its own.
                |heading| heading.child(waiting::skeleton().h(px(16.)).w(px(128.))),
            ),
            settings.into_iter().chain(invite),
            window,
            cx,
        );
        v_flex()
            .flex_none()
            .child(bar)
            .when(moderating, |header| {
                header.child(
                    crate::spoken::said(
                        "community-moderator-note",
                        tr::community_settings::moderator_note(),
                    )
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(tokens.line)
                    .bg(tokens.accent_soft)
                    .text_xs()
                    .text_color(tokens.accent_strong)
                    .test_support(),
                )
            })
            .into_any_element()
    }

    /// The open channel's glyph and name, how many of those who may view it are online, and, for
    /// a channel of messages, its search and its pins, or, for a voice channel whose call the
    /// user is in, sharing their screen; then the members button. The buttons are always whole:
    /// beside them the count goes where it does not fit, then the name is cut short. On a window
    /// showing one pane at a time it leads with the way back to the channel list, and is the page's
    /// heading, and a call is shared to from its bar alone.
    pub(super) fn channel_header(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tokens = cx.tokens();
        let channel = self.channel?;
        let (name, ty, online, mark) = {
            let store = self.sync.store();
            let held = store.channel(channel)?;
            let mark = channel_mark(&store, held.plugin_type.as_deref());
            (
                held.name.clone(),
                held.ty,
                store.channel_online(channel),
                mark,
            )
        };
        let kind = glyph_kind(ty);
        let one_pane = !crate::layout::medium_window(window);
        let members = self.members_button(window, cx);
        let glyph = match kind {
            // The character itself, in the name's own weight.
            GlyphKind::Text => div().child("#").into_any_element(),
            GlyphKind::Voice => Icon::SpeakerHigh.sized(16.).into_any_element(),
            GlyphKind::Plugin => glyph(mark).sized(18.).into_any_element(),
            GlyphKind::Other => Icon::CircleDashed.sized(16.).into_any_element(),
        };
        // The sides give way once the buttons need their room.
        let side = || div().w_4().flex_shrink_1().min_w_0();
        let heading = div()
            .id("channel-heading")
            .test_support()
            .role(Role::Heading)
            .aria_level(crate::layout::pane_heading_level(window))
            .aria_label(name.clone())
            .flex_row_dir(cx)
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(div().flex_none().text_color(tokens.ink_faint).child(glyph))
            .child(div().min_w_0().truncate().child(name.clone()));
        let online = online.map(|count| {
            div()
                .id("channel-online")
                .test_support()
                .flex_row_dir(cx)
                .flex_none()
                .items_center()
                .gap(px(6.))
                .text_sm()
                .text_color(tokens.ink_muted)
                .child(div().size(px(10.)).rounded_full().bg(tokens.online))
                .child(tr::channel_online(count))
        });
        let buttons = div()
            .id("channel-buttons")
            .test_support()
            .flex_row_dir(cx)
            .flex_none()
            .items_center()
            .gap_2()
            .ps(px(8.), cx)
            // A call's or a plugin's channel holds no messages to pin.
            .when(kind == GlyphKind::Text, |buttons| {
                buttons
                    .child(crate::search::button(
                        &self.sync,
                        &self.sources,
                        &self.io,
                        &self.navigate,
                        crate::search::Opened {
                            channel,
                            name: name.clone(),
                            community: self.community,
                        },
                    ))
                    .child(crate::pins::button(&self.pins, channel, &name))
            })
            .map(|buttons| {
                #[cfg(calls)]
                if kind == GlyphKind::Voice
                    && !one_pane
                    && self.calls.read(cx).channel() == Some(channel)
                    && let Some(share) = crate::calls::bar::share_button(&self.calls, cx)
                {
                    return buttons.child(share);
                }
                buttons
            })
            .child(members);
        Some(
            div()
                .id("channel-header")
                .test_support()
                .flex_row_dir(cx)
                .flex_none()
                .min_h(head_height(window))
                .items_center()
                .py_3()
                .border_b_1()
                .border_color(tokens.line)
                .child(side())
                .when(one_pane, |header| {
                    header.child(div().flex_none().pe(px(8.), cx).child(self.back_button(cx)))
                })
                .child(
                    // One line, with room for the count beside the whole name or for the name
                    // alone: the count that does not fit wraps to a line that is not shown.
                    div()
                        .id("channel-title")
                        .test_support()
                        .flex_row_dir(cx)
                        .flex_wrap()
                        .flex_1()
                        .min_w_0()
                        .h(rems(1.5))
                        .overflow_hidden()
                        .items_center()
                        .content_start()
                        .gap_x_3()
                        .child(heading)
                        .children(online),
                )
                .child(buttons)
                .child(side())
                .into_any_element(),
        )
    }
}
