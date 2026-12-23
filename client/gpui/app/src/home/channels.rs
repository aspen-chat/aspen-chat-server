//! The channels of the community shown (`ChannelSidebar.tsx`): its top-level channels, then
//! each category's under a heading that folds it away and back for the caller on all their
//! devices. Folded, a category still lists the channel open, unread ones not muted, and voice
//! channels with someone in the call. A channel unread is marked with the accent's outline, a
//! muted one is dimmed and carries a bell, and a badge counts the unread messages that tag the
//! reader (`aspen_client_core::channel_list::channel_row`).
//!
//! Each group is a list: the arrow keys move among its rows, and someone who may manage
//! channels moves the row focused with Alt and an arrow ([`step_channel`]), or drags a row
//! within its group or into another, which takes the group's category. A folded category's
//! channels are placed among all of them, shown or not. A channel's menu and a category's open
//! from a right click or their options buttons.

use super::marks::{mention_badge, mute_bell};
use super::rows::{RowKey, Rows, drag_handle, row_key};
use super::{CarriedRow as _, Home, with_menu};
use crate::copy_id::{self, IdThing};
use crate::failure::say_failure;
use crate::fonts::Tracking as _;
use crate::icons::{Icon, Weight};
use crate::joining::bootstrapped;
use crate::layout::IconButton as _;
use crate::manage::menus::{self, LevelOf};
use crate::motion::{self, Appear, Glides, Unfolding};
use crate::named_menu::NamedDropdownMenu as _;
use crate::plugins::glyph;
use crate::theme::ActiveTokens as _;
use crate::unread::mark_unread;
use crate::waiting;
use aspen_client_core::channel_list::{
    Arranged, ChannelRow, GlyphKind, channel_row, glyph_kind, group_channels, mute_text,
    step_channel, visible_channels,
};
use aspen_client_core::i18n::tr;
use aspen_client_core::plugins::{PluginMark, channel_mark};
use aspen_client_core::reorder::{Side, insert, reorder};
use aspen_client_core::store::{MuteInForce, RecordStore};
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_client_markup::links::channel_url;
use aspen_wire::channel::ChannelType;
use aspen_wire::permissions::Permissions;
use aspen_wire::{CategoryId, ChannelId, CommunityId};
use gpui_kit::base::{LayoutDirection, LogicalStyledExt as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Icon as KitIcon, WindowExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct ListState {
    pub(super) rows: Rows,
    /// Where a channel held over the list would land.
    drop_at: Option<ChannelDrop>,
    /// The row or heading whose menu is open from its options button.
    pub(super) menu_open: Option<String>,
    /// Each group's rows, which glide to new places as its order changes.
    glides: HashMap<Option<CategoryId>, Glides>,
    /// Each category's channels its unfolding revealed, which drop into place.
    unfolding: HashMap<CategoryId, Unfolding<ChannelId>>,
}

/// Where a channel held over the list would land: in a group, by one of its channels or, held
/// over an empty group, at its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChannelDrop {
    group: Option<CategoryId>,
    by: Option<(ChannelId, Side)>,
}

/// What a channel's row is dragged by.
#[derive(Clone)]
pub(super) struct ChannelDrag {
    channel: ChannelId,
}

/// What a row shows of its channel.
struct Listed {
    id: ChannelId,
    name: String,
    ty: ChannelType,
    /// The glyph of a plugin's kind of channel.
    mark: PluginMark,
    row: ChannelRow,
    current: bool,
}

struct Heading {
    id: CategoryId,
    name: String,
    collapsed: bool,
    mute: Option<MuteInForce>,
}

struct Group {
    /// `None` for the community's top-level channels.
    heading: Option<Heading>,
    /// Every channel of the group, in order, those folded away among them.
    all: Vec<ChannelId>,
    shown: Vec<Listed>,
    /// The top level beside categories, which says nothing when it is empty.
    quiet: bool,
}

impl Group {
    fn category(&self) -> Option<CategoryId> {
        self.heading.as_ref().map(|heading| heading.id)
    }

    fn folded(&self) -> bool {
        self.heading
            .as_ref()
            .is_some_and(|heading| heading.collapsed)
    }
}

fn row_key_of(channel: ChannelId) -> String {
    channel.0.to_string()
}

fn heading_key(category: CategoryId) -> String {
    format!("category-{}", category.0)
}

