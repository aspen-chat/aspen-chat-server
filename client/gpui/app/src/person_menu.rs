//! Someone's menu (`UserMenuItems` in `UserMenu.tsx`), opened by a right click, Shift+F10, or
//! the Menu key on whatever names them, and never by a finger, which has their card: a message's
//! author and picture, a name in a line of text, a chip, a reactor, a member's row, and a call's
//! participant. It offers what their card does, each only where the reader may, in three groups
//! split by rules:
//!
//! - reaching them: their profile, a DM, a call, a tag in the box of the channel it was opened
//!   in (where that box is shown and the reader may tag members), and their username;
//! - between the two of them: the reader's own nickname, on their own menu in a community; and
//!   blocking, unblocking, and reporting someone else's profile or nickname;
//! - moderating them: giving and taking roles in the community, clearing their nickname there,
//!   removing and banning them from it, and banning a user of this deployment from all of it;
//!
//! and last, while the ID wizard is on, their id to copy.
//!
//! What decides each is the card's ([`CardReach`], [`member_moderation`], [`assignable_roles`]),
//! so the two never offer different things. A member whose membership the reader does not hold
//! is read when the menu opens, for a reader who could act on members, and the menu is built
//! again once it arrives.

use crate::admin::users::open_user_ban;
use crate::blocking::{confirm_block, set_blocked};
use crate::copy_id::{self, IdThing};
use crate::failure::say_failure;
use crate::icons::Icon;
use crate::manage::bans::open_ban;
use crate::manage::report::{ReportTarget, open_report};
use crate::person_chip::name_in;
use crate::profile_card::{self, Place, Reach};
use aspen_client_core::community_settings::{BanChoice, assignable_roles, member_moderation};
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::{handle_of, shown_name};
use aspen_client_core::profile::{CardFacts, CardReach};
use aspen_client_core::store::{RecordStore, Topic};
use aspen_client_core::sync::Sync;
use aspen_wire::channel::ChannelType;
use aspen_wire::deployment::DeploymentPermission;
use aspen_wire::permissions::Permissions;
use aspen_wire::{CommunityId, RoleId, UserId};
use futures::{FutureExt as _, StreamExt as _};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use std::rc::Rc;

/// What a person's menu is named: Actions for them, as they are called at `place`.
pub fn label(sync: &Sync, user: UserId, place: Place) -> String {
    tr::user_menu::label(name_in(user, place.community, sync))
}

/// `user`'s menu as it reads at `place`, with Profile first; read their membership first where
/// the reader could act on it and does not hold it.
pub fn menu(
    popup: PopupMenu,
    sync: &Sync,
    user: UserId,
    place: Place,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    read_membership(sync, user, place, window, cx);
    items(popup, sync, user, place, true, window, cx)
}

/// Reads `user`'s membership of `place`'s community when the reader holds none of it and could
/// give roles, clear nicknames, remove, or ban there, building the menu again once it is read.
fn read_membership(
    sync: &Sync,
    user: UserId,
    place: Place,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) {
    let Some(community) = place.community else {
        return;
    };
    {
        let store = sync.store();
        let moderates = store.access(community).is_some_and(|access| {
            access.has(Permissions::ASSIGN_ROLES)
                || access.has(Permissions::MANAGE_NICKNAMES)
                || access.has(Permissions::REMOVE_MEMBERS)
                || access.has(Permissions::BAN_MEMBERS)
        });
        if !moderates
            || store.my_user_id() == Some(user)
            || store.member_roles(community, user).is_some()
        {
            return;
        }
    }
    let sync = sync.clone();
    cx.spawn_in(window, async move |menu, cx| {
        match sync.load_member(community, user).await {
            Ok(true) => {
                let _ = menu.update_in(cx, |menu, window, cx| {
                    menu.rebuild(window, cx, |menu, window, cx| {
                        items(menu, &sync, user, place, true, window, cx)
                    })
                });
            }
            // Not a member: the menu offers nothing that needs them to be one.
            Ok(false) => {}
            Err(error) => log::warn!("reading a member for their menu failed: {error}"),
        }
    })
    .detach();
}

/// The facts the card and the menu decide by, at `place`.
fn facts(store: &RecordStore, user: UserId, place: Place) -> Option<CardFacts> {
    let held = store.user(user)?;
    let in_their_dm = place
        .channel
        .and_then(|channel| store.channel(channel))
        .is_some_and(|channel| channel.ty == ChannelType::Dm && channel.recipients.contains(&user));
    Some(CardFacts {
        mine: store.my_user_id() == Some(user),
        system: held.system,
        bot: held.bot,
        blocked: store.silenced(user),
        messages_anyone: store
            .deployment_permissions()
            .any(|permission| permission == DeploymentPermission::MessageAnyUser),
        in_their_dm,
    })
}

