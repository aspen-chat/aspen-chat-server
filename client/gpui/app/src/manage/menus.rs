//! What a channel's and a category's menus add for muting, notifications, and managing them
//! (`ChannelMenu.tsx`, `CategoryMenu.tsx`, `muteMenus.tsx`): Mute and Notifications submenus,
//! and Who can use this, Channel mana, Rename, and Delete for those who may. A community's menu on the rail
//! (`home::rail`) takes its Notifications submenu from here too.

use super::access::{AccessTarget, open_access};
use super::add::{Opened, open_add};
use super::mana::open_mana;
use super::{Send, from_menu, open_confirm, open_name_form};
use crate::icons::Icon;
use aspen_client_core::channel_list::mute_text;
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::channel::ChannelType;
use aspen_wire::notification_setting::NotificationLevel;
use aspen_wire::permissions::Permissions;
use aspen_wire::{CategoryId, ChannelId, CommunityId};
use futures::FutureExt as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// The lengths of mute offered, in the menu's order, in seconds; `None` lasts until unmuted.
const MUTE_LENGTHS: [Option<i32>; 7] = [
    Some(30 * 60),
    Some(60 * 60),
    Some(5 * 60 * 60),
    Some(8 * 60 * 60),
    Some(24 * 60 * 60),
    Some(7 * 24 * 60 * 60),
    None,
];

fn length_name(seconds: Option<i32>) -> String {
    match seconds {
        Some(1_800) => tr::mute::durations::thirty_minutes(),
        Some(3_600) => tr::mute::durations::hour(),
        Some(18_000) => tr::mute::durations::five_hours(),
        Some(28_800) => tr::mute::durations::eight_hours(),
        Some(86_400) => tr::mute::durations::day(),
        Some(_) => tr::mute::durations::week(),
        None => tr::mute::durations::forever(),
    }
}

pub(crate) const LEVELS: [NotificationLevel; 3] = [
    NotificationLevel::All,
    NotificationLevel::Tags,
    NotificationLevel::Nothing,
];

pub(crate) fn level_name(level: NotificationLevel) -> String {
    match level {
        NotificationLevel::All => tr::notifications::levels::all(),
        NotificationLevel::Tags => tr::notifications::levels::tags(),
        NotificationLevel::Nothing => tr::notifications::levels::nothing(),
        // Never offered (`LEVELS`), and nothing to call it by.
        NotificationLevel::Unrecognized => String::new(),
    }
}

/// The lengths of mute, each muting through `mute`.
fn lengths(menu: PopupMenu, sync: &Sync, mute: Send<Option<i32>>) -> PopupMenu {
    MUTE_LENGTHS.into_iter().fold(menu, |menu, seconds| {
        let (sync, mute) = (sync.clone(), mute.clone());
        menu.item(
            PopupMenuItem::new(length_name(seconds)).on_click(move |_, window, cx| {
                let mute = mute.clone();
                from_menu(&sync, window, cx, move |sync| mute(sync, seconds))
            }),
        )
    })
}

/// One item that does `work` from a menu.
fn choice(
    label: String,
    sync: &Sync,
    work: impl Fn(
        Sync,
    )
        -> futures::future::LocalBoxFuture<'static, Result<(), aspen_client_core::net::Error>>
    + 'static,
) -> PopupMenuItem {
    let sync = sync.clone();
    let work = Rc::new(work);
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        let work = work.clone();
        from_menu(&sync, window, cx, move |sync| work(sync))
    })
}

