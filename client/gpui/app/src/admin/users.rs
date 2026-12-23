//! The deployment's users (`UserDirectory` in `Directories.tsx`), searched by username or
//! display name and sortable, or only those banned, with the deployment roles each holds, bots
//! marked, and bans shown. Those who may manage deployment roles change them here, moderators
//! open someone's DMs, holders of Ban users ban and lift bans, or ban many by when they joined,
//! and those who may manage the deployment's settings delete a bot whose owner is gone. A name
//! opens the person's card.

use super::directory::{Column, Directory, Load, Shape};
use super::parts::{Cell, CursorLog, LoadPage, Read, Width};
use super::user_picker::name_of;
use crate::avatar::{AvatarSize, avatar};
use crate::copy_id::IdThing;
use crate::dialogs::{self, Enter};
use crate::failure::failure_text;
use crate::fonts::CodeFont;
use crate::icons::Icon;
use crate::manage::bans::{BanFields, ban_terms_line, open_bulk_ban, when};
use crate::manage::{failed, hint};
use crate::named_menu::NamedDropdownMenu as _;
use crate::navigate::Navigate;
use crate::profile_card::{self, DrawExtra, Extra, ProfileCard, badge};
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::UserBanRequestReason;
use aspen_client_api::{AdminAccess, AdminUserBan, AdminUserEntry, UserBanRequest};
use aspen_client_core::admin::{NEWEST_FIRST, RoleGiving, USERS_BY_JOINED, USERS_BY_NAME};
use aspen_client_core::community_settings::{BanChoice, BulkBanFrom};
use aspen_client_core::dms::dm_title_of;
use aspen_client_core::i18n::{figures, tr};
use aspen_client_core::route::Destination;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::deployment::DeploymentPermission;
use aspen_wire::message_enum::{Channel, DeploymentRole};
use aspen_wire::{DeploymentRoleId, UserId};
use futures::FutureExt as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// The deployment's roles and what the caller holds of them (`useDeploymentRoles`).
pub(super) type Roles = (Vec<DeploymentRole>, AdminAccess);

/// Reads the deployment's roles and the caller's access together.
pub(super) async fn read_roles(sync: Sync) -> Result<Roles, aspen_client_core::net::Error> {
    let (roles, access) = futures::join!(sync.deployment_roles(), sync.deployment_access());
    Ok((roles?, access?))
}

/// What a bot whose owner is gone is at: offered for deletion, asked to confirm, or deleted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Deleting {
    Confirming,
    Pending,
    Deleted,
}

pub struct Users {
    sync: Sync,
    io: Io,
    navigate: Navigate,
    directory: Entity<Directory<AdminUserEntry>>,
    roles: Read<Roles>,
    banned_only: bool,
    /// The roles each person holds as changed here since their row was read.
    held: HashMap<UserId, Vec<DeploymentRoleId>>,
    /// Why the last request about each person failed.
    errors: HashMap<UserId, String>,
    /// Bans being lifted.
    lifting: HashSet<UserId>,
    deleting: HashMap<UserId, Deleting>,
}

fn load(banned: bool) -> Load<AdminUserEntry> {
    Rc::new(move |sync, query| async move { sync.admin_users(&query, banned).await }.boxed_local())
}

fn has(sync: &Sync, permission: DeploymentPermission) -> bool {
    sync.store()
        .deployment_permissions()
        .any(|held| held == permission)
}