/// `user`'s items, appended to `popup`: Profile among them unless `profile` is false (a menu
/// opened from somewhere their card is already offered), and their id last while the ID wizard
/// is on. Only the id for someone not yet held.
pub fn items(
    popup: PopupMenu,
    sync: &Sync,
    user: UserId,
    place: Place,
    profile: bool,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let bot = sync.store().user(user).is_some_and(|held| held.bot);
    let popup = actions(popup, sync, user, place, profile, window, cx);
    let thing = if bot { IdThing::Bot } else { IdThing::User };
    copy_id::menu_item(popup, sync, user.0, thing)
}

/// What the reader may do with `user`, in [`items`]' groups.
fn actions(
    popup: PopupMenu,
    sync: &Sync,
    user: UserId,
    place: Place,
    profile: bool,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let store = sync.store();
    let Some(facts) = facts(&store, user, place) else {
        return popup;
    };
    let Some(held) = store.user(user).cloned() else {
        return popup;
    };
    let reach = CardReach::of(facts);
    let other = !facts.mine && !facts.system;
    let community = place.community;
    let name = name_in(user, community, sync);
    let nickname = community
        .and_then(|community| store.nickname(community, user))
        .map(str::to_owned);
    let home = Reach::of(window, cx);
    let mention_in = place.channel.filter(|channel| {
        other
            && store
                .channel_access(*channel)
                .contains(Permissions::MENTION_MEMBERS)
            && home.as_ref().is_some_and(|(home, _)| {
                home.upgrade()
                    .is_some_and(|home| home.read(cx).composer_in(*channel, cx).is_some())
            })
    });
    let own_nickname = facts.mine
        && community.is_some_and(|community| {
            nickname.is_some()
                || store
                    .access(community)
                    .is_some_and(|access| access.has(Permissions::CHANGE_NICKNAME))
        });
    let moderating = community.filter(|_| !facts.mine);
    let moderation = moderating
        .map(|community| {
            let owner = store
                .community(community)
                .is_some_and(|held| held.owner == Some(user));
            member_moderation(
                store.access(community).as_ref(),
                facts.mine,
                owner,
                store.access_of(community, user).as_ref(),
            )
        })
        .unwrap_or_default();
    let roles = community.and_then(|community| roles(&store, community, user));
    // Bans a user of this deployment; one of another is banned by their home.
    let ban_everywhere = other
        && held.home_domain.is_none()
        && store
            .deployment_permissions()
            .any(|permission| permission == DeploymentPermission::BanUsers);
    drop(store);
    let io = home.map(|(_, io)| io);

    let mut popup = popup;
    if profile {
        let sync = sync.clone();
        popup = popup.item(
            PopupMenuItem::new(tr::user_menu::profile())
                .icon(Icon::UserCircle)
                .on_click(move |event, window, cx| {
                    profile_card::open(
                        &sync,
                        user,
                        place,
                        profile_card::at_click(event),
                        window,
                        cx,
                    )
                }),
        );
    }
    if reach.message {
        let sync = sync.clone();
        popup = popup.item(
            PopupMenuItem::new(tr::profile::message())
                .icon(Icon::ChatCircle)
                .on_click(move |_, window, cx| message(&sync, user, false, window, cx)),
        );
    }
    #[cfg(calls)]
    if reach.call {
        let sync = sync.clone();
        popup = popup.item(
            PopupMenuItem::new(tr::user_menu::call())
                .icon(Icon::Phone)
                .on_click(move |_, window, cx| message(&sync, user, true, window, cx)),
        );
    }
    if let Some(channel) = mention_in {
        popup = popup.item(
            PopupMenuItem::new(tr::user_menu::mention())
                .icon(Icon::At)
                .on_click(move |_, window, cx| {
                    let Some(home) = Reach::of(window, cx).and_then(|(home, _)| home.upgrade())
                    else {
                        return;
                    };
                    let Some(composer) = home.read(cx).composer_in(channel, cx) else {
                        return;
                    };
                    composer.update(cx, |composer, cx| composer.insert_tag(user, window, cx));
                }),
        );
    }
    let handle = handle_of(&held);
    popup = popup.item(
        PopupMenuItem::new(tr::user_menu::copy_username())
            .icon(Icon::Copy)
            .on_click(move |_, window, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(handle.clone()));
                window.push_notification(
                    Notification::new().message(tr::user_menu::copied_username()),
                    cx,
                );
            }),
    );

    if own_nickname || other {
        popup = popup.separator();
    }
    if own_nickname {
        // The card holds the reader's own nickname's field.
        let sync = sync.clone();
        popup = popup.item(
            PopupMenuItem::new(tr::user_menu::change_nickname())
                .icon(Icon::Tag)
                .on_click(move |event, window, cx| {
                    profile_card::open(
                        &sync,
                        user,
                        place,
                        profile_card::at_click(event),
                        window,
                        cx,
                    )
                }),
        );
    }
    if other {
        // What blocking does here; someone blocked only on another deployment may be blocked
        // here too.
        let blocked = sync.store().blocked(user);
        let (block_sync, block_name) = (sync.clone(), name.clone());
        popup = popup.item(
            PopupMenuItem::new(if blocked {
                tr::blocking::unblock()
            } else {
                tr::blocking::block()
            })
            .icon(Icon::Prohibit)
            .on_click(move |_, window, cx| {
                if blocked {
                    set_blocked(&block_sync, user, false, window, cx);
                } else {
                    confirm_block(&block_sync, user, &block_name, window, cx);
                }
            }),
        );
        let (report_sync, reported) = (sync.clone(), shown_name(&held).to_owned());
        popup = popup.item(
            PopupMenuItem::new(tr::reports::report_profile())
                .icon(Icon::Flag)
                .on_click(move |_, window, cx| {
                    open_report(
                        &report_sync,
                        ReportTarget::Profile {
                            user,
                            name: reported.clone(),
                        },
                        window,
                        cx,
                    )
                }),
        );
        if let Some((community, nickname)) = community.zip(nickname.clone()) {
            let sync = sync.clone();
            popup = popup.item(
                PopupMenuItem::new(tr::reports::report_nickname())
                    .icon(Icon::Flag)
                    .on_click(move |_, window, cx| {
                        open_report(
                            &sync,
                            ReportTarget::Nickname {
                                community,
                                user,
                                nickname: nickname.clone(),
                            },
                            window,
                            cx,
                        )
                    }),
            );
        }
    }

    let clear_nickname = moderation.may_clear_nickname && nickname.is_some();
    let ban = moderating.filter(|_| moderation.may_ban).zip(io.clone());
    let ban_everywhere = io.filter(|_| ban_everywhere);
    if roles.is_some()
        || clear_nickname
        || moderation.may_remove
        || ban.is_some()
        || ban_everywhere.is_some()
    {
        popup = popup.separator();
    }
    if let Some(community) = community.filter(|_| roles.is_some()) {
        let (sync, named) = (sync.clone(), name.clone());
        popup = popup.submenu_with_icon(
            Some(Icon::IdentificationBadge.into()),
            tr::profile::roles(),
            window,
            cx,
            move |menu, window, cx| role_items(menu, &sync, community, user, &named, window, cx),
        );
    }
    if let Some(community) = moderating.filter(|_| clear_nickname) {
        let sync = sync.clone();
        popup = popup.item(
            PopupMenuItem::new(tr::profile::clear_nickname())
                .icon(Icon::XCircle)
                .on_click(move |_, window, cx| {
                    let sync = sync.clone();
                    window
                        .spawn(cx, async move |cx| {
                            let cleared = sync.clear_nickname(community, user).await;
                            let _ = cx.update(|window, cx| match cleared {
                                Ok(()) => window.push_notification(
                                    Notification::new().message(tr::profile::nickname_cleared()),
                                    cx,
                                ),
                                Err(error) => say_failure(&sync, &error, window, cx),
                            });
                        })
                        .detach();
                }),
        );
    }
    if let Some(community) = moderating.filter(|_| moderation.may_remove) {
        let (sync, name) = (sync.clone(), name.clone());
        popup = popup.item(
            PopupMenuItem::new(tr::user_menu::remove())
                .icon(Icon::SignOut.along_text())
                .danger()
                .on_click(move |_, window, cx| {
                    confirm_remove(&sync, community, user, &name, window, cx)
                }),
        );
    }
    if let Some((community, io)) = ban {
        let (sync, name) = (sync.clone(), name.clone());
        popup = popup.item(
            PopupMenuItem::new(tr::user_menu::ban())
                .icon(Icon::Gavel)
                .danger()
                .on_click(move |_, window, cx| {
                    open_ban(
                        &sync,
                        &io,
                        community,
                        user,
                        name.clone(),
                        BanChoice::default(),
                        window,
                        cx,
                    )
                }),
        );
    }
    if let Some(io) = ban_everywhere {
        let (sync, bot) = (sync.clone(), held.bot);
        popup = popup.item(
            PopupMenuItem::new(tr::deployments::ban())
                .icon(Icon::Shield)
                .danger()
                .on_click(move |_, window, cx| {
                    open_user_ban(&sync, &io, user, name.clone(), bot, None, window, cx)
                }),
        );
    }
    popup
}

