//! The foot of the sidebar (`SidebarFooter.tsx`): the caller's picture with their status over
//! it, their name, and their custom status, which open the menu to choose what to show of their
//! presence, from a press or a right click; then Edit profile and Settings.

use super::Home;
use crate::avatar::{AvatarSize, avatar};
use crate::foot::foot_height;
use crate::icons::Icon;
use crate::named_menu::{NamedContextMenu as _, NamedDropdownMenu as _};
use crate::presence;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::presence::status_name;
use aspen_client_core::profile::status_line;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

impl Home {
    /// The user bar, as tall as a channel's foot beside it at rest ([`foot_height`]).
    pub(super) fn footer(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let me = self.home_sync.store().me().cloned();
        let presence_menu = me.map(|me| {
            let name = shown_name(&me).to_owned();
            let status = me.online_status;
            let line = me.status.as_ref().map(status_line);
            let (sync, io, sources) = (
                self.home_sync.clone(),
                self.io.clone(),
                self.sources.clone(),
            );
            let menu_name = tr::presence::change(status_name(status));
            let (menu_sync, menu_io, menu_sources) = (sync.clone(), io.clone(), sources.clone());
            let trigger = Button::new("presence-menu")
                .ghost()
                .flex_1()
                .min_w_0()
                .h_auto()
                .p_1()
                .accessibility_label(menu_name.clone())
                .child(
                    div()
                        .flex_row_dir(cx)
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .relative()
                                .flex_none()
                                .child(avatar(&name, me.icon, AvatarSize::Lg, &sync, cx))
                                .child(presence::dot(status, true, tokens.surface_raised, cx)),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .items_start()
                                .child(
                                    div()
                                        .w_full()
                                        .text_base()
                                        .font_weight(FontWeight::MEDIUM)
                                        .truncate()
                                        .child(name),
                                )
                                .children(line.map(|line| {
                                    div()
                                        .w_full()
                                        .text_sm()
                                        .text_color(tokens.ink_muted)
                                        .truncate()
                                        .child(line)
                                })),
                        ),
                )
                .named_menu(menu_name.clone(), move |popup, window, cx| {
                    presence::menu(popup, &menu_sync, &menu_sources, &menu_io, window, cx)
                })
                .anchor(Anchor::BottomLeft);
            // A right click on the caller's own name opens the same menu.
            div()
                .id("presence-menu-holder")
                .flex_1()
                .min_w_0()
                .child(trigger)
                .named_context_menu(menu_name, move |popup, window, cx| {
                    presence::menu(popup, &sync, &sources, &io, window, cx)
                })
        });
        let (edit_sync, edit_io) = (self.home_sync.clone(), self.io.clone());
        let (settings_sync, settings_io) = (self.home_sync.clone(), self.io.clone());
        #[cfg(calls)]
        let settings_calls = self.home_calls.clone();
        let deployments = self.deployments.clone();
        let accounts = self.accounts.clone();
        div()
            .flex_row_dir(cx)
            .flex_none()
            .min_h(foot_height(window))
            .items_center()
            .py_3()
            .ps(px(8.), cx)
            .pe(px(20.), cx)
            .gap_2()
            .border_t_1()
            .border_color(tokens.line)
            .map(|bar| match presence_menu {
                Some(menu) => bar.child(menu),
                None => bar.child(div().flex_1().p_1().text_base().child("…")),
            })
            .child(
                Button::new("edit-profile")
                    .ghost()
                    .icon(Icon::PencilSimple)
                    .accessibility_label(tr::profile::edit())
                    .tooltip(tr::profile::edit())
                    .on_click(move |_, window, cx| {
                        crate::edit_profile::open(&edit_sync, &edit_io, window, cx)
                    }),
            )
            .child(
                Button::new("open-settings")
                    .ghost()
                    .icon(Icon::Gear)
                    .accessibility_label(tr::settings::title())
                    .tooltip(tr::settings::title())
                    .on_click(move |_, window, cx| {
                        crate::settings::open(
                            &settings_sync,
                            &settings_io,
                            &deployments,
                            &accounts,
                            #[cfg(calls)]
                            &settings_calls,
                            window,
                            cx,
                        )
                    }),
            )
            .into_any_element()
    }
}