/// A channel's or DM's Mute submenu, named for the mute in force. Unmuted, it offers the lengths
/// of mute. Muted by its own setting, it offers unmuting, which, while its category is muted too,
/// keeps it unmuted, since removing its own mute would leave it muted with the category. Muted
/// with its category, it offers keeping it unmuted. Kept unmuted inside a muted category, it
/// offers the lengths of mute and following its category again.
pub fn channel_mute(
    popup: PopupMenu,
    sync: &Sync,
    io: &Io,
    channel: ChannelId,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (mute, kept) = {
        let store = sync.store();
        let mute = store.mute(channel);
        let category_muted = store
            .channel(channel)
            .and_then(|held| held.parent_category)
            .is_some_and(|category| store.category_mute(category).is_some());
        let kept = mute.is_none()
            && store.own_mute(channel).is_some_and(|own| !own.muted)
            && category_muted;
        (mute.map(|mute| (mute, category_muted)), kept)
    };
    let label = match &mute {
        None if kept => tr::mute::kept_unmuted(),
        None => tr::mute::heading(),
        Some((mute, _)) => {
            let io = io.clone();
            mute_text(mute, |at| io.local_time(at))
        }
    };
    let sync = sync.clone();
    popup.submenu_with_icon(
        Some(Icon::BellSlash.into()),
        label,
        window,
        cx,
        move |menu, _, _| {
            let menu = menu.accessibility_label(tr::mute::heading());
            match mute {
                None => {
                    let menu = lengths(
                        menu,
                        &sync,
                        Rc::new(move |sync: Sync, seconds| {
                            async move { sync.mute_channel(channel, seconds).await }.boxed_local()
                        }),
                    );
                    menu.when(kept, |menu| {
                        menu.separator().item(choice(
                            tr::mute::follow_category(),
                            &sync,
                            move |sync| {
                                async move { sync.unmute_channel(channel).await }.boxed_local()
                            },
                        ))
                    })
                }
                Some((mute, category_muted)) if mute.category.is_none() => {
                    menu.item(choice(tr::mute::unmute(), &sync, move |sync| {
                        async move {
                            if category_muted {
                                sync.keep_channel_unmuted(channel).await
                            } else {
                                sync.unmute_channel(channel).await
                            }
                        }
                        .boxed_local()
                    }))
                }
                Some(_) => menu.item(choice(tr::mute::keep_unmuted(), &sync, move |sync| {
                    async move { sync.keep_channel_unmuted(channel).await }.boxed_local()
                })),
            }
        },
    )
}

/// A category's Mute submenu: the lengths of mute, or, while it is muted, until when and Unmute.
pub fn category_mute(
    popup: PopupMenu,
    sync: &Sync,
    io: &Io,
    category: CategoryId,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let muted = sync.store().category_mute(category).map(|mute| mute.until);
    let label = match muted {
        None => tr::mute::heading(),
        Some(until) => {
            let io = io.clone();
            mute_text(
                &aspen_client_core::store::MuteInForce {
                    until,
                    category: None,
                },
                |at| io.local_time(at),
            )
        }
    };
    let sync = sync.clone();
    popup.submenu_with_icon(
        Some(Icon::BellSlash.into()),
        label,
        window,
        cx,
        move |menu, _, _| {
            let menu = menu.accessibility_label(tr::mute::heading());
            match muted {
                None => lengths(
                    menu,
                    &sync,
                    Rc::new(move |sync: Sync, seconds| {
                        async move { sync.mute_category(category, seconds).await }.boxed_local()
                    }),
                ),
                Some(_) => menu.item(choice(tr::mute::unmute(), &sync, move |sync| {
                    async move { sync.unmute_category(category).await }.boxed_local()
                })),
            }
        },
    )
}

/// What a Notifications submenu sets: a channel's level, a category's, or a community's.
#[derive(Clone, Copy)]
pub enum LevelOf {
    Channel(ChannelId),
    Category(CategoryId, CommunityId),
    Community(CommunityId),
}