impl Users {
    pub fn new(
        sync: Sync,
        io: Io,
        navigate: Navigate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let users = cx.entity().downgrade();
        let shape = Shape {
            id: "admin-users",
            title: tr::admin::users(),
            search_label: tr::admin::search_users(),
            row_key: |user: &AdminUserEntry| user.id.0.to_string(),
            id_thing: Some((IdThing::User, |user: &AdminUserEntry| user.id.0)),
            columns: vec![
                Column {
                    heading: tr::admin::name(),
                    width: Width::Share(2.),
                    numeric: false,
                    sort: Some(USERS_BY_NAME),
                    cell: {
                        let users = users.clone();
                        Rc::new(move |entry, _, cx| {
                            users
                                .upgrade()
                                .map(|held| held.read(cx).name_cell(users.clone(), entry, cx))
                                .unwrap_or_else(|| Cell::text(entry.name.clone()))
                        })
                    },
                },
                Column {
                    heading: tr::admin::joined(),
                    width: Width::Fixed(128.),
                    numeric: false,
                    sort: Some(USERS_BY_JOINED),
                    cell: {
                        let io = io.clone();
                        Rc::new(move |entry, _, _| {
                            Cell::text(figures::day(
                                io.local_time(entry.created_at.timestamp_millis()),
                            ))
                        })
                    },
                },
                Column {
                    heading: tr::admin::invite(),
                    width: Width::Fixed(120.),
                    numeric: false,
                    sort: None,
                    cell: Rc::new(|entry, _, cx| {
                        let code = entry.registered_with.clone().unwrap_or_default();
                        Cell::labelled(div().code_font(cx).text_xs().child(code.clone()), code)
                    }),
                },
                Column {
                    heading: tr::admin::roles_column(),
                    width: Width::Share(1.5),
                    numeric: false,
                    sort: None,
                    cell: {
                        let users = users.clone();
                        Rc::new(move |entry, _, cx| {
                            users
                                .upgrade()
                                .map(|users| Cell::element(Users::roles_cell(&users, entry, cx)))
                                .unwrap_or_else(|| Cell::text(String::new()))
                        })
                    },
                },
                Column {
                    heading: tr::admin::actions(),
                    width: Width::Share(2.),
                    numeric: false,
                    sort: None,
                    cell: {
                        let users = users.clone();
                        Rc::new(move |entry, _, cx| {
                            users
                                .upgrade()
                                .map(|users| Cell::element(Users::actions_cell(&users, entry, cx)))
                                .unwrap_or_else(|| Cell::text(String::new()))
                        })
                    },
                },
            ],
            default_sort: Some(NEWEST_FIRST),
        };
        let directory_sync = sync.clone();
        let directory = cx.new(|cx| {
            let mut directory = Directory::new(directory_sync, shape, load(false), window, cx);
            let users = users.clone();
            directory.set_controls(move |_, cx| {
                users
                    .upgrade()
                    .map(|users| Users::controls(&users, cx))
                    .unwrap_or_else(|| div().into_any_element())
            });
            directory
        });
        let mut roles = Read::default();
        roles.start(
            cx,
            &sync,
            |users: &mut Users| &mut users.roles,
            read_roles(sync.clone()),
        );
        Users {
            sync,
            io,
            navigate,
            directory,
            roles,
            banned_only: false,
            held: HashMap::new(),
            errors: HashMap::new(),
            lifting: HashSet::new(),
            deleting: HashMap::new(),
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.held.clear();
        self.directory
            .update(cx, |directory, cx| directory.reload(cx));
    }

    /// The banned-only filter beside the search, and, for holders of Ban users, Ban by join
    /// time, after whose ban the directory is read again.
    fn controls(users: &Entity<Users>, cx: &mut App) -> AnyElement {
        let (banned_only, sync, io) = {
            let users = users.read(cx);
            (users.banned_only, users.sync.clone(), users.io.clone())
        };
        let may_ban = has(&sync, DeploymentPermission::BanUsers);
        let toggled = users.downgrade();
        let ended = users.downgrade();
        h_flex()
            .gap_2()
            .child(
                Button::new("admin-users-banned-only")
                    .outline()
                    .small()
                    .px_3()
                    .when(!banned_only, |button| {
                        button.text_color(cx.tokens().ink_muted)
                    })
                    .label(tr::deployments::banned_only())
                    .toggled(banned_only)
                    .on_click(move |_, _, cx| {
                        let _ = toggled.update(cx, |users, cx| {
                            users.banned_only = !users.banned_only;
                            let only = users.banned_only;
                            users
                                .directory
                                .update(cx, |directory, cx| directory.set_load(load(only), cx));
                            cx.notify();
                        });
                    }),
            )
            .when(may_ban, |controls| {
                controls.child(
                    Button::new("admin-users-bulk-ban")
                        .outline()
                        .label(tr::bulk_ban::open())
                        .on_click(move |_, window, cx| {
                            let ended = ended.clone();
                            open_bulk_ban(
                                &sync,
                                &io,
                                BulkBanFrom::Deployment,
                                Some(Rc::new(move |_, cx| {
                                    let _ = ended.update(cx, |users, cx| users.reload(cx));
                                })),
                                window,
                                cx,
                            )
                        }),
                )
            })
            .into_any_element()
    }

    /// A person's picture and name, which open their card with what the caller may do to them
    /// beneath the rest ([`Users::card_extra`]), with their handle beneath and a bot marked.
    fn name_cell(&self, users: WeakEntity<Users>, entry: &AdminUserEntry, cx: &App) -> Cell {
        let tokens = cx.tokens();
        let name = name_of(entry);
        let handle = match &entry.home_domain {
            None => entry.name.clone(),
            Some(domain) => format!("{}@{domain}", entry.name),
        };
        let (sync, user) = (self.sync.clone(), entry.id);
        Cell::element(
            div()
                .id(SharedString::from(format!("admin-user-card-{}", entry.id)))
                .role(Role::Button)
                .aria_label(tr::admin::open_card(&name))
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .min_w_0()
                .rounded_md()
                .cursor_pointer()
                .tab_index(0)
                .hover(|name| name.underline())
                .focus_visible(|name| name.underline())
                .on_click(move |event, window, cx| {
                    let at = profile_card::at_click(event);
                    let extra = Users::card_extra(users.clone(), user);
                    profile_card::open_with_extra(&sync, user, at, extra, window, cx)
                })
                .child(avatar(&name, entry.icon, AvatarSize::Sm, &self.sync, cx))
                .child(
                    v_flex()
                        .min_w_0()
                        .child(
                            div()
                                .flex_row_dir(cx)
                                .items_center()
                                .gap_1()
                                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
                                .when(entry.bot, |line| {
                                    line.child(badge(
                                        SharedString::from(format!("admin-user-bot-{}", entry.id)),
                                        tr::bots::badge(),
                                        cx,
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(tokens.ink_muted)
                                .child(handle),
                        ),
                )
                .test_support(),
        )
    }

    /// What the caller may do to someone across the deployment, on a plane at the end of their
    /// card (`UserCardName`'s `actions`): under "On this server", their deployment roles and, for
    /// those who may act on users or while only the banned are listed, the row's actions. It is
    /// drawn from the person's row as it stands, so the card and the row show one state, and it
    /// goes once a read of the directory leaves them out.
    fn card_extra(users: WeakEntity<Users>, user: UserId) -> Extra {
        let draw = {
            let users = users.clone();
            Rc::new(move |_: &mut Window, cx: &mut App| {
                let users = users.upgrade()?;
                let this = users.read(cx);
                let entry = this
                    .directory
                    .read(cx)
                    .row(|entry| entry.id == user)?
                    .clone();
                let acts = this.banned_only
                    || has(&this.sync, DeploymentPermission::ModerateCommunities)
                    || has(&this.sync, DeploymentPermission::BanUsers)
                    || has(&this.sync, DeploymentPermission::ManageDeploymentSettings);
                Some(
                    v_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(cx.tokens().ink_muted)
                                .child(tr::admin::on_this_server()),
                        )
                        .child(Users::roles_cell(&users, &entry, cx))
                        .when(acts, |plane| {
                            plane.child(Users::actions_cell(&users, &entry, cx))
                        })
                        .into_any_element(),
                )
            }) as DrawExtra
        };
        // The directory is told of every change to a row's roles, ban, and errors; `Users` of
        // the roles' read.
        let follow = Rc::new(move |cx: &mut Context<ProfileCard>| {
            let Some(users) = users.upgrade() else {
                return Vec::new();
            };
            let directory = users.read(cx).directory.clone();
            vec![
                cx.observe(&users, |_, _, cx| cx.notify()),
                cx.observe(&directory, |_, _, cx| cx.notify()),
            ]
        });
        Extra { draw, follow }
    }

    /// The deployment roles someone holds, highest first, and, for those who may change them, a
    /// menu of the roles below the caller's highest to give or take (`UserRoles`).
    fn roles_cell(users: &Entity<Users>, entry: &AdminUserEntry, cx: &App) -> AnyElement {
        let this = users.read(cx);
        let held = this
            .held
            .get(&entry.id)
            .cloned()
            .unwrap_or(entry.roles.clone());
        let Some((roles, access)) = this.roles.data.as_ref() else {
            return div().into_any_element();
        };
        let me = this.sync.store().my_user_id() == Some(entry.id);
        let giving = RoleGiving {
            roles,
            mine: access,
        };
        let name = name_of(entry);
        let label = tr::admin::deployment_role_of(&name);
        let chips = roles
            .iter()
            .rev()
            .filter(|role| held.contains(&role.id))
            .map(|role| {
                div()
                    .px_2()
                    .py(px(2.))
                    .rounded_full()
                    .border_1()
                    .border_color(cx.tokens().line)
                    .text_xs()
                    .child(role.name.clone())
            });
        let picker = giving.may_change(&held, me).then(|| {
            let offered: Vec<(DeploymentRole, bool, bool)> = roles
                .iter()
                .rev()
                .map(|role| {
                    (
                        role.clone(),
                        held.contains(&role.id),
                        giving.may_toggle(role, &held),
                    )
                })
                .collect();
            let (users, user) = (users.downgrade(), entry.id);
            Button::new(SharedString::from(format!("admin-user-roles-{}", entry.id)))
                .outline()
                .xsmall()
                .icon(Icon::PencilSimple.sized(12.))
                .tooltip(label.clone())
                .accessibility_label(label.clone())
                .named_menu(label, move |menu, _, _| {
                    offered.iter().fold(menu, |menu, (role, holds, may)| {
                        let (users, role_id, holds) = (users.clone(), role.id, *holds);
                        menu.item(
                            PopupMenuItem::new(role.name.clone())
                                .checked(holds)
                                .disabled(!may)
                                .on_click(move |_, window, cx| {
                                    let _ = users.update(cx, |users, cx| {
                                        users.set_role(user, role_id, !holds, window, cx)
                                    });
                                }),
                        )
                    })
                })
        });
        div()
            .flex_row_dir(cx)
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(chips)
            .children(picker)
            .into_any_element()
    }

    fn set_role(
        &mut self,
        user: UserId,
        role: DeploymentRoleId,
        give: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.errors.remove(&user);
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |users, cx| {
            let done = sync.set_user_deployment_role(user, role, give).await;
            let _ = users.update(cx, |users, cx| {
                match done {
                    Ok(()) => {
                        let read = users
                            .directory
                            .read(cx)
                            .row(|entry| entry.id == user)
                            .map(|entry| entry.roles.clone())
                            .unwrap_or_default();
                        let held = users.held.entry(user).or_insert(read);
                        held.retain(|each| *each != role);
                        if give {
                            held.push(role);
                        }
                    }
                    Err(error) => {
                        users
                            .errors
                            .insert(user, failure_text(&error, sync.client().base_url()));
                    }
                }
                users.directory.update(cx, |_, cx| cx.notify());
            });
        })
        .detach();
    }

    /// What the caller may do to a user across the deployment (`UserActions`): open their DMs,
    /// ban them or lift their ban, and delete a bot whose owner is gone, each for those who may.
    fn actions_cell(users: &Entity<Users>, entry: &AdminUserEntry, cx: &App) -> AnyElement {
        let this = users.read(cx);
        let sync = &this.sync;
        let moderator = has(sync, DeploymentPermission::ModerateCommunities);
        let ban_users = has(sync, DeploymentPermission::BanUsers);
        let delete_ownerless = has(sync, DeploymentPermission::ManageDeploymentSettings);
        let me = sync.store().my_user_id() == Some(entry.id);
        let name = name_of(entry);
        let tokens = cx.tokens();
        let weak = users.downgrade();
        let dms = moderator.then(|| {
            let (weak, user, name) = (weak.clone(), entry.id, name.clone());
            Button::new(SharedString::from(format!("admin-user-dms-{}", entry.id)))
                .outline()
                .xsmall()
                .px_3()
                .label(tr::admin::user_dms())
                .accessibility_label(tr::admin::user_dms_heading(&name))
                .on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |users, cx| {
                        users.open_dms(user, name.clone(), window, cx)
                    });
                })
        });
        let banned = entry.ban.as_ref().map(|ban| {
            let said = match ban.until {
                None => tr::deployments::banned(),
                Some(until) => tr::deployments::banned_until(figures::day(
                    this.io.local_time(until.timestamp_millis()),
                )),
            };
            crate::spoken::said(
                SharedString::from(format!("admin-user-banned-{}", entry.id)),
                said,
            )
            .text_xs()
            .text_color(tokens.danger)
        });
        let ban = (ban_users && (!me || entry.ban.is_some())).then(|| {
            let (weak, entry) = (weak.clone(), entry.clone());
            if entry.ban.is_some() {
                let lifting = this.lifting.contains(&entry.id);
                Button::new(SharedString::from(format!("admin-user-lift-{}", entry.id)))
                    .outline()
                    .xsmall()
                    .px_3()
                    .label(tr::deployments::lift_ban())
                    .accessibility_label(tr::deployments::lift_ban_label(&name))
                    .disabled(lifting)
                    .on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |users, cx| users.lift(entry.id, window, cx));
                    })
            } else {
                Button::new(SharedString::from(format!("admin-user-ban-{}", entry.id)))
                    .outline()
                    .xsmall()
                    .px_3()
                    .danger()
                    .label(tr::members::ban())
                    .accessibility_label(tr::deployments::ban_label(&name))
                    .on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |users, cx| users.open_ban(&entry, window, cx));
                    })
            }
        });
        let ownerless = (delete_ownerless && entry.bot && entry.bot_owner.is_none()).then(|| {
            let state = this.deleting.get(&entry.id).copied();
            if state == Some(Deleting::Deleted) {
                return crate::spoken::said(
                    SharedString::from(format!("admin-bot-deleted-{}", entry.id)),
                    tr::bots::deleted(),
                )
                .text_xs()
                .text_color(tokens.ink_muted)
                .into_any_element();
            }
            let confirming = state.is_some();
            let (weak, user) = (weak.clone(), entry.id);
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(tokens.ink_muted)
                        .child(tr::bots::owner_gone()),
                )
                .child(
                    Button::new(SharedString::from(format!("admin-bot-delete-{}", entry.id)))
                        .map(|button| {
                            if confirming {
                                button.danger()
                            } else {
                                button.outline().danger()
                            }
                        })
                        .label(if confirming {
                            tr::bots::delete_named(&name)
                        } else {
                            tr::bots::delete()
                        })
                        .disabled(state == Some(Deleting::Pending))
                        .on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |users, cx| users.delete_bot(user, window, cx));
                        }),
                )
                .into_any_element()
        });
        let error = this.errors.get(&entry.id).cloned();
        v_flex()
            .gap_1()
            .children(banned)
            .child(
                div()
                    .flex_row_dir(cx)
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .children(dms)
                    .children(ban)
                    .children(ownerless),
            )
            .children(failed(
                SharedString::from(format!("admin-user-failed-{}", entry.id)),
                error,
                cx,
            ))
            .into_any_element()
    }

    fn lift(&mut self, user: UserId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.lifting.insert(user) {
            return;
        }
        self.errors.remove(&user);
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |users, cx| {
            let done = sync.lift_user_ban(user).await;
            let _ = users.update(cx, |users, cx| {
                users.lifting.remove(&user);
                match done {
                    Ok(()) => users.reload(cx),
                    Err(error) => {
                        users
                            .errors
                            .insert(user, failure_text(&error, sync.client().base_url()));
                        users.directory.update(cx, |_, cx| cx.notify());
                    }
                }
            });
        })
        .detach();
        self.directory.update(cx, |_, cx| cx.notify());
    }

    /// Deletes a bot whose owner is gone, on a second press that confirms it.
    fn delete_bot(&mut self, user: UserId, window: &mut Window, cx: &mut Context<Self>) {
        match self.deleting.get(&user) {
            None => {
                self.deleting.insert(user, Deleting::Confirming);
                self.directory.update(cx, |_, cx| cx.notify());
                return;
            }
            Some(Deleting::Confirming) => {}
            Some(Deleting::Pending | Deleting::Deleted) => return,
        }
        self.deleting.insert(user, Deleting::Pending);
        self.errors.remove(&user);
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |users, cx| {
            let done = sync.delete_bot(user).await;
            let _ = users.update(cx, |users, cx| {
                match done {
                    Ok(()) => {
                        users.deleting.insert(user, Deleting::Deleted);
                    }
                    Err(error) => {
                        users.deleting.insert(user, Deleting::Confirming);
                        users
                            .errors
                            .insert(user, failure_text(&error, sync.client().base_url()));
                    }
                }
                users.directory.update(cx, |_, cx| cx.notify());
            });
        })
        .detach();
        self.directory.update(cx, |_, cx| cx.notify());
    }

    fn open_ban(&mut self, entry: &AdminUserEntry, window: &mut Window, cx: &mut Context<Self>) {
        let name = name_of(entry);
        let banned = Some(cx.entity().downgrade());
        open_user_ban(
            &self.sync, &self.io, entry.id, name, entry.bot, banned, window, cx,
        );
    }

    fn open_dms(
        &mut self,
        user: UserId,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = tr::admin::user_dms_heading(&name);
        let (sync, navigate) = (self.sync.clone(), self.navigate.clone());
        let list = cx.new(|cx| UserDms::new(sync, navigate, user, cx));
        dialogs::open(window, cx, Enter::Nothing, move |dialog_box, _, _| {
            dialog_box
                .title(title.clone())
                .w(px(360.))
                .child(list.clone())
        });
    }
}

