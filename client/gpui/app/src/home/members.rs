//! Where the member list is shown (`ChannelSidebarLayout` in `CommunityScreen.tsx`): on a large
//! window, a pane at the end of the row the reader sizes, shown and hidden by the channel
//! header's members button; below that, a drawer over the channel at the inline end, which the
//! button opens.

use super::Home;
use crate::icons::Icon;
use crate::layout::IconButton as _;
use crate::members::MemberList;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::layout::large_screen;
use aspen_client_core::store::Topic;
use aspen_wire::CommunityId;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Placement, WindowExt as _, v_flex};
use gpui_kit::*;

/// How wide the drawer is: 20rem, or the window less 3rem when that is narrower
/// (`w-[min(20rem,100%_-_3rem)]`).
pub(super) fn drawer_width(window: &Window) -> Pixels {
    let rem = window.rem_size();
    (rem * 20.).min(window.viewport_size().width - rem * 3.)
}

/// Whether the window is large (`useMediaQuery(LARGE_SCREEN)`), where the member list fits
/// beside the channel.
pub(crate) fn large_window(window: &Window) -> bool {
    let viewport = window.viewport_size();
    let rem = f32::from(window.rem_size());
    let fine_pointer = !crate::layout::touch_only();
    large_screen(
        f32::from(viewport.width) / rem,
        f32::from(viewport.height) / rem,
        fine_pointer,
    )
}

impl Home {
    /// The community whose members are listed beside or over what is shown: the one open, held,
    /// while its channels are shown (not the DMs, a personal page, or the dashboard).
    pub(super) fn member_community(&self) -> Option<CommunityId> {
        if self.dms || self.personal.is_some() || self.admin.is_some() {
            return None;
        }
        self.community
            .filter(|community| self.sync.store().community(*community).is_some())
    }

    /// The store changed: the member lists shown follow it.
    pub(super) fn members_changed(&self, topics: &[Topic], cx: &mut Context<Self>) {
        for list in self.members.iter().chain(&self.members_drawer) {
            list.update(cx, |list, cx| list.changed(topics, cx));
        }
    }

    /// The list for `community`, made anew when it is of another community or deployment.
    fn list_of(
        held: &mut Option<Entity<MemberList>>,
        home: &Home,
        community: CommunityId,
        level: usize,
        cx: &mut Context<Self>,
    ) -> Entity<MemberList> {
        if let Some(list) = held
            && list.read(cx).shows(&home.sync, community)
        {
            return list.clone();
        }
        let sync = home.sync.clone();
        let list = cx.new(|_| MemberList::new(sync, community, level));
        *held = Some(list.clone());
        list
    }

    /// The member list's pane, on a large window while it is open: its title for assistive
    /// technology, the list, which scrolls within the pane, and the pane's edge toward the
    /// channel.
    pub(super) fn members_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let community = self
            .member_community()
            .filter(|_| self.members_open && large_window(window));
        let Some(community) = community else {
            self.members = None;
            return None;
        };
        let mut held = self.members.take();
        let list = Self::list_of(&mut held, self, community, 3, cx);
        self.members = held;
        let tokens = cx.tokens();
        let edge = self.members_pane.edge(
            tr::layout::member_list(),
            &self.sync,
            |home: &mut Home| &mut home.members_pane,
            window,
            cx,
        );
        // The pane slides in from the inline end as it opens (`MemberList`).
        let pane = v_flex()
            .id("member-pane")
            .role(Role::Complementary)
            .aria_label(tr::members_label())
            .relative()
            .w(px(self.members_pane.width(&self.sync)))
            .h_full()
            .flex_none()
            .bg(tokens.surface_raised)
            .border_s(px(1.), cx)
            .border_color(tokens.line)
            // The pane's title, heard and not seen, heads its groups as the drawer's title
            // does: a landmark is named by the heading it opens with.
            .child(
                div()
                    .id("member-pane-heading")
                    .test_support()
                    .role(Role::Heading)
                    .aria_level(2)
                    .aria_label(tr::members_label())
                    .absolute()
                    .size_0(),
            )
            .child(
                div()
                    .id("member-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .py_3()
                    .child(list),
            )
            .child(edge);
        Some(
            crate::motion::appear(
                "member-pane-appearing",
                crate::motion::Appear::FromEnd,
                pane,
                cx,
            )
            .into_any_element(),
        )
    }

    /// Whether the member list shows: its pane on a large window, its drawer on a smaller one.
    fn members_shown(&self, window: &Window) -> bool {
        if large_window(window) {
            self.members_open
        } else {
            self.members_drawer.is_some()
        }
    }

    /// The channel header's members button, showing and hiding the list.
    pub(super) fn members_button(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let shown = self.members_shown(window);
        let label = if shown {
            tr::hide_members()
        } else {
            tr::show_members()
        };
        Button::new("members-toggle")
            .ghost()
            .in_a_bar(
                match shown {
                    true => Icon::ArrowSquareRight.along_text(),
                    false => Icon::User.into(),
                },
                20.,
                4.,
            )
            .accessibility_label(label.clone())
            .tooltip(label)
            .on_click(cx.listener(|home, _, window, cx| home.toggle_members(window, cx)))
            .into_any_element()
    }

    fn toggle_members(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if large_window(window) {
            self.members_open = !self.members_open;
        } else if self.members_drawer.is_some() {
            window.close_sheet(cx);
            self.members_drawer = None;
        } else if let Some(community) = self.member_community() {
            self.open_members_drawer(community, window, cx);
        }
        cx.notify();
    }

    pub(super) fn open_members_drawer(
        &mut self,
        community: CommunityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut held = None;
        let list = Self::list_of(&mut held, self, community, 3, cx);
        self.members_drawer = held;
        let home = cx.entity().downgrade();
        let width = drawer_width(window);
        window.open_sheet_at(Placement::Right, cx, move |sheet, _, _| {
            let (home, swiped) = (home.clone(), home.clone());
            sheet
                .on_scroll(move |event, window, cx| {
                    let _ = swiped.update(cx, |home, cx| home.swiped_drawer(event, window, cx));
                })
                .title(tr::members_label())
                .size(width)
                .on_close(move |_, _, cx| {
                    let _ = home.update(cx, |home, cx| {
                        home.members_drawer = None;
                        cx.notify();
                    });
                })
                .child(
                    div()
                        .id("member-drawer-list")
                        .size_full()
                        .overflow_y_scroll()
                        .px_2()
                        .pb_3()
                        .child(list.clone()),
                )
        });
    }

    /// Puts the drawer away where it has no place: on a window grown large, where the list is a
    /// pane, or once no community's channels are shown.
    pub(super) fn settle_members_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.members_drawer.is_none() {
            return;
        }
        let shows = !large_window(window)
            && self.channel.is_some()
            && self.member_community().is_some_and(|community| {
                self.members_drawer
                    .as_ref()
                    .is_some_and(|list| list.read(cx).shows(&self.sync, community))
            });
        if !shows {
            self.members_drawer = None;
            window.close_sheet(cx);
        }
    }
}
