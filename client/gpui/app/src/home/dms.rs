//! The caller's DMs and group DMs (`DmLayout.tsx`, `DmHeader.tsx`): their entry at the head of
//! the rail, marked as a community is for what is unread in them on any deployment; in place of
//! a community's channels, the DMs of every deployment the account uses in one list, the most
//! recently active first (`merge_dms`), with a way to start one on a deployment chosen among
//! them and, while any has older ones than it listed, to read the next page of each; and over a
//! DM open, its people's names, with a group's ways to add people and to leave.
//!
//! A DM's row is marked as a channel's is, and names its deployment under its title when that is
//! not the home; pressing it shows that deployment with the DM open. Its menu acts on its own
//! deployment: marking it unread and copying its link, and blocking or unblocking the other
//! person of a one-to-one DM or leaving a group. Each name over a DM open shows that person's
//! profile card.

use super::marks::{mention_badge, mute_bell, unread_dot};
use super::rail::{corner_badge, ring};
use super::rows::{RowKey, row_key};
use super::{Home, Source};
use crate::avatar::{AvatarSize, avatar};
use crate::copy_id::{self, IdThing};
use crate::failure::say_failure;
use crate::icons::{Icon, Weight};
use crate::people_picker::{self, Choosing, Host};
use crate::person_chip::{name_on_the_way, on_the_way};
use crate::person_menu;
use crate::profile_card::{self, Place};
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_core::channel_list::{ChannelRow, PlaceMarks, RailMarks, dm_row, place_label};
use aspen_client_core::dms::{dm_title_of, merge_dms, other_recipients};
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::notify_rules::{UnreadPlace, is_dm};
use aspen_client_core::route::Destination;
use aspen_client_core::sync::{Status, Sync};
use aspen_wire::channel::ChannelType;
use aspen_wire::{ChannelId, UserId};
use futures::FutureExt as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::v_flex;
use gpui_kit::component::{Disableable as _, Icon as KitIcon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

/// What a row shows of its DM.
struct ListedDm {
    /// The deployment that holds it, `None` for the home.
    domain: Option<String>,
    sync: Sync,
    id: ChannelId,
    title: String,
    group: bool,
    /// The other person of a one-to-one DM.
    other: Option<UserId>,
    row: ChannelRow,
    current: bool,
}

/// The row's key, which names its deployment too: ids are each deployment's own.
fn row_key_of(domain: Option<&str>, channel: ChannelId) -> String {
    match domain {
        None => format!("dm-{}", channel.0),
        Some(domain) => format!("dm-{domain}-{}", channel.0),
    }
}

/// Asks whether to leave the group DM `channel` of the deployment `sync` is of, and leaves
/// it when the caller agrees. Its event takes it from the store; `leaving` is the home's
/// `leaving_dm`, so that the home, while the group is open there, shows the DMs with none open
/// rather than saying in its place that it is gone, as it does for one left elsewhere.
fn confirm_leave(
    sync: Sync,
    channel: ChannelId,
    leaving: Rc<Cell<Option<ChannelId>>>,
    window: &mut Window,
    cx: &mut App,
) {
    let work: crate::manage::Send<()> = Rc::new(move |sync: Sync, ()| {
        let leaving = leaving.clone();
        async move {
            leaving.set(Some(channel));
            let left = sync.leave_dm(channel).await;
            if left.is_err() && leaving.get() == Some(channel) {
                leaving.set(None);
            }
            left
        }
        .boxed_local()
    });
    let confirm = crate::confirm::Confirm::new(
        &sync,
        tr::dms::leave_hint().into(),
        tr::dms::leave().into(),
        None,
        work,
    );
    crate::confirm::open(tr::dms::leave_heading().into(), confirm, window, cx);
}

/// How many people may be chosen to join a DM of `held` people, the caller among them; none
/// until the deployment has said how many a group holds.
fn room_for(sync: &Sync, held: usize) -> usize {
    sync.client().known_limits().map_or(0, |limits| {
        (limits.dm_recipients as usize).saturating_sub(held)
    })
}

impl Home {
    /// Shows the DMs in place of a community's channels, with none open until one is chosen,
    /// over the home, as the DMs' route does.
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
    /// is unread in them on every deployment the account uses.
    pub(super) fn dms_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let hidden = self.marks_hidden();
        let marks =
            (self.sources)()
                .iter()
                .fold(Default::default(), |marks: PlaceMarks, source| {
                    let store = source.sync.store();
                    let here = RailMarks::read(&store, hidden).of(&store, UnreadPlace::Dms);
                    PlaceMarks {
                        unread: marks.unread || here.unread,
                        tags: marks.tags + here.tags,
                    }
                });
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
        let title = self.sidebar_title();
        let new = Button::new("dms-new")
            .ghost()
            .small()
            .icon(Icon::NotePencil)
            .accessibility_label(tr::dms::new_message())
            .tooltip(tr::dms::new_message())
            .on_click(cx.listener(|home, _, window, cx| home.new_message(window, cx)))
            .into_any_element();
        super::header::sidebar_bar(
            "dms-heading",
            title.clone(),
            div().truncate().child(title),
            [new],
            window,
            cx,
        )
        .into_any_element()
    }

    /// Asks whom to message, and on which deployment the account uses (the one shown unless
    /// another is chosen), then opens the DM with them there: their one-to-one DM for one
    /// person, a new group for more.
    fn new_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let home = cx.entity().downgrade();
        let hosts: Vec<Host> = (self.sources)()
            .into_iter()
            .map(|Source { domain, sync }| Host {
                max: room_for(&sync, 1),
                domain,
                sync,
            })
            .collect();
        let chosen = hosts
            .iter()
            .position(|host| host.domain == self.shown)
            .unwrap_or(0);
        let choosing = Choosing {
            heading: tr::dms::new_message(),
            above: None,
            confirm_label: tr::dms::start(),
            pending_label: tr::dms::starting(),
            exclude: Vec::new(),
            hosts,
            chosen,
            confirm: Rc::new(move |people, host, window, cx| {
                let (host, home) = (host.clone(), home.clone());
                let mut cx = window.to_async(cx);
                async move {
                    let dm = host.sync.open_dm(people).await?;
                    let _ = home.update_in(&mut cx, |home, window, cx| {
                        home.show_dm_at(host.domain.as_deref(), dm.id, window, cx)
                    });
                    Ok(())
                }
                .boxed_local()
            }),
        };
        people_picker::open(choosing, window, cx);
    }

    /// Shows the deployment named `domain` (`None` for the home) with its DM `dm` open among the
    /// DMs, as pressing the DM's row does.
    pub(super) fn show_dm_at(
        &mut self,
        domain: Option<&str>,
        dm: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.show_deployment(domain, window, cx) {
            return;
        }
        self.close_admin();
        self.personal = None;
        self.dms = true;
        self.open(Some(dm), window, cx);
        cx.notify();
    }

    /// Every deployment's DMs, the most recently active first, and the way to the older ones.
    pub(super) fn dms_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let sources = (self.sources)();
        let hidden = self.marks_hidden();
        let listed: Vec<ListedDm> = merge_dms(sources.iter().map(|source| {
            let store = source.sync.store();
            let me = store.my_user_id();
            store
                .dms()
                .into_iter()
                .map(|dm| {
                    let current = self.channel == Some(dm.id) && self.shown == source.domain;
                    let group = dm.ty == ChannelType::GroupDm;
                    let mut row = dm_row(&store, dm, current, hidden);
                    if let Some(domain) = &source.domain {
                        row.accessible_name =
                            tr::deployments::on_domain(&row.accessible_name, domain);
                    }
                    let listed = ListedDm {
                        domain: source.domain.clone(),
                        sync: source.sync.clone(),
                        id: dm.id,
                        title: dm_title_of(&store, dm),
                        group,
                        other: if group {
                            None
                        } else {
                            other_recipients(dm, me).first().copied()
                        },
                        row,
                        current,
                    };
                    (listed, store.dm_activity(dm.id))
                })
                .collect()
        }));
        let complete = sources
            .iter()
            .all(|source| source.sync.store().dms_complete());
        let loading = listed.is_empty() && self.home_sync.status() == Status::Bootstrapping;
        let keys: Vec<String> = listed
            .iter()
            .map(|dm| row_key_of(dm.domain.as_deref(), dm.id))
            .collect();
        self.list.rows.retain(&keys);
        let current = listed
            .iter()
            .find(|dm| dm.current)
            .map(|dm| row_key_of(dm.domain.as_deref(), dm.id));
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
                let key = row_key_of(dm.domain.as_deref(), dm.id);
                let focus = self
                    .list
                    .rows
                    .handle(&key, stop.as_deref() == Some(key.as_str()), cx);
                self.dm_row(dm, at, count, &focus, window, cx)
            })
            .collect();
        let older = (!complete).then(|| {
            let loading = self.older_dms.is_some();
            // The next page is read as the list's end is drawn in view, and again after each page
            // while it stays there (`OlderDms`), unless the last read failed.
            let on_sight = (!loading && !self.older_dms_failed).then(|| {
                let home = cx.entity().downgrade();
                canvas(
                    move |bounds, window, cx| {
                        if window.content_mask().bounds.intersects(&bounds) {
                            window.defer(cx, move |window, cx| {
                                let _ = home.update(cx, |home, cx| home.load_older_dms(window, cx));
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
            });
            div().relative().w_full().children(on_sight).child(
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
                    .on_click(cx.listener(|home, _, window, cx| {
                        home.older_dms_failed = false;
                        home.load_older_dms(window, cx)
                    })),
            )
        });
        v_flex()
            .id("dms")
            .test_support()
            .role(Role::Navigation)
            .aria_label(tr::dms::label())
            .flex_1()
            .min_h_0()
            .px_2()
            .py_2()
            .gap(px(2.))
            .overflow_y_scroll()
            .when(loading, |list| {
                list.child(waiting::rows(
                    "dms-loading",
                    tr::loading(),
                    6,
                    waiting::SMALL_PICTURE,
                ))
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
                        match row_key(&event.keystroke, at, keys.len(), false) {
                            Some(RowKey::Focus(to)) => home.list.rows.focus(&keys[to], window, cx),
                            // DMs keep the order of their latest messages, and none is picked up.
                            Some(RowKey::Move(_) | RowKey::PutDown) | None => return,
                        }
                        cx.stop_propagation();
                    }))
                    .children(rows),
            )
            .children(older)
            .into_any_element()
    }

    /// Reads the next page of DMs of every deployment with older ones than it listed, saying
    /// which failed of those that did.
    fn load_older_dms(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.older_dms.is_some() {
            return;
        }
        let syncs: Vec<Sync> = (self.sources)()
            .into_iter()
            .map(|source| source.sync)
            .filter(|sync| !sync.store().dms_complete())
            .collect();
        self.older_dms = Some(cx.spawn_in(window, async move |home, cx| {
            let reads =
                futures::future::join_all(syncs.iter().map(|sync| sync.load_more_dms())).await;
            let _ = home.update_in(cx, |home, window, cx| {
                home.older_dms = None;
                for (sync, read) in syncs.iter().zip(reads) {
                    if let Err(error) = read {
                        home.older_dms_failed = true;
                        say_failure(sync, &error, window, cx);
                    }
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
        let (id, domain) = (dm.id, dm.domain.clone());
        let key = row_key_of(domain.as_deref(), id);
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
                let store = dm.sync.store();
                let user = dm.other.and_then(|other| store.user(other));
                (
                    user.map_or_else(|| dm.title.clone(), |user| shown_name(user).to_owned()),
                    user.and_then(|user| user.icon),
                )
            };
            avatar(&name, icon, AvatarSize::Md, &dm.sync, cx)
        };
        // A call under way in it (`DmLayout.tsx`'s `calling`).
        let calling = !dm.sync.store().channel_voice(id).participants.is_empty();
        let bell = mute
            .as_ref()
            .map(|mute| mute_bell(format!("{key}-muted"), self.mute_text(mute).into(), cx));
        let menu_button = self.options_button(
            key.clone(),
            &dm.title,
            row_group.clone(),
            focused,
            self.dm_menu(dm),
            cx,
        );
        // The row of the one-to-one DM already open shows the other person's card at its end
        // rather than going where the reader is, so an unwanted conversation is a press away
        // from a block (`DmRow`). The row's bounds are those it was last painted at.
        let card = dm.other.filter(|_| dm.current && !dm.group);
        let placed = Rc::new(Cell::new(Bounds::default()));
        let anchor = placed.clone();
        let card_sync = dm.sync.clone();
        let label = match card {
            Some(_) => tr::profile::show(accessible_name),
            None => accessible_name.clone(),
        };
        let row = div()
            .flex_row_dir(cx)
            .id(ElementId::Name(format!("channel-{key}").into()))
            .relative()
            .when(card.is_some(), |row| {
                row.child(
                    canvas(move |bounds, _, _| placed.set(bounds), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                )
            })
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
            .aria_label(label)
            .aria_selected(dm.current)
            .aria_position_in_set(at + 1)
            .aria_size_of_set(count)
            .hover(|style| style.bg(tokens.surface_hover).text_color(tokens.ink))
            .focus_visible(|style| {
                style
                    .border_1()
                    .border_color(Hsla::from(tokens.accent).opacity(0.5))
            })
            .on_click(
                cx.listener(move |home, _: &ClickEvent, window, cx| match card {
                    Some(other) => {
                        let place = Place {
                            community: None,
                            channel: Some(id),
                        };
                        profile_card::open_beside_row(
                            &card_sync,
                            other,
                            place,
                            anchor.get(),
                            window,
                            cx,
                        )
                    }
                    None => home.show_dm_at(domain.as_deref(), id, window, cx),
                }),
            )
            .child(picture)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(dm.title.clone()))
                    .children(dm.domain.clone().map(|domain| {
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(tokens.ink_faint)
                            .child(domain)
                    })),
            )
            .child(mention_badge(
                SharedString::from(format!("tags-{key}")),
                i64::from(*tags),
                cx,
            ))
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
            self.dm_menu(dm),
        )
    }

    /// A DM's menu. A group's is the channel's items, with leaving it among them; a one-to-one
    /// DM's is the other person's menu with the channel's items first, parted by a rule, as the
    /// web client's `ChannelMenu` holds them inside their `UserMenu`.
    fn dm_menu(
        &self,
        dm: &ListedDm,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let actions =
            super::channels::channel_actions(&dm.sync, &self.io, dm.id, &dm.title, ChannelType::Dm);
        let (sync, leaving) = (dm.sync.clone(), self.leaving_dm.clone());
        let (id, other, group) = (dm.id, dm.other, dm.group);
        move |popup, window, cx| {
            let popup = actions(popup, window, cx);
            if group {
                let (leaving_sync, leaving) = (sync.clone(), leaving.clone());
                let popup = popup.separator().item(
                    PopupMenuItem::new(tr::dms::leave())
                        .icon(Icon::SignOut)
                        .on_click(move |_, window, cx| {
                            confirm_leave(leaving_sync.clone(), id, leaving.clone(), window, cx);
                        }),
                );
                return copy_id::menu_item(popup, &sync, id.0, IdThing::Dm);
            }
            let popup = copy_id::menu_item(popup, &sync, id.0, IdThing::Dm);
            let Some(other) = other else {
                return popup;
            };
            let place = Place {
                community: None,
                channel: Some(id),
            };
            person_menu::items(popup.separator(), &sync, other, place, true, window, cx)
        }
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
            hosts: Host::only(&sync, room_for(&sync, recipients.len())),
            exclude: recipients,
            chosen: 0,
            confirm: Rc::new(move |people, _, _, _| {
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
        people_picker::open(choosing, window, cx);
    }

    /// The bar over the DM open: its people's names, and a group's ways to add people and to
    /// leave; on a window showing one pane at a time, led by the way back to the DMs.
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
                    None if on_the_way(user, &self.sync.store()) => {
                        names.child(name_on_the_way(("dm-person-loading", at)))
                    }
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
                .when(!crate::layout::medium_window(window), |header| {
                    header.child(self.back_button(cx))
                })
                .child(
                    div()
                        .id("channel-heading")
                        .role(Role::Heading)
                        .aria_level(crate::layout::pane_heading_level(window))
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
                    &self.sources,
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
                                    let leaving = home.leaving_dm.clone();
                                    confirm_leave(home.sync.clone(), channel, leaving, window, cx)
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
        let none = (self.sources)()
            .iter()
            .all(|source| source.sync.store().dms().is_empty())
            && self.home_sync.status() != Status::Bootstrapping;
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
    let entry = div()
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
        .aria_selected(current);
    #[expect(
        clippy::disallowed_methods,
        reason = "the DMs' name adds the marks drawn on the entry, which its tooltip leaves to the \
                  eye, as the TypeScript client's `placeLabel` does"
    )]
    let entry = entry
        .aria_label(label)
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx));
    entry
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
                .child(corner_badge("tags", badge, cx)),
        )
        .into_any_element()
}