impl Render for Users {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex().gap_4().child(self.directory.clone())
    }
}

/// Opens [`UserBan`] for `user`, shown as `name`; `banned`, a directory listing them, is read
/// again once they are banned.
#[allow(clippy::too_many_arguments)]
pub(crate) fn open_user_ban(
    sync: &Sync,
    io: &Io,
    user: UserId,
    name: String,
    bot: bool,
    banned: Option<WeakEntity<Users>>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = tr::deployments::ban_heading(&name);
    let (sync, io) = (sync.clone(), io.clone());
    let dialog = cx.new(|cx| UserBan::new(sync, io, user, name, bot, banned, window, cx));
    dialogs::open(window, cx, Enter::Nothing, move |dialog_box, _, _| {
        dialog_box
            .title(title.clone())
            .w(px(520.))
            .child(dialog.clone())
    });
}

/// Bans someone from the whole deployment (`UserBanDialog`): a reason they are told when they
/// try to sign in, how long for, for a holder of Remove content whether their messages
/// everywhere from the last hour or day go with them, and for a bot whether its owner is banned
/// too. A ban already standing on them, read as it opens, is shown, and banning again replaces
/// it. Done, it says so in a toast and closes.
pub struct UserBan {
    sync: Sync,
    io: Io,
    user: UserId,
    name: String,
    bot: bool,
    with_owner: bool,
    fields: Entity<BanFields>,
    standing: Option<AdminUserBan>,
    pending: bool,
    error: Option<String>,
    banned: Option<WeakEntity<Users>>,
    _standing: Task<()>,
}