/// A Notifications submenu, naming the level in force: Default, naming what the level would be
/// without a setting of its own, and each level, the one chosen ticked.
pub fn notifications(
    popup: PopupMenu,
    sync: &Sync,
    of: LevelOf,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (own, inherited) = {
        let store = sync.store();
        match of {
            LevelOf::Channel(channel) => {
                let levels = store.notification_level(channel);
                (levels.own, levels.inherited)
            }
            LevelOf::Category(category, community) => {
                let levels = store.category_notification_level(category, community);
                (levels.own, levels.inherited)
            }
            LevelOf::Community(community) => (
                store.community_notification_level(community),
                store.community_default_notification_level(community),
            ),
        }
    };
    let sync = sync.clone();
    let set = move |level: Option<NotificationLevel>| {
        move |sync: Sync| {
            async move {
                match of {
                    LevelOf::Channel(channel) => {
                        sync.set_channel_notifications(channel, level).await
                    }
                    LevelOf::Category(category, _) => {
                        sync.set_category_notifications(category, level).await
                    }
                    LevelOf::Community(community) => {
                        sync.set_community_notifications(community, level).await
                    }
                }
            }
            .boxed_local()
        }
    };
    popup.submenu_with_detail(
        Some(Icon::Bell.into()),
        tr::notifications::menu(),
        Some(level_name(own.unwrap_or(inherited)))
            .filter(|level| !level.is_empty())
            .map(Into::into),
        window,
        cx,
        move |menu, _, _| {
            let menu = menu
                .accessibility_label(tr::notifications::notify_me())
                .label(tr::notifications::notify_me())
                .item(
                    choice(
                        tr::notifications::default(level_name(inherited)),
                        &sync,
                        set(None),
                    )
                    .checked(own.is_none()),
                );
            LEVELS.into_iter().fold(menu, |menu, level| {
                menu.item(
                    choice(level_name(level), &sync, set(Some(level))).checked(own == Some(level)),
                )
            })
        },
    )
}

/// What a community channel's menu offers to manage it: Who can use this, and a text channel's
/// Channel mana, for holders of Manage channels; and Rename and Delete, for them or a moderator of
/// the deployment. A DM's menu
/// (`home::channels`' `channel_menu` builds both) offers none of them.
pub fn channel_management(
    popup: PopupMenu,
    sync: &Sync,
    channel: ChannelId,
    name: &str,
    ty: ChannelType,
) -> PopupMenu {
    let (community, manage, moderator) = {
        let store = sync.store();
        let community = store.channel(channel).and_then(|held| held.community);
        let manage = community
            .and_then(|community| store.access(community))
            .is_some_and(|access| access.has(Permissions::MANAGE_CHANNELS));
        (community, manage, store.moderator())
    };
    let Some(community) = community.filter(|_| manage || moderator) else {
        return popup;
    };
    let name = name.to_owned();
    let (access_sync, mana_sync, rename_sync, delete_sync) =
        (sync.clone(), sync.clone(), sync.clone(), sync.clone());
    let (mana_name, renamed, deleted) = (name.clone(), name.clone(), name.clone());
    popup
        .separator()
        .when(manage, |popup| {
            popup.item(
                PopupMenuItem::new(tr::access::open())
                    .icon(Icon::LockKey)
                    .on_click(move |_, window, cx| {
                        open_access(
                            &access_sync,
                            AccessTarget::Channel(channel),
                            community,
                            window,
                            cx,
                        )
                    }),
            )
        })
        .when(manage && ty == ChannelType::Text, |popup| {
            popup.item(
                PopupMenuItem::new(tr::channel_actions::mana())
                    .icon(Icon::Gauge)
                    .on_click(move |_, window, cx| {
                        open_mana(&mana_sync, channel, &mana_name, window, cx)
                    }),
            )
        })
        .item(
            PopupMenuItem::new(tr::channel_actions::rename())
                .icon(Icon::PencilSimple)
                .on_click(move |_, window, cx| {
                    open_name_form(
                        &rename_sync,
                        tr::channel_actions::rename_heading(&renamed).into(),
                        tr::channel_actions::name_label().into(),
                        tr::channel_actions::save().into(),
                        renamed.clone(),
                        Rc::new(move |sync: Sync, name| {
                            async move { sync.rename_channel(channel, name).await }.boxed_local()
                        }),
                        window,
                        cx,
                    )
                }),
        )
        .item(
            PopupMenuItem::new(tr::channel_actions::delete())
                .icon(Icon::Trash)
                .danger()
                .on_click(move |_, window, cx| {
                    let hint = match ty {
                        ChannelType::Voice => tr::channel_actions::delete_voice_hint(),
                        ChannelType::Plugin => {
                            let store = delete_sync.store();
                            match store
                                .channel(channel)
                                .and_then(|held| held.plugin_type.as_deref())
                                .and_then(|kind| store.plugin_kind(kind))
                            {
                                Some((plugin, _)) => {
                                    tr::channel_actions::delete_plugin_hint(&plugin.name)
                                }
                                None => tr::channel_actions::delete_unknown_plugin_hint(),
                            }
                        }
                        // One this build cannot read is warned of as holding messages.
                        ChannelType::Text
                        | ChannelType::Thread
                        | ChannelType::Dm
                        | ChannelType::GroupDm
                        | ChannelType::Unrecognized => tr::channel_actions::delete_hint(),
                    };
                    open_confirm(
                        &delete_sync,
                        tr::channel_actions::delete_heading(&deleted).into(),
                        hint.into(),
                        tr::channel_actions::confirm_delete().into(),
                        Some(tr::deleting().into()),
                        Rc::new(move |sync: Sync, ()| {
                            async move { sync.delete_channel(channel).await }.boxed_local()
                        }),
                        window,
                        cx,
                    )
                }),
        )
}