/// The community's groups of channels, every channel in order and those each shows; `hidden`
/// as [`channel_row`] takes it.
fn groups(
    store: &RecordStore,
    community: CommunityId,
    open: Option<ChannelId>,
    hidden: bool,
) -> Vec<Group> {
    let channels = store.channels(community);
    let categories = store.categories(community);
    let grouped = group_channels(&channels, &categories);
    let listed = |channel: &aspen_wire::message_enum::Channel| Listed {
        id: channel.id,
        name: channel.name.clone(),
        ty: channel.ty,
        mark: channel_mark(store, channel.plugin_type.as_deref()),
        row: channel_row(store, channel, open == Some(channel.id), hidden),
        current: open == Some(channel.id),
    };
    let mut groups = vec![Group {
        heading: None,
        all: grouped.top_level.iter().map(|channel| channel.id).collect(),
        shown: grouped
            .top_level
            .iter()
            .map(|channel| listed(channel))
            .collect(),
        quiet: !grouped.categories.is_empty(),
    }];
    for (category, inside) in &grouped.categories {
        let collapsed = store.collapsed(category.id);
        let shown = visible_channels(inside, collapsed, open, |channel| {
            store.shown_when_collapsed(channel)
        });
        groups.push(Group {
            heading: Some(Heading {
                id: category.id,
                name: category.name.clone(),
                collapsed,
                mute: store.category_mute(category.id).map(|mute| MuteInForce {
                    until: mute.until,
                    category: None,
                }),
            }),
            all: inside.iter().map(|channel| channel.id).collect(),
            shown: shown.iter().map(|channel| listed(channel)).collect(),
            quiet: false,
        });
    }
    groups
}

impl Home {
    /// Whether the reader's do not disturb is on, which hides what is unread and every tag in
    /// the lists and on the rail, on every deployment, by the home's answer.
    pub(super) fn marks_hidden(&self) -> bool {
        self.home_sync.store().do_not_disturb()
    }

    fn may_arrange(&self) -> bool {
        self.community.is_some_and(|community| {
            self.sync
                .store()
                .access(community)
                .is_some_and(|access| access.has(Permissions::MANAGE_CHANNELS))
        })
    }

