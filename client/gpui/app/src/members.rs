//! The member list (`MemberList.tsx`): who is in a community, in the groups
//! `core::member_groups` makes, each member a row showing their card. Beside the channel on a
//! large window, as a pane (`home`), and below that in a drawer over it.

use crate::avatar::{AvatarSize, avatar};
use crate::fonts::Tracking as _;
use crate::icons::Icon;
use crate::manage::colors::name_color;
use crate::profile_card::{self, Place};
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::identity::shown_name;
use aspen_client_core::member_groups::{Heading, member_groups};
use aspen_client_core::presence::shows_connected;
use aspen_client_core::profile::status_line;
use aspen_client_core::store::Topic;
use aspen_client_core::sync::{MemberSampleShown, Sync};
use aspen_wire::CommunityId;
use aspen_wire::message_enum::User;
use gpui_kit::component::{Icon as KitIcon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// One community's member list, its groups headed at `level`: a level below whatever titles the
/// list.
pub struct MemberList {
    sync: Sync,
    community: CommunityId,
    level: usize,
    _shown: MemberSampleShown,
}

impl MemberList {
    pub fn new(sync: Sync, community: CommunityId, level: usize) -> MemberList {
        MemberList {
            _shown: sync.show_member_sample(community),
            sync,
            community,
            level,
        }
    }

    /// Whether this lists the members of `community` of `sync`'s deployment.
    pub fn shows(&self, sync: &Sync, community: CommunityId) -> bool {
        self.community == community && self.sync.is(sync)
    }

    /// The store changed: the list follows its members, their roles and nicknames, and who is
    /// blocked.
    pub fn changed(&mut self, topics: &[Topic], cx: &mut Context<Self>) {
        let community = self.community;
        if topics.iter().any(|topic| {
            matches!(topic, Topic::Blocks | Topic::Block(_))
                || *topic == Topic::Members(community)
                || *topic == Topic::Roles(community)
                || *topic == Topic::Nicknames(community)
        }) {
            cx.notify();
        }
    }
}

impl Render for MemberList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (sync, community, level) = (&self.sync, self.community, self.level);
        let store = sync.store();
        let members = store.members(community);
        let roles = store.roles(community);
        let name = |user: &User| {
            store
                .nickname(community, user.id)
                .map_or_else(|| shown_name(user).to_owned(), str::to_owned)
        };
        let groups = member_groups(
            &members,
            &roles,
            |user| store.member_roles(community, user).unwrap_or_default(),
            name,
            i18n::collate,
        );
        let tokens = cx.tokens();
        v_flex().w_full().children(groups.into_iter().map(|group| {
            let count = group.members.len();
            let (key, heading) = match group.heading {
                Heading::Role(role) => (
                    role.id.0.to_string(),
                    tr::role_group(role.name.as_str(), count as f64),
                ),
                Heading::Online => ("online".to_owned(), tr::online_group(count as f64)),
                Heading::Offline => ("offline".to_owned(), tr::offline_group(count as f64)),
            };
            v_flex()
                .id(SharedString::from(format!("member-group-{key}")))
                .mb_3()
                .child(
                    div()
                        .id(SharedString::from(format!("member-heading-{key}")))
                        .role(Role::Heading)
                        .aria_level(level)
                        .aria_label(heading.clone())
                        .px_2()
                        .pb_1()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .tracking_wide()
                        .text_color(tokens.ink_faint)
                        .child(heading.to_uppercase())
                        .test_support(),
                )
                .child(
                    v_flex()
                        .id(SharedString::from(format!("member-list-{key}")))
                        .role(Role::List)
                        .gap(px(2.))
                        .children(
                            group
                                .members
                                .into_iter()
                                .map(|user| row(sync, community, user, &name(user), cx)),
                        ),
                )
        }))
    }
}

/// `user`'s row: their picture with their status, their name in their colour (plain while they
/// are offline, since the row is dimmed and a dimmed colour would not read), Bot beside it for a
/// bot, what they are up to beneath, and a mark when the reader blocked them, here or on another
/// deployment the account uses (`RecordStore::silenced`, as `MemberList.tsx` reads `useBlocked`).
fn row(sync: &Sync, community: CommunityId, user: &User, name: &str, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    let offline = !shows_connected(user.online_status);
    let blocked = sync.store().silenced(user.id);
    let color = name_color(sync, user.id, Some(community), cx).filter(|_| !offline);
    let place = Place {
        community: Some(community),
        channel: None,
    };
    div()
        .id(SharedString::from(format!("member-item-{}", user.id.0)))
        .role(Role::ListItem)
        .when(offline, |item| item.opacity(0.6))
        .child(
            profile_card::row_button(
                SharedString::from(format!("member-{}", user.id.0)),
                sync,
                user.id,
                name,
                place,
            )
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .hover(|row| row.bg(tokens.surface_hover))
            .focus_visible(|row| row.bg(tokens.surface_hover))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(avatar(name, user.icon, AvatarSize::Md, sync, cx))
                    .child(crate::presence::dot(
                        user.online_status,
                        false,
                        tokens.surface_raised,
                        cx,
                    )),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .when_some(color, |name, color| name.text_color(color))
                                    .child(name.to_owned()),
                            )
                            .when(user.bot, |line| {
                                line.child(profile_card::badge(
                                    SharedString::from(format!("member-bot-{}", user.id.0)),
                                    tr::bots::badge(),
                                    cx,
                                ))
                            }),
                    )
                    .when_some(user.status.as_ref(), |lines, status| {
                        lines.child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(tokens.ink_muted)
                                .child(status_line(status)),
                        )
                    }),
            )
            .when(blocked, |row| {
                row.child(
                    div()
                        .id(SharedString::from(format!("member-blocked-{}", user.id.0)))
                        .flex_none()
                        .role(Role::Image)
                        .aria_label(tr::blocking::blocked())
                        .child(
                            KitIcon::new(Icon::Prohibit)
                                .size(px(14.))
                                .text_color(tokens.ink_faint),
                        )
                        .test_support(),
                )
            }),
        )
        .into_any_element()
}