/// What a category's menu offers to manage it: Add a channel, for holders of Manage channels;
/// Who can use this, Rename, and Delete, for holders of Manage categories.
pub fn category_management(
    popup: PopupMenu,
    sync: &Sync,
    community: CommunityId,
    category: CategoryId,
    name: &str,
    opened: Opened,
) -> PopupMenu {
    let (add, manage) = sync
        .store()
        .access(community)
        .map(|access| {
            (
                access.has(Permissions::MANAGE_CHANNELS),
                access.has(Permissions::MANAGE_CATEGORIES),
            )
        })
        .unwrap_or_default();
    if !add && !manage {
        return popup;
    }
    let name = name.to_owned();
    let (add_sync, access_sync, rename_sync, delete_sync) =
        (sync.clone(), sync.clone(), sync.clone(), sync.clone());
    let (renamed, deleted) = (name.clone(), name.clone());
    popup
        .separator()
        .when(add, |popup| {
            popup.item(
                PopupMenuItem::new(tr::context_menu::add_channel())
                    .icon(Icon::Plus)
                    .on_click(move |_, window, cx| {
                        open_add(
                            &add_sync,
                            community,
                            Some(category),
                            opened.clone(),
                            window,
                            cx,
                        )
                    }),
            )
        })
        .when(manage, |popup| {
            popup
                .item(
                    PopupMenuItem::new(tr::access::open())
                        .icon(Icon::LockKey)
                        .on_click(move |_, window, cx| {
                            open_access(
                                &access_sync,
                                AccessTarget::Category(category),
                                community,
                                window,
                                cx,
                            )
                        }),
                )
                .item(
                    PopupMenuItem::new(tr::context_menu::rename_category())
                        .icon(Icon::PencilSimple)
                        .on_click(move |_, window, cx| {
                            open_name_form(
                                &rename_sync,
                                tr::channel_layout::rename_category(&renamed).into(),
                                tr::category_name_label().into(),
                                tr::channel_actions::save().into(),
                                renamed.clone(),
                                Rc::new(move |sync: Sync, name| {
                                    async move { sync.rename_category(category, name).await }
                                        .boxed_local()
                                }),
                                window,
                                cx,
                            )
                        }),
                )
                .item(
                    PopupMenuItem::new(tr::context_menu::delete_category())
                        .icon(Icon::Trash)
                        .danger()
                        .on_click(move |_, window, cx| {
                            open_confirm(
                                &delete_sync,
                                tr::channel_layout::delete_category_heading(&deleted).into(),
                                tr::channel_layout::delete_category_hint().into(),
                                tr::channel_layout::confirm_delete_category().into(),
                                Some(tr::deleting().into()),
                                Rc::new(move |sync: Sync, ()| {
                                    async move { sync.delete_category(category).await }
                                        .boxed_local()
                                }),
                                window,
                                cx,
                            )
                        }),
                )
        })
}