    fn arrange(&mut self, arranged: Arranged, window: &mut Window, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |_, cx| {
            if let Err(error) = sync
                .arrange_channels(&arranged.ordered, arranged.parent_category)
                .await
            {
                let _ = cx.update(|window, cx| say_failure(&sync, &error, window, cx));
            }
        })
        .detach();
    }

    fn channel_dropped(&mut self, dragged: ChannelId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drop) = self.list.drop_at.take() else {
            return;
        };
        let Some(community) = self.community else {
            return;
        };
        let all = groups(
            &self.sync.store(),
            community,
            self.channel,
            self.marks_hidden(),
        )
        .into_iter()
        .find(|group| group.category() == drop.group)
        .map(|group| group.all);
        let Some(all) = all else {
            return;
        };
        let ordered = match drop.by {
            Some((target, side)) if all.contains(&dragged) => {
                reorder(&all, &[dragged], &target, side)
            }
            Some((target, side)) => insert(&all, &[dragged], &target, side),
            None => all
                .iter()
                .copied()
                .filter(|channel| *channel != dragged)
                .chain([dragged])
                .collect(),
        };
        self.arrange(
            Arranged {
                ordered,
                parent_category: drop.group,
            },
            window,
            cx,
        );
    }

    fn channels_key_down(
        &mut self,
        keys: &[String],
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((at, within)) =
            self.list
                .rows
                .focus_in(keys.iter().map(String::as_str), window, cx)
        else {
            return;
        };
        let focused = &keys[at];
        let carrying = self.list.rows.carrying(window);
        match row_key(&event.keystroke, at, keys.len(), carrying, within) {
            Some(RowKey::Focus(to)) => self.list.rows.focus(&keys[to], window, cx),
            Some(RowKey::PutDown) => self.list.rows.put_down(cx),
            Some(RowKey::Move(step)) => {
                let Some(community) = self.community else {
                    return;
                };
                if !self.may_arrange() {
                    return;
                }
                let all: Vec<(Option<CategoryId>, Vec<ChannelId>)> = groups(
                    &self.sync.store(),
                    community,
                    self.channel,
                    self.marks_hidden(),
                )
                .into_iter()
                .map(|group| (group.category(), group.all))
                .collect();
                let channel = all
                    .iter()
                    .flat_map(|(_, channels)| channels)
                    .find(|channel| row_key_of(**channel) == *focused)
                    .copied();
                if let Some(arranged) =
                    channel.and_then(|channel| step_channel(&all, channel, step))
                {
                    self.arrange(arranged, window, cx);
                    self.list.rows.moved(step, cx);
                }
            }
            None => return,
        }
        cx.stop_propagation();
    }

    fn set_collapsed(
        &mut self,
        category: CategoryId,
        collapsed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |_, cx| {
            if let Err(error) = sync.set_category_collapsed(category, collapsed).await {
                let _ = cx.update(|window, cx| say_failure(&sync, &error, window, cx));
            }
        })
        .detach();
    }

    /// A channel's menu. A voice channel's begins with Leave while the user is in its call, or
    /// else, for someone with Join voice, Join the call and Join muted, each opening it as
    /// pressing it does; then [`channel_items`].
    pub(super) fn channel_menu(
        &self,
        channel: ChannelId,
        name: &str,
        ty: ChannelType,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        #[cfg(calls)]
        let (home, calls, sync) = (
            cx.entity().downgrade(),
            self.calls.clone(),
            self.sync.clone(),
        );
        #[cfg(not(calls))]
        let _ = cx;
        let items = channel_items(&self.sync, &self.io, channel, name, ty);
        move |popup, window, cx| {
            #[cfg(calls)]
            let popup = popup.when(ty == ChannelType::Voice, |popup| {
                crate::calls::voice_channel_items(popup, &sync, &calls, &home, channel, cx)
            });
            items(popup, window, cx)
        }
    }

    /// A category's menu: fold it away or back, as its heading does, or every category of the
    /// community at once; and mark its channels read, while one is unread.
    fn category_menu(
        &self,
        category: CategoryId,
        name: &str,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let sync = self.sync.clone();
        let io = self.io.clone();
        let opened = self.opened.clone();
        let label = tr::mute::options(name);
        let community = self.community;
        let name = name.to_owned();
        move |popup, window, cx| {
            let (collapsed, channels, unread) = {
                let store = sync.store();
                let channels: Vec<ChannelId> = community
                    .map(|community| {
                        store
                            .channels(community)
                            .iter()
                            .filter(|channel| channel.parent_category == Some(category))
                            .map(|channel| channel.id)
                            .collect()
                    })
                    .unwrap_or_default();
                let unread = channels.iter().any(|channel| store.unread(*channel));
                (store.collapsed(category), channels, unread)
            };
            let (fold, all_in, all_out, read) =
                (sync.clone(), sync.clone(), sync.clone(), sync.clone());
            let every = move |sync: Sync, collapsed: bool| {
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let Some(community) = community else {
                        return;
                    };
                    let sync = sync.clone();
                    window
                        .spawn(cx, async move |cx| {
                            if let Err(error) = sync
                                .set_all_categories_collapsed(community, collapsed)
                                .await
                            {
                                let _ =
                                    cx.update(|window, cx| say_failure(&sync, &error, window, cx));
                            }
                        })
                        .detach();
                }
            };
            popup
                .accessibility_label(label.clone())
                .item(
                    PopupMenuItem::new(if collapsed {
                        tr::context_menu::expand_category()
                    } else {
                        tr::context_menu::collapse_category()
                    })
                    .icon(caret(collapsed, cx))
                    .on_click(move |_, window, cx| {
                        let sync = fold.clone();
                        window
                            .spawn(cx, async move |cx| {
                                if let Err(error) =
                                    sync.set_category_collapsed(category, !collapsed).await
                                {
                                    let _ = cx.update(|window, cx| {
                                        say_failure(&sync, &error, window, cx)
                                    });
                                }
                            })
                            .detach();
                    }),
                )
                .item(
                    PopupMenuItem::new(tr::context_menu::collapse_all())
                        .icon(Icon::ArrowsInLineVertical)
                        .on_click(every(all_in, true)),
                )
                .item(
                    PopupMenuItem::new(tr::context_menu::expand_all())
                        .icon(Icon::ArrowsOutLineVertical)
                        .on_click(every(all_out, false)),
                )
                .when(unread, |popup| {
                    popup.item(
                        PopupMenuItem::new(tr::context_menu::mark_read())
                            .icon(Icon::CheckCircle)
                            .on_click(move |_, window, cx| {
                                let (sync, channels) = (read.clone(), channels.clone());
                                window
                                    .spawn(cx, async move |cx| {
                                        if let Err(error) = sync.mark_channels_read(&channels).await
                                        {
                                            let _ = cx.update(|window, cx| {
                                                say_failure(&sync, &error, window, cx)
                                            });
                                        }
                                    })
                                    .detach();
                            }),
                    )
                })
                .map(|popup| menus::category_mute(popup, &sync, &io, category, window, cx))
                .when_some(community, |popup, community| {
                    menus::notifications(
                        popup,
                        &sync,
                        LevelOf::Category(category, community),
                        window,
                        cx,
                    )
                    .map(|popup| {
                        menus::category_management(
                            popup,
                            &sync,
                            community,
                            category,
                            &name,
                            opened.clone(),
                        )
                    })
                })
                .map(|popup| copy_id::menu_item(popup, &sync, category.0, IdThing::Category))
        }
    }

    /// The button that opens a row's or a heading's menu, for the keyboard, where there is no
    /// right click, opening below it at its start, and on one pane below it at its end. It shows
    /// while the pointer is over what it belongs to, while it or that has the keyboard's focus,
    /// and while its menu is open, and at all times on a touch screen.
    pub(super) fn options_button(
        &self,
        id: String,
        name: &str,
        group: SharedString,
        shown: bool,
        menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = tr::mute::options(name);
        let shown = shown
            || self.list.menu_open.as_deref() == Some(id.as_str())
            || crate::layout::touch_only();
        let home = cx.entity().downgrade();
        Button::new(ElementId::Name(format!("options-{id}").into()))
            .ghost()
            .around(Icon::DotsThreeVertical, 14., 2.)
            .text_color(cx.tokens().ink_faint)
            .accessibility_label(label.clone())
            .tooltip(label.clone())
            .when(!shown, |button| button.opacity(0.))
            .group_hover(group, |style| style.opacity(1.))
            .named_menu(label, menu)
            // As the TypeScript client's `ChannelMenu` places it: beside the button, or on one
            // pane below it at its end ("bottom end"), its top end the corner it hangs by.
            .anchor(Anchor::TopRight)
            .beside_panes()
            .on_open_change(move |open, _, cx| {
                let (open, id) = (*open, id.clone());
                let _ = home.update(cx, |home, cx| {
                    home.list.menu_open = open.then_some(id);
                    cx.notify();
                });
            })
            .into_any_element()
    }

    pub(super) fn channel_list(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.community.is_none() && !bootstrapped(&self.sync) {
            return waiting::channels("channels-loading").into_any_element();
        }
        let groups = match self.community {
            Some(community) => groups(
                &self.sync.store(),
                community,
                self.channel,
                self.marks_hidden(),
            ),
            None => Vec::new(),
        };
        let arrange = self.may_arrange();
        if !cx.has_active_drag() {
            self.list.drop_at = None;
        }
        let keys: Vec<String> = groups
            .iter()
            .flat_map(|group| {
                let heading = group
                    .heading
                    .as_ref()
                    .map(|heading| heading_key(heading.id));
                heading
                    .into_iter()
                    .chain(group.shown.iter().map(|listed| row_key_of(listed.id)))
            })
            .collect();
        self.list.rows.retain(&keys);
        let categories: Vec<Option<CategoryId>> = groups.iter().map(Group::category).collect();
        self.list
            .glides
            .retain(|category, _| categories.contains(category));
        self.list
            .unfolding
            .retain(|category, _| categories.contains(&Some(*category)));
        let drawn: Vec<AnyElement> = groups
            .into_iter()
            .map(|group| self.group(group, arrange, window, cx))
            .collect();
        v_flex()
            .id("channels")
            .role(Role::Navigation)
            .aria_label(tr::channels_label())
            .flex_1()
            .min_h_0()
            .px_2()
            .py_2()
            .overflow_y_scroll()
            .children(drawn)
            .children(self.community.and_then(|community| {
                crate::manage::add::add_button(&self.sync, community, self.opened.clone())
            }))
            .into_any_element()
    }

    fn group(
        &mut self,
        group: Group,
        arrange: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let category = group.category();
        let keys: Vec<String> = group
            .shown
            .iter()
            .map(|listed| row_key_of(listed.id))
            .collect();
        let current = group
            .shown
            .iter()
            .find(|listed| listed.current)
            .map(|listed| row_key_of(listed.id));
        let stop = self
            .list
            .rows
            .stop(&keys, current.as_deref(), window, cx)
            .map(str::to_owned);
        let label = match &group.heading {
            Some(heading) => tr::category_channels_label(&heading.name),
            None => tr::channels_label(),
        };
        let count = group.shown.len();
        let empty = count == 0 && !group.folded();
        let zone_lit = self
            .list
            .drop_at
            .is_some_and(|drop| drop.group == category && drop.by.is_none());
        let glides = self.list.glides.entry(category).or_default().clone();
        glides.order(keys.iter().cloned());
        if let Some(category) = category {
            self.list
                .unfolding
                .entry(category)
                .or_default()
                .note(group.folded(), group.shown.iter().map(|listed| listed.id));
        }
        let rows: Vec<AnyElement> = group
            .shown
            .iter()
            .enumerate()
            .map(|(at, listed)| {
                let key = row_key_of(listed.id);
                let focus = self
                    .list
                    .rows
                    .handle(&key, stop.as_deref() == Some(key.as_str()), cx);
                let row =
                    self.channel_row(listed, category, at, count, &focus, arrange, window, cx);
                let row = match self.call_participants(listed, cx) {
                    // Within the row's sides, 6 px beneath its line (`ChannelRow`'s wrap).
                    Some(participants) => v_flex()
                        .child(row)
                        .child(div().px_2().pt(px(2.)).pb_1().child(participants))
                        .into_any_element(),
                    None => row,
                };
                // The channels a category's unfolding revealed drop into place; the current
                // channel, shown while it was folded, has nowhere to drop from.
                let revealed = category
                    .is_some_and(|category| self.list.unfolding[&category].revealed(&listed.id));
                let row = if revealed && !listed.current {
                    motion::appear(
                        SharedString::from(format!("channel-drop-{key}")),
                        Appear::Drop,
                        row,
                        cx,
                    )
                    .into_any_element()
                } else {
                    row
                };
                glides.row(key, row).into_any_element()
            })
            .collect();
        let list_keys = keys.clone();
        let list = v_flex()
            .id(ElementId::Name(
                format!(
                    "channel-group-{}",
                    category.map(|c| c.0.to_string()).unwrap_or_default()
                )
                .into(),
            ))
            .role(Role::Group)
            .aria_label(label)
            .gap_0p5()
            // A row picked up takes its keys before the row does, so Enter and Space put it down
            // without also pressing it.
            .capture_key_down(cx.listener({
                let list_keys = list_keys.clone();
                move |home, event: &KeyDownEvent, window, cx| {
                    if home.list.rows.carrying(window) {
                        home.channels_key_down(&list_keys, event, window, cx)
                    }
                }
            }))
            .on_key_down(cx.listener(move |home, event: &KeyDownEvent, window, cx| {
                home.channels_key_down(&list_keys, event, window, cx)
            }))
            .children(rows)
            .when(empty && !group.quiet, |list| {
                list.child(
                    div()
                        .rounded_md()
                        .border_1()
                        .border_dashed()
                        .border_color(if zone_lit { tokens.accent } else { tokens.line })
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(tokens.ink_faint)
                        .child(tr::empty_channel_group()),
                )
            })
            .when(empty && group.quiet && arrange, |list| {
                list.child(
                    div()
                        .mx_2()
                        .h(px(6.))
                        .rounded_full()
                        .when(zone_lit, |strip| strip.bg(tokens.accent)),
                )
            })
            .when(arrange && empty, |list| {
                list.on_drag_move(cx.listener(
                    move |home, event: &DragMoveEvent<ChannelDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let at = Some(ChannelDrop {
                            group: category,
                            by: None,
                        });
                        if home.list.drop_at != at {
                            home.list.drop_at = at;
                            cx.notify();
                        }
                    },
                ))
                .on_drop(cx.listener(|home, drag: &ChannelDrag, window, cx| {
                    home.channel_dropped(drag.channel, window, cx)
                }))
            });
        match group.heading {
            None => list.into_any_element(),
            Some(heading) => v_flex()
                .mt_3()
                .child(self.heading(&heading, window, cx))
                .child(list)
                .into_any_element(),
        }
    }

    fn heading(
        &mut self,
        heading: &Heading,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let (category, collapsed) = (heading.id, heading.collapsed);
        let key = heading_key(category);
        let group: SharedString = key.clone().into();
        let focus = self.list.rows.handle(&key, true, cx);
        let focused = focus.contains_focused(window, cx);
        let bell = heading
            .mute
            .as_ref()
            .map(|mute| mute_bell(format!("{key}-muted"), self.mute_text(mute).into(), cx));
        let heading_element = h_flex_dir(cx)
            .id(ElementId::Name(format!("{key}-heading").into()))
            .items_center()
            .gap_1()
            .px_2()
            .pb_1()
            .test_support()
            .group(group.clone())
            .role(Role::Heading)
            .aria_level(2)
            .aria_label(heading.name.clone())
            .child(
                h_flex_dir(cx)
                    .id(ElementId::Name(key.clone().into()))
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .tracking_wide()
                    .text_color(tokens.ink_faint)
                    .test_support()
                    .track_focus(&focus)
                    .role(Role::Button)
                    .aria_label(heading.name.clone())
                    .aria_expanded(!collapsed)
                    .hover(|style| style.text_color(tokens.ink))
                    .focus_visible(|style| style.border_1().border_color(tokens.accent))
                    .on_click(cx.listener(move |home, _: &ClickEvent, window, cx| {
                        home.set_collapsed(category, !collapsed, window, cx)
                    }))
                    .child(
                        KitIcon::new(caret(collapsed, cx).weight(Weight::Bold))
                            .size(px(10.))
                            .flex_none(),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(heading.name.to_uppercase()),
                    ),
            )
            .children(bell)
            // Its controls are stops of Tab only while focus is on the heading or among them, as a
            // channel row's are.
            .child(
                h_flex_dir(cx)
                    .id(ElementId::Name(format!("{key}-controls").into()))
                    .items_center()
                    .gap_1()
                    .tab_stops_while_focused(&focus)
                    .children(self.category_access_button(
                        category,
                        &heading.name,
                        group.clone(),
                        focused,
                        tokens.ink_faint,
                    ))
                    .child(self.options_button(
                        key.clone(),
                        &heading.name,
                        group,
                        focused,
                        self.category_menu(category, &heading.name),
                        cx,
                    )),
            );
        with_menu(
            format!("{key}-heading"),
            tr::mute::options(&heading.name),
            heading_element,
            self.category_menu(category, &heading.name),
        )
    }

    /// The lock on a category's heading that opens who can use its channels
    /// (`CategoryAccessButton`), for holders of Manage categories; shown, as the heading's
    /// options are, while the heading is pointed at or holds the focus, and at all times on a
    /// touch screen.
    fn category_access_button(
        &self,
        category: CategoryId,
        name: &str,
        group: SharedString,
        shown: bool,
        ink: Rgba,
    ) -> Option<AnyElement> {
        let community = self.community?;
        let manages = self
            .sync
            .store()
            .access(community)
            .is_some_and(|access| access.has(Permissions::MANAGE_CATEGORIES));
        if !manages {
            return None;
        }
        let label = tr::access::category_heading(name);
        let sync = self.sync.clone();
        Some(
            Button::new(ElementId::Name(
                format!("access-category-{}", category.0).into(),
            ))
            .ghost()
            .around(Icon::LockSimple, 14., 2.)
            .text_color(ink)
            .accessibility_label(label.clone())
            .tooltip(label)
            .when(!(shown || crate::layout::touch_only()), |button| {
                button.opacity(0.)
            })
            .group_hover(group, |style| style.opacity(1.))
            .on_click(move |_, window, cx| {
                crate::manage::access::open_access(
                    &sync,
                    crate::manage::access::AccessTarget::Category(category),
                    community,
                    window,
                    cx,
                )
            })
            .into_any_element(),
        )
    }

    pub(super) fn mute_text(&self, mute: &MuteInForce) -> String {
        let io = self.io.clone();
        mute_text(mute, |at| io.local_time(at))
    }

    #[allow(clippy::too_many_arguments)]
    fn channel_row(
        &mut self,
        listed: &Listed,
        group: Option<CategoryId>,
        at: usize,
        count: usize,
        focus: &FocusHandle,
        arrange: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let id = listed.id;
        let key = row_key_of(id);
        let row_group: SharedString = format!("channel-{key}").into();
        let focused = focus.contains_focused(window, cx);
        let drop_by = self
            .list
            .drop_at
            .and_then(|drop| drop.by)
            .filter(|(over, _)| *over == id)
            .map(|(_, side)| side);
        let ChannelRow {
            marked,
            dimmed,
            mute,
            tags,
            accessible_name,
        } = &listed.row;
        let glyph = match glyph_kind(listed.ty) {
            GlyphKind::Text => KitIcon::new(Icon::Hash).text_color(tokens.ink_faint),
            GlyphKind::Voice => KitIcon::new(Icon::SpeakerHigh),
            GlyphKind::Plugin => KitIcon::new(glyph(listed.mark)).text_color(tokens.ink_faint),
            GlyphKind::Other => KitIcon::new(Icon::CircleDashed).text_color(tokens.ink_faint),
        }
        .size(px(16.))
        .flex_none();
        let bell = mute
            .as_ref()
            .map(|mute| mute_bell(format!("{key}-muted"), self.mute_text(mute).into(), cx));
        let menu_button = self.options_button(
            key.clone(),
            &listed.name,
            row_group.clone(),
            focused,
            self.channel_menu(id, &listed.name, listed.ty, cx),
            cx,
        );
        let handle = arrange.then(|| {
            let home = cx.entity().downgrade();
            let (name, carried) = (SharedString::from(listed.name.clone()), key.clone());
            drag_handle(
                ElementId::Name(format!("drag-{key}").into()),
                tr::drag_channel(&listed.name).into(),
                14.,
                Some(row_group.clone()),
                focused,
                cx,
                move |window, cx| {
                    let _ = home.update(cx, |home, cx| {
                        home.list.rows.pick_up(&carried, name.clone(), window, cx);
                    });
                },
            )
        });
        let label = h_flex_dir(cx)
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .when(*marked, |label| {
                label
                    .mx(px(-7.))
                    .my(px(-4.))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded_md()
                    .border_1()
                    .border_color(tokens.accent)
                    .bg(Hsla::from(tokens.accent).opacity(0.2))
                    .text_color(tokens.ink)
            })
            .when(*dimmed, |label| label.text_color(tokens.ink_faint))
            .child(glyph)
            .child(div().min_w_0().truncate().child(listed.name.clone()))
            .child(div().flex_1())
            .child(mention_badge(
                SharedString::from(format!("tags-{key}")),
                i64::from(*tags),
                cx,
            ))
            .children(bell)
            .child(menu_button)
            .children(handle);
        let line = drop_by.map(|side| {
            div()
                .absolute()
                .left_2()
                .right_2()
                .h(px(2.))
                .rounded_full()
                .bg(tokens.accent)
                .map(|line| match side {
                    Side::Before => line.top(px(-2.)),
                    Side::After | Side::On => line.bottom(px(-2.)),
                })
        });
        let row = h_flex_dir(cx)
            .id(ElementId::Name(format!("channel-{key}").into()))
            .relative()
            .items_center()
            .gap(px(6.))
            .rounded_md()
            .px_2()
            .py_1()
            .cursor_pointer()
            .text_color(tokens.ink_muted)
            // The current row keeps the muted ink until it is pointed at, as the TypeScript
            // client's does: its stylesheet puts `text-ink-muted` after the row's `text-ink`.
            .when(listed.current, |row| {
                row.bg(tokens.surface_hover).font_weight(FontWeight::MEDIUM)
            })
            .test_support()
            .group(row_group)
            .track_focus(focus)
            .tab_stops_while_focused(focus)
            .role(Role::Link)
            .aria_label(accessible_name.clone())
            .aria_selected(listed.current)
            .aria_position_in_set(at)
            .aria_size_of_set(count)
            .hover(|style| style.bg(tokens.surface_hover).text_color(tokens.ink))
            .focus_visible(|style| {
                style
                    .border_1()
                    .border_color(Hsla::from(tokens.accent).opacity(0.5))
            })
            .on_click(cx.listener(move |home, _: &ClickEvent, window, cx| {
                home.press_channel(id, window, cx)
            }))
            .child(label)
            .children(line)
            .when(arrange, |row| {
                row.carried_as(
                    ChannelDrag { channel: id },
                    tr::drag_channel(&listed.name).into(),
                )
                .on_drag_move(cx.listener(
                    move |home, event: &DragMoveEvent<ChannelDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let dragged = event.drag(cx).channel;
                        let middle = event.bounds.top() + event.bounds.size.height / 2.;
                        let side = if event.event.position.y < middle {
                            Side::Before
                        } else {
                            Side::After
                        };
                        let at = (dragged != id).then_some(ChannelDrop {
                            group,
                            by: Some((id, side)),
                        });
                        if home.list.drop_at != at {
                            home.list.drop_at = at;
                            cx.notify();
                        }
                    },
                ))
                .on_drop(cx.listener(|home, drag: &ChannelDrag, window, cx| {
                    home.channel_dropped(drag.channel, window, cx)
                }))
            });
        with_menu(
            format!("channel-{key}"),
            tr::mute::options(&listed.name),
            row,
            self.channel_menu(id, &listed.name, listed.ty, cx),
        )
    }
}