impl UserBan {
    #[allow(clippy::too_many_arguments)]
    fn new(
        sync: Sync,
        io: Io,
        user: UserId,
        name: String,
        bot: bool,
        banned: Option<WeakEntity<Users>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let deleting = has(&sync, DeploymentPermission::RemoveContent);
        let fields = cx.new(|cx| {
            BanFields::new(&sync, BanChoice::default(), deleting, window, cx).for_deployment()
        });
        let reader = sync.clone();
        // Unread, the dialog bans as it would anyway; the read only shows what that replaces.
        let standing = cx.spawn(async move |dialog, cx| {
            if let Ok(standing) = reader.user_ban(user).await {
                let _ = dialog.update(cx, |dialog, cx| {
                    dialog.standing = standing;
                    cx.notify();
                });
            }
        });
        UserBan {
            sync,
            io,
            user,
            name,
            bot,
            with_owner: false,
            fields,
            standing: None,
            pending: false,
            error: None,
            banned,
            _standing: standing,
        }
    }

    fn ban(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let deleting = has(&self.sync, DeploymentPermission::RemoveContent);
        let Some(terms) = self
            .fields
            .read(cx)
            .choice(cx)
            .terms::<UserBanRequestReason>(deleting)
        else {
            return;
        };
        let request = UserBanRequest {
            reason: terms.reason,
            duration_seconds: terms.duration_seconds,
            delete_messages_seconds: terms.delete_messages_seconds,
            with_owner: Some(self.bot && self.with_owner),
        };
        self.pending = true;
        self.error = None;
        let (sync, user) = (self.sync.clone(), self.user);
        cx.spawn_in(window, async move |dialog, cx| {
            let done = sync.ban_user(user, &request).await;
            let _ = dialog.update_in(cx, |dialog, window, cx| match done {
                Ok(outcome) => {
                    let said = if outcome.deleted_messages > 0 {
                        tr::deployments::banned_and_deleted(&dialog.name, outcome.deleted_messages)
                    } else {
                        tr::deployments::banned_named(&dialog.name)
                    };
                    window.close_dialog(cx);
                    window.push_notification(Notification::new().message(said), cx);
                    if let Some(banned) = &dialog.banned {
                        let _ = banned.update(cx, |users, cx| users.reload(cx));
                    }
                }
                Err(error) => {
                    dialog.pending = false;
                    dialog.error = Some(failure_text(&error, dialog.sync.client().base_url()));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn standing(&self, cx: &App) -> Option<Div> {
        let ban = self.standing.as_ref()?;
        let set = when(&self.io, ban.banned_at.timestamp_millis());
        Some(
            v_flex()
                .gap_1()
                .px_3()
                .py_2()
                .rounded_md()
                .border_1()
                .border_color(cx.tokens().danger)
                .text_sm()
                .child(tr::members::standing_ban(set))
                .child(hint(
                    ban_terms_line(
                        &self.io,
                        ban.until.map(|until| until.timestamp_millis()),
                        ban.reason.as_deref(),
                    ),
                    cx,
                ))
                .child(hint(tr::members::standing_ban_replace(), cx)),
        )
    }
}

impl Render for UserBan {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = match (self.standing.is_some(), self.pending) {
            (true, true) => tr::members::replacing_ban(),
            (true, false) => tr::members::replace_ban(),
            (false, true) => tr::members::banning(),
            (false, false) => tr::members::ban_now(),
        };
        v_flex()
            .gap_3()
            .child(hint(tr::deployments::ban_hint(), cx))
            .children(self.standing(cx))
            .child(self.fields.clone())
            .when(self.bot, |dialog| {
                dialog.child(
                    v_flex()
                        .gap_1()
                        .child(
                            Checkbox::new("user-ban-with-owner")
                                .label(tr::deployments::ban_with_owner())
                                .checked(self.with_owner)
                                .on_click(cx.listener(|dialog, checked: &bool, _, cx| {
                                    dialog.with_owner = *checked;
                                    cx.notify();
                                })),
                        )
                        .child(hint(tr::deployments::ban_with_owner_hint(), cx).pl(px(24.))),
                )
            })
            .children(failed("user-ban-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("user-ban-confirm")
                        .danger()
                        .label(label)
                        .disabled(self.pending)
                        .on_click(cx.listener(|dialog, _, window, cx| dialog.ban(window, cx))),
                ),
            )
    }
}

/// For a moderator: someone's DMs, most recently active first, each opening it, a page at a time
/// (`UserDmList`). They are read when the list opens, and again each time it does; the
/// deployment logs the listing.
pub struct UserDms {
    sync: Sync,
    navigate: Navigate,
    load: LoadPage<Channel>,
    log: CursorLog<Channel>,
}

impl UserDms {
    fn new(sync: Sync, navigate: Navigate, user: UserId, cx: &mut Context<Self>) -> Self {
        let reader = sync.clone();
        let load: LoadPage<Channel> = Rc::new(move |cursor| {
            let reader = reader.clone();
            async move { reader.user_dms(user, cursor).await }.boxed_local()
        });
        let mut log = CursorLog::default();
        log.reload(cx, &sync, |dms: &mut UserDms| &mut dms.log, &load);
        UserDms {
            sync,
            navigate,
            load,
            log,
        }
    }
}

impl Render for UserDms {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let store = self.sync.store();
        let links: Vec<AnyElement> = self
            .log
            .entries
            .iter()
            .map(|dm| {
                let title = dm_title_of(&store, dm);
                let (navigate, channel) = (self.navigate.clone(), dm.id);
                div()
                    .id(SharedString::from(format!("admin-dm-{}", dm.id)))
                    .test_support()
                    .role(Role::Link)
                    .aria_label(title.clone())
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_sm()
                    .truncate()
                    .cursor_pointer()
                    .hover(|link| link.bg(tokens.surface_hover))
                    .tab_index(0)
                    .focus_visible(|link| link.bg(tokens.surface_hover))
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        navigate(
                            Destination::Channel {
                                community: None,
                                channel,
                                message: None,
                                thread: None,
                            },
                            window,
                            cx,
                        );
                    })
                    .child(title)
                    .into_any_element()
            })
            .collect();
        drop(store);
        let empty = !self.log.loading && self.log.error.is_none() && self.log.entries.is_empty();
        v_flex()
            .gap_1()
            .child(hint(tr::admin::user_dms_hint(), cx))
            .children(links)
            .when(self.log.loading, |list| {
                list.child(
                    waiting::loading("admin-dms-loading").gap_1().children(
                        [160., 112., 192., 128.]
                            .into_iter()
                            .take(if self.log.entries.is_empty() { 4 } else { 2 })
                            .map(|width| {
                                div()
                                    .px_2()
                                    .py_1()
                                    .child(waiting::skeleton().h(px(20.)).w(px(width)))
                            }),
                    ),
                )
            })
            .children(failed("admin-dms-failed", self.log.error.clone(), cx))
            .when(empty, |list| list.child(hint(tr::admin::no_dms(), cx)))
            .when(!self.log.loading && self.log.has_more(), |list| {
                list.child(
                    Button::new("admin-dms-more")
                        .outline()
                        .label(tr::admin::show_more())
                        .on_click(cx.listener(|dms, _, _, cx| {
                            let (sync, load) = (dms.sync.clone(), dms.load.clone());
                            dms.log
                                .more(cx, &sync, |dms: &mut UserDms| &mut dms.log, &load);
                            cx.notify();
                        })),
                )
            })
    }
}
