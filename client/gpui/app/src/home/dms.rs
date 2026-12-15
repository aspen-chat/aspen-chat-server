//! The caller's DMs and group DMs (`DmLayout.tsx`, `DmHeader.tsx`): their entry at the head of
//! the rail, marked as a community is; in place of a community's channels, the DMs, the most
//! recently active first, with a way to start one and, while the deployment has older ones than
//! it listed, to read the next page; and over a DM open, its people's names, with a group's
//! ways to add people and to leave.
//!
//! A DM's row is marked as a channel's is, and its menu offers marking it unread and copying its
//! link, and blocking or unblocking the other person of a one-to-one DM or leaving a group. Each
//! name over a DM open shows that person's profile card.

use super::Home;
use super::marks::{mention_badge, mute_bell, unread_dot};
use super::rail::{corner_badge, ring};
use super::rows::{RowKey, row_key};
use crate::avatar::{AvatarSize, avatar};
use crate::blocking::{confirm_block, set_blocked};
use crate::failure::say_failure;
use crate::icons::{Icon, Weight};
use crate::people_picker::{self, Choosing};
use crate::profile_card::{self, Place};
use crate::theme::ActiveTokens as _;
use aspen_client_core::channel_list::{ChannelRow, RailMarks, dm_row, place_label};
use aspen_client_core::dms::{dm_title_of, other_recipients};
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::notify_rules::{UnreadPlace, is_dm};
use aspen_client_core::route::Destination;
use aspen_client_core::sync::{Status, Sync};
use aspen_wire::channel::ChannelType;
use aspen_wire::{ChannelId, UserId};
use futures::FutureExt as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::v_flex;
use gpui_kit::component::{Disableable as _, Icon as KitIcon, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// What a row shows of its DM.
struct ListedDm {
    id: ChannelId,
    title: String,
    group: bool,
    /// The other person of a one-to-one DM.
    other: Option<UserId>,
    row: ChannelRow,
    current: bool,
}

fn row_key_of(channel: ChannelId) -> String {
    format!("dm-{}", channel.0)
}

/// How many people may be chosen to join a DM of `held` people, the caller among them; none
/// until the deployment has said how many a group holds.
fn room_for(sync: &Sync, held: usize) -> usize {
    sync.client().known_limits().map_or(0, |limits| {
        (limits.dm_recipients as usize).saturating_sub(held)
    })
}

impl Home {
    /// Shows the DMs in place of a community's channels, with none open until one is chosen.
    /// The DMs shown are the home's.
    pub(super) fn choose_dms(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let closed = self.close_admin();
        if self.dms
            && self.shown.is_none()
            && self.missing.is_none()
            && self.personal.is_none()
            && !closed
        {
            return;
        }
        self.show_deployment(None, window, cx);
        self.dms = true;
        self.open(None, window, cx);
        cx.notify();
    }

    /// The rail's entry for the DMs, above the communities, marked as a community is for what
    /// is unread in them.
    pub(super) fn dms_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let marks = {
            let store = self.sync.store();
            RailMarks::read(&store, store.do_not_disturb()).of(&store, UnreadPlace::Dms)
        };
        let current = self.dms && self.personal.is_none() && self.admin.is_none();
        round_entry(
            RoundEntry {
                id: "rail-dms",
                label: place_label(&tr::dms::label(), marks),
                tooltip: tr::dms::label(),
                icon: Icon::ChatsTeardrop,
                current,
                unread: marks.unread,
                badge: marks.tags,
                focus: self.dms_focus.clone(),
            },
            cx.listener(|home, _: &(), window, cx| home.choose_dms(window, cx)),
            window,
            cx,
        )
    }

    /// The rail's first entry, above the DMs': the activity feed, and the saved messages beside
    /// it, ringed while either is open.
    pub(super) fn personal_entry(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = self.personal.is_some() && self.admin.is_none();
        round_entry(
            RoundEntry {
                id: "rail-activity",
                label: tr::activity::open(),
                tooltip: tr::activity::open(),
                icon: Icon::Tray,
                current,
                unread: false,
                badge: 0,
                focus: self.personal_focus.clone(),
            },
            cx.listener(|home, _: &(), window, cx| home.go(Destination::Activity, window, cx)),
            window,
            cx,
        )
    }

    /// "Direct messages", heading the DMs, with the button that starts one.
    pub(super) fn dms_header(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let title = self.sidebar_title();
        div()
            .flex_row_dir(cx)
            .flex_none()
            .min_h(super::header::head_height(window))
            .items_center()
            .gap_2()
            .py_2()
            .ps(px(16.), cx)
            .pe(px(16.), cx)
            .border_b_1()
            .border_color(tokens.line)
            .child(
                div()
                    .id("dms-heading")
                    .role(Role::Heading)
                    .aria_level(1)
                    .aria_label(title.clone())
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                Button::new("dms-new")
                    .ghost()
                    .small()
                    .icon(Icon::NotePencil)
                    .accessibility_label(tr::dms::new_message())
                    .tooltip(tr::dms::new_message())
                    .on_click(cx.listener(|home, _, window, cx| home.new_message(window, cx))),
            )
            .into_any_element()
    }

    /// Asks whom to message, then opens the DM with them: their one-to-one DM for one person,
    /// a new group for more.
    fn new_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let home = cx.entity().downgrade();
        let sync = self.sync.clone();
        let opening = sync.clone();
        let choosing = Choosing {
            heading: tr::dms::new_message(),
            above: None,
            confirm_label: tr::dms::start(),
            pending_label: tr::dms::starting(),
            exclude: Vec::new(),
            max: room_for(&sync, 1),
            confirm: Rc::new(move |people, window, cx| {
                let (sync, home) = (opening.clone(), home.clone());
                let mut cx = window.to_async(cx);
                async move {
                    let dm = sync.open_dm(people).await?;
                    let _ = home.update_in(&mut cx, |home, window, cx| {
                        home.dms = true;
                        home.open(Some(dm.id), window, cx);
                    });
                    Ok(())
                }
                .boxed_local()
            }),
        };
        people_picker::open(choosing, &sync, window, cx);
    }

    /// The DMs, the most recently active first, and the way to the older ones.
    pub(super) fn dms_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let listed: Vec<ListedDm> = {
            let store = self.sync.store();
            let me = store.my_user_id();
            store
                .dms()
                .into_iter()
                .map(|dm| {
                    let current = self.channel == Some(dm.id);
                    let group = dm.ty == ChannelType::GroupDm;
                    ListedDm {
                        id: dm.id,
                        title: dm_title_of(&store, dm),
                        group,
                        other: if group {
                            None
                        } else {
                            other_recipients(dm, me).first().copied()
                        },
                        row: dm_row(&store, dm, current),
                        current,
                    }
                })
                .collect()
        };
        let complete = self.sync.store().dms_complete();
        let loading = listed.is_empty() && self.sync.status() == Status::Bootstrapping;
        let keys: Vec<String> = listed.iter().map(|dm| row_key_of(dm.id)).collect();
        self.list.rows.retain(&keys);
        let current = listed
            .iter()
            .find(|dm| dm.current)
            .map(|dm| row_key_of(dm.id));
        let stop = self
            .list
            .rows
            .stop(&keys, current.as_deref(), window)
            .map(str::to_owned);
        let count = listed.len();
        let rows: Vec<AnyElement> = listed
            .iter()
            .enumerate()
            .map(|(at, dm)| {
                let key = row_key_of(dm.id);
                let focus = self
                    .list
                    .rows
                    .handle(&key, stop.as_deref() == Some(key.as_str()), cx);
                self.dm_row(dm, at, count, &focus, window, cx)
            })
            .collect();
        let older = (!complete).then(|| {
            let loading = self.older_dms.is_some();
            Button::new("dms-older")
                .ghost()
                .small()
                .w_full()
                .label(if loading {
                    tr::dms::loading_older()
                } else {
                    tr::dms::older()
                })
                .disabled(loading)
                .on_click(cx.listener(|home, _, window, cx| home.load_older_dms(window, cx)))
        });
        v_flex()
            .id("dms")
            .role(Role::Navigation)
            .aria_label(tr::dms::label())
            .flex_1()
            .min_h_0()
            .px_2()
            .py_2()
            .gap(px(2.))
            .overflow_y_scroll()
            .when(loading, |list| {
                list.children((0..6).map(|_| Skeleton::new().h(px(40.)).w_full().rounded_md()))
            })
            .child(
                v_flex()
                    .id("dm-rows")
                    .role(Role::ListBox)
                    .aria_label(tr::dms::label())
                    .gap(px(2.))
                    .on_key_down(cx.listener(move |home, event: &KeyDownEvent, window, cx| {
                        let Some(focused) = home.list.rows.focused(window) else {
                            return;
                        };
                        let Some(at) = keys.iter().position(|key| *key == focused) else {
                            return;
                        };
                        match row_key(&event.keystroke, at, keys.len()) {
                            Some(RowKey::Focus(to)) => home.list.rows.focus(&keys[to], window, cx),
                            // DMs keep the order of their latest messages.
                            Some(RowKey::Move(_)) | None => return,
                        }
                        cx.stop_propagation();
                    }))
                    .children(rows),
            )
            .children(older)
            .into_any_element()
    }

    fn load_older_dms(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.older_dms.is_some() {
            return;
        }
        let sync = self.sync.clone();
        self.older_dms = Some(cx.spawn_in(window, async move |home, cx| {
            let read = sync.load_more_dms().await;
            let _ = home.update_in(cx, |home, window, cx| {
                home.older_dms = None;
                if let Err(error) = read {
                    say_failure(&home.sync, &error, window, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn dm_row(
        &mut self,
        dm: &ListedDm,
        at: usize,
        count: usize,
        focus: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let id = dm.id;
        let key = row_key_of(id);
        let row_group: SharedString = format!("channel-{key}").into();
        let focused = focus.contains_focused(window, cx);
        let ChannelRow {
            marked,
            dimmed,
            mute,
            tags,
            accessible_name,
        } = &dm.row;
        let picture = if dm.group {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(32.))
                .rounded_full()
                .bg(tokens.surface_sunken)
                .text_color(tokens.ink_muted)
                .child(KitIcon::new(Icon::UsersThree).size(px(16.)))
                .into_any_element()
        } else {
            let (name, icon) = {
                let store = self.sync.store();
                let user = dm.other.and_then(|other| store.user(other));
                (
                    user.map_or_else(|| dm.title.clone(), |user| shown_name(user).to_owned()),
                    user.and_then(|user| user.icon),
                )
            };
            avatar(&name, icon, AvatarSize::Md, &self.sync, cx)
        };
        // A call under way in it (`DmLayout.tsx`'s `calling`).
        let calling = !self.sync.store().channel_voice(id).participants.is_empty();
        let bell = mute
            .as_ref()
            .map(|mute| mute_bell(format!("{key}-muted"), self.mute_text(mute).into(), cx));
        let menu_button = self.options_button(
            key.clone(),
            &dm.title,
            row_group.clone(),
            focused,
            self.dm_menu(dm, cx),
            cx,
        );
        let row =
            div()
                .flex_row_dir(cx)
                .id(ElementId::Name(format!("channel-{key}").into()))
                .relative()
                .items_center()
                .gap_2()
                .rounded_md()
                .px_2()
                .py(px(6.))
                .cursor_pointer()
                .text_sm()
                .text_color(tokens.ink_muted)
                .when(*marked, |row| {
                    row.border_1()
                        .border_color(tokens.accent)
                        .bg(Hsla::from(tokens.accent).opacity(0.2))
                        .text_color(tokens.ink)
                })
                .when(*dimmed, |row| row.text_color(tokens.ink_faint))
                .when(dm.current, |row| {
                    row.bg(tokens.surface_hover)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.ink)
                })
                .test_support()
                .group(row_group)
                .track_focus(focus)
                .role(Role::ListBoxOption)
                .aria_label(accessible_name.clone())
                .aria_selected(dm.current)
                .aria_position_in_set(at + 1)
                .aria_size_of_set(count)
                .hover(|style| style.bg(tokens.surface_hover).text_color(tokens.ink))
                .focus_visible(|style| {
                    style
                        .border_1()
                        .border_color(Hsla::from(tokens.accent).opacity(0.5))
                })
                .on_click(cx.listener(move |home, _: &ClickEvent, window, cx| {
                    home.open(Some(id), window, cx)
                }))
                .child(picture)
                .child(div().flex_1().min_w_0().truncate().child(dm.title.clone()))
                .children(mention_badge(i64::from(*tags), cx))
                .when(calling, |row| {
                    row.child(
                        div()
                            .id(ElementId::Name(format!("{key}-calling").into()))
                            .test_support()
                            .role(Role::Image)
                            .aria_label(tr::voice::call_under_way())
                            .flex_none()
                            .text_color(tokens.online)
                            .child(KitIcon::new(Icon::Phone.weight(Weight::Fill)).size(px(14.))),
                    )
                })
                .children(bell)
                .child(menu_button);
        super::with_menu(
            format!("channel-{key}"),
            tr::mute::options(&dm.title),
            row,
            self.dm_menu(dm, cx),
        )
    }

    /// A DM's menu: the channel's items, then blocking or unblocking the other person of a
    /// one-to-one DM, or leaving a group.
    fn dm_menu(
        &self,
        dm: &ListedDm,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let channel_items = self.channel_menu(dm.id, &dm.title, ChannelType::Dm, cx);
        let sync = self.sync.clone();
        let (id, other, group, title) = (dm.id, dm.other, dm.group, dm.title.clone());
        let home = cx.entity().downgrade();
        move |popup, window, cx| {
            let popup = channel_items(popup, window, cx);
            if group {
                let home = home.clone();
                return popup.separator().item(
                    PopupMenuItem::new(tr::dms::leave())
                        .icon(Icon::SignOut)
                        .on_click(move |_, window, cx| {
                            let _ = home.update(cx, |home, cx| home.confirm_leave(id, window, cx));
                        }),
                );
            }
            let Some(other) = other else {
                return popup;
            };
            let blocked = sync.store().blocked(other);
            let sync = sync.clone();
            let title = title.clone();
            popup.separator().item(
                PopupMenuItem::new(if blocked {
                    tr::blocking::unblock()
                } else {
                    tr::blocking::block()
                })
                .icon(Icon::Prohibit)
                .on_click(move |_, window, cx| {
                    if blocked {
                        set_blocked(&sync, other, false, window, cx);
                    } else {
                        confirm_block(&sync, other, &title, window, cx);
                    }
                }),
            )
        }
    }

    /// Asks whether to leave the group DM `channel`, and leaves it when the caller agrees. Its
    /// event takes it from the store, and the DMs then show none open.
    fn confirm_leave(&mut self, channel: ChannelId, window: &mut Window, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let sync = sync.clone();
            dialog
                .confirm()
                .title(tr::dms::leave_heading())
                .description(tr::dms::leave_hint())
                .ok_text(tr::dms::leave())
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(tr::cancel())
                .on_ok(move |_, window, cx| {
                    let sync = sync.clone();
                    window
                        .spawn(cx, async move |cx| {
                            if let Err(error) = sync.leave_dm(channel).await {
                                let _ =
                                    cx.update(|window, cx| say_failure(&sync, &error, window, cx));
                            }
                        })
                        .detach();
                    true
                })
        });
    }

    /// Asks whom to add to the group DM `channel`, then adds them one by one.
    fn add_people(&mut self, channel: ChannelId, window: &mut Window, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        let recipients = sync
            .store()
            .channel(channel)
            .map(|dm| dm.recipients.clone())
            .unwrap_or_default();
        let adding = sync.clone();
        let choosing = Choosing {
            heading: tr::dms::add_people(),
            above: None,
            confirm_label: tr::dms::add(),
            pending_label: tr::dms::adding(),
            max: room_for(&sync, recipients.len()),
            exclude: recipients,
            confirm: Rc::new(move |people, _, _| {
                let sync = adding.clone();
                async move {
                    for person in people {
                        sync.add_dm_recipient(channel, person).await?;
                    }
                    Ok(())
                }
                .boxed_local()
            }),
        };
        people_picker::open(choosing, &sync, window, cx);
    }

    /// The bar over the DM open: its people's names, and a group's ways to add people and to
    /// leave.
    pub(super) fn dm_header(
        &self,
        channel: ChannelId,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tokens = cx.tokens();
        let (title, group, people) = {
            let store = self.sync.store();
            let dm = store.channel(channel).filter(|dm| is_dm(dm))?;
            let people: Vec<(UserId, Option<String>)> = other_recipients(dm, store.my_user_id())
                .into_iter()
                .map(|user| {
                    (
                        user,
                        store.user(user).map(|held| shown_name(held).to_owned()),
                    )
                })
                .collect();
            (
                dm_title_of(&store, dm),
                dm.ty == ChannelType::GroupDm,
                people,
            )
        };
        let place = Place {
            community: None,
            channel: Some(channel),
        };
        // The other people's names, in the order they joined, each showing their card
        // (`PeopleNames`); one not yet held is named as the title names them.
        let names = if people.is_empty() {
            div().min_w_0().truncate().child(title.clone())
        } else {
            let mut names = div()
                .flex()
                .flex_row()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap();
            for (at, (user, name)) in people.into_iter().enumerate() {
                if at > 0 {
                    names = names.child(", ");
                }
                names = match name {
                    Some(name) => names.child(profile_card::name_button(
                        ("dm-person", at),
                        &self.sync,
                        user,
                        name,
                        place,
                    )),
                    None => names.child(tr::unknown_user()),
                };
            }
            names
        };
        let glyph = if group { Icon::UsersThree } else { Icon::At };
        Some(
            div()
                .flex_row_dir(cx)
                .flex_none()
                .min_h(super::header::head_height(window))
                .items_center()
                .gap_2()
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(tokens.line)
                .child(
                    div()
                        .id("channel-heading")
                        .role(Role::Heading)
                        .aria_level(2)
                        .aria_label(title.clone())
                        .flex_row_dir(cx)
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(
                            KitIcon::new(glyph)
                                .size(px(16.))
                                .flex_none()
                                .text_color(tokens.ink_faint),
                        )
                        .child(names),
                )
                .children(self.dm_call_button(channel, cx))
                .child(crate::search::button(
                    &self.sync,
                    &self.io,
                    &self.navigate,
                    crate::search::Opened {
                        channel,
                        name: title.clone(),
                        community: None,
                    },
                ))
                .child(crate::pins::button(&self.pins, channel, &title))
                .when(group, |header| {
                    header
                        .child(
                            Button::new("dm-add-people")
                                .ghost()
                                .small()
                                .icon(Icon::UserPlus)
                                .accessibility_label(tr::dms::add_people())
                                .tooltip(tr::dms::add_people())
                                .on_click(cx.listener(move |home, _, window, cx| {
                                    home.add_people(channel, window, cx)
                                })),
                        )
                        .child(
                            Button::new("dm-leave")
                                .ghost()
                                .small()
                                .icon(Icon::SignOut)
                                .accessibility_label(tr::dms::leave())
                                .tooltip(tr::dms::leave())
                                .on_click(cx.listener(move |home, _, window, cx| {
                                    home.confirm_leave(channel, window, cx)
                                })),
                        )
                })
                .into_any_element(),
        )
    }

    /// The DM header's call button (`DmCallButton`): Start a call, or Join the call while one is
    /// under way, for anyone with Join voice in it (a block between the two people of a
    /// one-to-one DM leaves neither), and nothing while the user is in this DM's call or joining
    /// it.
    fn dm_call_button(&self, channel: ChannelId, cx: &Context<Self>) -> Option<AnyElement> {
        #[cfg(calls)]
        {
            if !crate::calls::may_join(&self.sync, channel)
                || self.calls.read(cx).channel() == Some(channel)
            {
                return None;
            }
            let label = if self
                .sync
                .store()
                .channel_voice(channel)
                .participants
                .is_empty()
            {
                tr::voice::start_call()
            } else {
                tr::voice::join_call()
            };
            let calls = self.calls.clone();
            Some(
                Button::new("dm-call")
                    .ghost()
                    .small()
                    .icon(Icon::Phone)
                    .accessibility_label(label.clone())
                    .tooltip(label)
                    .on_click(move |_, _, cx| calls.update(cx, |calls, cx| calls.join(channel, cx)))
                    .into_any_element(),
            )
        }
        #[cfg(not(calls))]
        {
            let _ = (channel, cx);
            None
        }
    }

    /// What the DMs show with none open: how to start one, and that there are none yet when
    /// there are none (`DmIndex`).
    pub(super) fn dms_index(&self, cx: &App) -> AnyElement {
        let tokens = cx.tokens();
        let none =
            self.sync.store().dms().is_empty() && self.sync.status() != Status::Bootstrapping;
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_1()
            .p_6()
            .text_color(tokens.ink_muted)
            .when(none, |index| {
                index.child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.ink)
                        .child(tr::dms::empty()),
                )
            })
            .child(div().text_sm().child(tr::dms::empty_hint()))
            .into_any_element()
    }
}

/// What a round entry of the rail shows.
pub(super) struct RoundEntry {
    pub id: &'static str,
    pub label: String,
    pub tooltip: String,
    pub icon: Icon,
    /// Whether what it opens is shown, which rings it.
    pub current: bool,
    /// Whether to dot it as unread.
    pub unread: bool,
    /// The count in its corner, none at zero: the unread messages tagging the reader, or the
    /// report cases awaiting review.
    pub badge: i64,
    pub focus: FocusHandle,
}

/// One of the rail's round entries to a page of its own (`railLinkClass`): the activity feed,
/// the DMs, and the dashboard. A link, pressed by a click, Enter, or Space, its icon in the
/// accent while hovered or while what it opens is shown, which rings it too.
pub(super) fn round_entry(
    entry: RoundEntry,
    on_press: impl Fn(&(), &mut Window, &mut App) + 'static,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    let RoundEntry {
        id,
        label,
        tooltip,
        icon,
        current,
        unread,
        badge,
        focus,
    } = entry;
    let focused = focus.is_focused(window) && window.last_input_was_keyboard();
    let tooltip: SharedString = tooltip.into();
    let on_press = std::rc::Rc::new(on_press);
    let keyed = on_press.clone();
    div()
        .id(id)
        .relative()
        .flex()
        .justify_center()
        .w(px(56.))
        .py_1()
        .cursor_pointer()
        .track_focus(&focus)
        .test_support()
        .role(Role::Link)
        .aria_label(label)
        .aria_selected(current)
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .on_click(move |_: &ClickEvent, window, cx| on_press(&(), window, cx))
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                keyed(&(), window, cx);
                cx.stop_propagation();
            }
        })
        .child(
            div()
                .relative()
                .flex_none()
                .when(unread, |tile| tile.child(unread_dot(cx)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(48.))
                        .rounded_full()
                        .bg(tokens.surface_raised)
                        .map(|tile| {
                            if current {
                                tile.text_color(tokens.accent)
                            } else {
                                tile.text_color(tokens.ink_muted)
                                    .hover(|tile| tile.text_color(tokens.accent))
                            }
                        })
                        .child(KitIcon::new(icon).size(px(22.))),
                )
                .children(ring(current, focused, false, true, tokens.accent))
                .children(corner_badge(badge, cx)),
        )
        .into_any_element()
}