impl Home {
    /// Who is in a listed voice channel's call, beneath its row.
    fn call_participants(&self, listed: &Listed, cx: &App) -> Option<AnyElement> {
        if listed.ty != ChannelType::Voice {
            return None;
        }
        crate::calls::participants::list(
            &self.sync,
            listed.id,
            self.community,
            #[cfg(calls)]
            &self.calls,
            cx,
        )
    }
}

/// A category's caret: down while it is open, and pointing along the reading direction, to
/// where its channels would follow, while it is collapsed.
fn caret(collapsed: bool, cx: &App) -> Icon {
    match (collapsed, LayoutDirection::global(cx).is_rtl()) {
        (false, _) => Icon::CaretDown,
        (true, false) => Icon::CaretRight,
        (true, true) => Icon::CaretLeft,
    }
}

/// A row whose first child sits at the start edge, which is the right one right to left.
fn h_flex_dir(cx: &App) -> Div {
    div().flex_row_dir(cx)
}

/// What the ID wizard calls a channel of type `ty`.
fn id_thing(ty: ChannelType) -> IdThing {
    match ty {
        ChannelType::Dm | ChannelType::GroupDm => IdThing::Dm,
        ChannelType::Thread => IdThing::Thread,
        ChannelType::Text
        | ChannelType::Voice
        | ChannelType::Plugin
        | ChannelType::Unrecognized => IdThing::Channel,
    }
}