/// The Roles submenu's items: the community's roles, highest first, each ticked while `user`
/// holds it, those the reader may change toggling it. Choosing one leaves the submenu open, so
/// several can be changed at once, and it is drawn again as the roles held change, from this
/// choice or anyone else's.
fn role_items(
    menu: PopupMenu,
    sync: &Sync,
    community: CommunityId,
    user: UserId,
    named: &str,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let menu = menu.accessibility_label(tr::members::roles_of(named));
    let Some(choices) = roles(&sync.store(), community, user) else {
        return menu;
    };
    // Held by the items, so it lasts as long as they do: until the submenu is drawn again or
    // goes.
    let (changed, mut changes) = futures::channel::mpsc::unbounded::<()>();
    let following = Rc::new(sync.on_change(Rc::new(move |topics: &[Topic]| {
        if topics.contains(&Topic::Roles(community)) {
            let _ = changed.unbounded_send(());
        }
    })));
    let (again, named) = (sync.clone(), named.to_owned());
    cx.spawn_in(window, async move |menu, cx| {
        if changes.next().await.is_some() {
            let _ = menu.update_in(cx, |menu, window, cx| {
                menu.refresh(window, cx, |menu, window, cx| {
                    role_items(menu, &again, community, user, &named, window, cx)
                })
            });
        }
    })
    .detach();
    choices.into_iter().fold(menu, |menu, choice| {
        let (sync, following) = (sync.clone(), following.clone());
        let RoleChoice {
            role,
            name,
            holds,
            changes,
        } = choice;
        menu.item(
            PopupMenuItem::new(name)
                .checked(holds)
                .disabled(!changes)
                .keeps_menu_open()
                .on_click(move |_, window, cx| {
                    let _ = &following;
                    set_role(&sync, community, user, role, !holds, window, cx)
                }),
        )
    })
}

/// A role in a member's Roles submenu.
struct RoleChoice {
    role: RoleId,
    name: String,
    holds: bool,
    /// Whether the reader may take it (held) or give it (not held).
    changes: bool,
}

/// The roles a member may be given or have taken in `community`, highest first, each ticked
/// while they hold it: `None` while their membership is not held, or the reader may change none.
/// Everyone's role and a bot's own are not listed.
fn roles(store: &RecordStore, community: CommunityId, user: UserId) -> Option<Vec<RoleChoice>> {
    let held = store.member_roles(community, user)?;
    let all = store.roles(community);
    let assignable = assignable_roles(
        store.access(community).as_ref(),
        store.my_user_id() == Some(user),
        store.community(community)?,
        user,
        store.access_of(community, user).as_ref(),
        &all,
    );
    if assignable.take.is_empty() {
        return None;
    }
    Some(
        all.iter()
            .rev()
            .filter(|role| !role.everyone && role.bot.is_none())
            .map(|role| {
                let holds = held.contains(&role.id);
                RoleChoice {
                    role: role.id,
                    name: role.name.clone(),
                    holds,
                    changes: if holds {
                        assignable.take.contains(&role.id)
                    } else {
                        assignable.give.contains(&role.id)
                    },
                }
            })
            .collect(),
    )
}

/// Opens the reader's DM with `user`, making it the first time, and shows it; joins its call
/// too when `call`.
fn message(sync: &Sync, user: UserId, call: bool, window: &mut Window, cx: &mut App) {
    let sync = sync.clone();
    window
        .spawn(cx, async move |cx| {
            let opened = sync.open_dm(vec![user]).await;
            let _ = cx.update(|window, cx| match opened {
                Ok(dm) => {
                    let Some((home, _)) = Reach::of(window, cx) else {
                        return;
                    };
                    let _ = home.update(cx, |home, cx| {
                        #[cfg(calls)]
                        if call {
                            return home.call_dm(dm.id, window, cx);
                        }
                        let _ = call;
                        home.show_dm(dm.id, window, cx)
                    });
                }
                Err(error) => say_failure(&sync, &error, window, cx),
            });
        })
        .detach();
}

fn set_role(
    sync: &Sync,
    community: CommunityId,
    user: UserId,
    role: RoleId,
    held: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let sync = sync.clone();
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = sync.set_member_role(community, user, role, held).await {
                let _ = cx.update(|window, cx| say_failure(&sync, &error, window, cx));
            }
        })
        .detach();
}

/// Asks before removing `user` from `community`, saying what it does, then removes them.
fn confirm_remove(
    sync: &Sync,
    community: CommunityId,
    user: UserId,
    name: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let title = tr::user_menu::remove_heading(name);
    let community_name = sync
        .store()
        .community(community)
        .map(|held| held.name.clone())
        .unwrap_or_default();
    let explained = tr::members::remove_confirm(name, &community_name);
    let work: crate::manage::Send<()> = Rc::new(move |sync: Sync, ()| {
        async move { sync.remove_member(community, user).await }.boxed_local()
    });
    let confirm = crate::confirm::Confirm::new(
        sync,
        explained.into(),
        tr::members::remove().into(),
        None,
        work,
    );
    crate::confirm::open(title.into(), confirm, window, cx);
}