/// The items of channel `channel`'s menu that act on the deployment `sync` is of alone, so a
/// list mixing deployments gives each row its own: [`channel_actions`], then its id while the
/// ID wizard is on.
pub(super) fn channel_items(
    sync: &Sync,
    io: &Io,
    channel: ChannelId,
    name: &str,
    ty: ChannelType,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let actions = channel_actions(sync, io, channel, name, ty);
    let sync = sync.clone();
    move |popup, window, cx| {
        let popup = actions(popup, window, cx);
        copy_id::menu_item(popup, &sync, channel.0, id_thing(ty))
    }
}

/// What channel `channel`'s menu offers to do with it: Mark unread, from its newest message by
/// someone else, on a text channel, a DM, or one a plugin shows that is read to its end, since
/// marking one already unread would read the rest; its mute and notification settings; Copy
/// link, the link to share for it on its deployment; and its management.
pub(super) fn channel_actions(
    sync: &Sync,
    io: &Io,
    channel: ChannelId,
    name: &str,
    ty: ChannelType,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let sync = sync.clone();
    let io = io.clone();
    let label = tr::mute::options(name);
    let community = sync
        .store()
        .channel(channel)
        .and_then(|held| held.community);
    let name = name.to_owned();
    move |popup, window, cx| {
        let markable = matches!(
            ty,
            ChannelType::Text | ChannelType::Plugin | ChannelType::Dm | ChannelType::GroupDm
        ) && sync.store().read_to_its_end(channel);
        let link = channel_url(
            sync.client().base_url(),
            community
                .map(|community| community.0.to_string())
                .as_deref(),
            &channel.0.to_string(),
        );
        let marking = sync.clone();
        popup
            .accessibility_label(label.clone())
            .when(markable, |popup| {
                popup.item(
                    PopupMenuItem::new(tr::mark_unread())
                        .icon(Icon::EnvelopeSimple)
                        .on_click(move |_, window, cx| {
                            mark_unread(&marking, channel, None, window, cx)
                        }),
                )
            })
            .map(|popup| menus::channel_mute(popup, &sync, &io, channel, window, cx))
            .map(|popup| menus::notifications(popup, &sync, LevelOf::Channel(channel), window, cx))
            .when_some(link, |popup, link| {
                popup.item(
                    PopupMenuItem::new(tr::reports::copy_link())
                        .icon(Icon::Link)
                        .on_click(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                            window.push_notification(
                                Notification::new().message(tr::self_links::copied_link()),
                                cx,
                            );
                        }),
                )
            })
            .map(|popup| menus::channel_management(popup, &sync, channel, &name, ty))
    }
}
