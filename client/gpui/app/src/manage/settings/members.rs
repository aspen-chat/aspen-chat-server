//! Community settings' Members (`MembersPanel.tsx`, `BannedList.tsx`): the member sample, or,
//! for those who may search every member, whoever the search finds, each called by their
//! nickname with their display name beside it. Those who may assign roles change a member's
//! roles below their own highest; those who may remove members, ban them, or clear nicknames do
//! so to anyone ranked below them, never the owner. Holders of Ban members also ban many at once
//! by when they joined, and see and lift the bans that stand; holders of Manage calls see and
//! lift the community's mutes in calls (`calls::muted_list`).

use crate::failure::failure_text;
use crate::icons::Icon;
use crate::manage::bans::{ban_terms_line, open_ban, open_bulk_ban};
use crate::manage::colors::{name_color, role_color};
use crate::manage::search::{MemberSearch, Offered};
use crate::manage::{failed, hint, labelled};
use crate::named_menu::NamedDropdownMenu as _;
use crate::profile_card::Place;
use crate::replies::person_name;
use crate::settings_search::{Setting, anchor};
use crate::spoken;
use crate::waiting;
use aspen_client_core::community_settings::{
    BanChoice, BulkBanFrom, assignable_roles, member_moderation,
};
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::store::PagedList;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::permissions::Permissions;
use aspen_wire::{CommunityId, RoleId, UserId};
use futures::future::LocalBoxFuture;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Icon as KitIcon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// How often the banned list lets go of bans whose end has passed, which no event announces.
const EXPIRY_CHECK: Duration = Duration::from_secs(30);

pub struct Members {
    sync: Sync,
    io: Io,
    community: CommunityId,
    query: Entity<InputState>,
    search: Entity<MemberSearch>,
    /// Whose removal is being asked about.
    confirming: Option<UserId>,
    /// Requests on their way, by the member they act on, or the ban they lift.
    pending: HashSet<UserId>,
    /// Why the last request about each member, or each ban, failed.
    errors: HashMap<UserId, String>,
    bans_error: Option<String>,
    /// Who is muted in calls, made when the reader holds Manage calls and let go when they lose
    /// it, so a list gained while the page is open loads then.
    voice_muted: Option<Entity<crate::calls::muted_list::MutedList>>,
    _bans: Task<()>,
    _events: [Subscription; 2],
}

impl Members {
    pub fn new(
        sync: Sync,
        io: Io,
        community: CommunityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx));
        let search = cx.new(|cx| MemberSearch::new(sync.clone(), community, cx));
        let typed = cx.subscribe_in(
            &query,
            window,
            |members, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = input.read(cx).value().to_string();
                    members
                        .search
                        .update(cx, |search, cx| search.typed(&text, cx));
                }
            },
        );
        let found = cx.observe(&search, |_, _, cx| cx.notify());
        let loader = sync.clone();
        let bans = cx.spawn(async move |members, cx| {
            let may_ban = loader
                .store()
                .access(community)
                .is_some_and(|access| access.has(Permissions::BAN_MEMBERS));
            if may_ban {
                let loaded = loader.load_bans(community, false).await;
                let _ = members.update(cx, |members, cx| {
                    members.bans_error = loaded
                        .err()
                        .map(|error| failure_text(&error, members.sync.client().base_url()));
                    cx.notify();
                });
            }
            // A ban whose end passes leaves the list by the server's clock.
            loop {
                cx.background_executor().timer(EXPIRY_CHECK).await;
                if members.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        Members {
            sync,
            io,
            community,
            query,
            search,
            confirming: None,
            pending: HashSet::new(),
            errors: HashMap::new(),
            bans_error: None,
            voice_muted: None,
            _bans: bans,
            _events: [typed, found],
        }
    }

    /// Runs a request about `user`, saying under their row why it failed, and in a toast
    /// `done` once it is done.
    fn act(
        &mut self,
        user: UserId,
        done: Option<String>,
        work: LocalBoxFuture<'static, Result<(), aspen_client_core::net::Error>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.pending.insert(user) {
            return;
        }
        self.errors.remove(&user);
        cx.spawn_in(window, async move |members, cx| {
            let result = work.await;
            let _ = members.update_in(cx, |members, window, cx| {
                members.pending.remove(&user);
                match result {
                    Ok(()) => {
                        if let Some(done) = done {
                            window.push_notification(Notification::new().message(done), cx);
                        }
                    }
                    Err(error) => {
                        members
                            .errors
                            .insert(user, failure_text(&error, members.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_role(
        &mut self,
        user: UserId,
        role: RoleId,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (sync, community) = (self.sync.clone(), self.community);
        self.act(
            user,
            None,
            Box::pin(async move { sync.set_member_role(community, user, role, held).await }),
            window,
            cx,
        );
    }

    fn remove(&mut self, user: UserId, window: &mut Window, cx: &mut Context<Self>) {
        self.confirming = None;
        let (sync, community) = (self.sync.clone(), self.community);
        self.act(
            user,
            None,
            Box::pin(async move { sync.remove_member(community, user).await }),
            window,
            cx,
        );
    }

    fn clear_nickname(&mut self, user: UserId, window: &mut Window, cx: &mut Context<Self>) {
        let (sync, community) = (self.sync.clone(), self.community);
        self.act(
            user,
            Some(tr::profile::nickname_cleared()),
            Box::pin(async move { sync.clear_nickname(community, user).await }),
            window,
            cx,
        );
    }

    fn lift(&mut self, user: UserId, window: &mut Window, cx: &mut Context<Self>) {
        let (sync, community) = (self.sync.clone(), self.community);
        self.act(
            user,
            None,
            Box::pin(async move { sync.lift_ban(community, user).await }),
            window,
            cx,
        );
    }

    fn more_bans(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (sync, community) = (self.sync.clone(), self.community);
        cx.spawn_in(window, async move |members, cx| {
            let loaded = sync.load_bans(community, true).await;
            let _ = members.update(cx, |members, cx| {
                members.bans_error = loaded
                    .err()
                    .map(|error| failure_text(&error, members.sync.client().base_url()));
                cx.notify();
            });
        })
        .detach();
    }

    fn row(&self, at: usize, user: UserId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let store = self.sync.store();
        let held_user = store.user(user)?;
        let community = store.community(self.community)?;
        let me = store.my_user_id() == Some(user);
        let owner = community.owner == Some(user);
        let display = shown_name(held_user).to_owned();
        let nickname = store.nickname(self.community, user).map(str::to_owned);
        let name = nickname.clone().unwrap_or_else(|| display.clone());
        let mine = store.access(self.community);
        let theirs = store.access_of(self.community, user);
        let moderation = member_moderation(mine.as_ref(), me, owner, theirs.as_ref());
        let roles = store.roles(self.community);
        let assignable =
            assignable_roles(mine.as_ref(), me, community, user, theirs.as_ref(), &roles);
        let held: Vec<RoleId> = store
            .member_roles(self.community, user)
            .map(|held| held.to_vec())
            .unwrap_or_default();
        let tags = roles
            .iter()
            .filter(|role| !role.everyone && held.contains(&role.id))
            .map(|role| {
                let colored = role_color(&self.sync, role.hue, cx);
                div()
                    .px_2()
                    .rounded_full()
                    .border_1()
                    .border_color(colored.unwrap_or(theme.border))
                    .text_xs()
                    .text_color(colored.unwrap_or(theme.muted_foreground))
                    .child(role.name.clone())
            });
        let pending = self.pending.contains(&user);
        let community_name = community.name.clone();

        let role_picker = (!assignable.take.is_empty()).then(|| {
            // Highest first; only those below the caller's highest can change.
            let choices: Vec<(RoleId, String, bool, bool)> = roles
                .iter()
                .rev()
                .filter(|role| !role.everyone && role.bot.is_none())
                .map(|role| {
                    let has = held.contains(&role.id);
                    let changes = if has {
                        assignable.take.contains(&role.id)
                    } else {
                        assignable.give.contains(&role.id)
                    };
                    (role.id, role.name.clone(), has, changes)
                })
                .collect();
            let view = cx.entity().downgrade();
            Button::new(("member-roles", at))
                .outline()
                .small()
                .label(tr::members::edit_roles())
                .icon(KitIcon::new(Icon::CaretDown).xsmall())
                .accessibility_label(tr::members::roles_of(&name))
                .disabled(pending)
                .named_menu(tr::members::roles_of(&name), move |menu, _, _| {
                    choices
                        .iter()
                        .fold(menu, |menu, (role, role_name, has, changes)| {
                            let (view, role, has) = (view.clone(), *role, *has);
                            menu.item(
                                PopupMenuItem::new(role_name.clone())
                                    .checked(has)
                                    .disabled(!changes)
                                    .on_click(move |_, window, cx| {
                                        let _ = view.update(cx, |members: &mut Members, cx| {
                                            members.set_role(user, role, !has, window, cx)
                                        });
                                    }),
                            )
                        })
                })
        });
        let clear = (moderation.may_clear_nickname && nickname.is_some()).then(|| {
            Button::new(("member-clear-nickname", at))
                .outline()
                .small()
                .label(tr::profile::clear_nickname())
                .accessibility_label(tr::profile::clear_nickname_label(&name))
                .disabled(pending)
                .on_click(cx.listener(move |members, _, window, cx| {
                    members.clear_nickname(user, window, cx)
                }))
        });
        let ban = moderation.may_ban.then(|| {
            let (sync, io, community, name) = (
                self.sync.clone(),
                self.io.clone(),
                self.community,
                name.clone(),
            );
            Button::new(("member-ban", at))
                .outline()
                .small()
                .text_color(theme.danger)
                .label(tr::members::ban())
                .accessibility_label(tr::members::ban_heading(&name))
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
                })
        });
        let confirming = self.confirming == Some(user);
        let remove = moderation.may_remove.then(|| {
            let button = Button::new(("member-remove", at))
                .small()
                .label(if pending {
                    tr::members::removing()
                } else {
                    tr::members::remove()
                })
                .disabled(pending);
            if confirming {
                button.danger().on_click(
                    cx.listener(move |members, _, window, cx| members.remove(user, window, cx)),
                )
            } else {
                button
                    .outline()
                    .text_color(theme.danger)
                    .on_click(cx.listener(move |members, _, _, cx| {
                        members.confirming = Some(user);
                        cx.notify();
                    }))
            }
        });
        let mut shown = name.clone();
        if nickname.is_some() {
            shown = format!("{shown} · {display}");
        }
        if me {
            shown = format!("{shown} ({})", tr::members::you());
        }
        Some(
            v_flex()
                .id(("member", at))
                .role(gpui_kit::Role::ListItem)
                .aria_label(name.clone())
                .gap_1()
                .px_2()
                .py_1()
                .rounded_md()
                .child(
                    h_flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            crate::profile_card::picture_button(
                                ("member-picture", at),
                                &self.sync,
                                user,
                                &name,
                                held_user.icon,
                                Place {
                                    community: Some(self.community),
                                    channel: None,
                                },
                                cx,
                            )
                            .flex_none(),
                        )
                        .child(
                            crate::profile_card::name_button(
                                ("member-name", at),
                                &self.sync,
                                user,
                                shown,
                                Place {
                                    community: Some(self.community),
                                    channel: None,
                                },
                            )
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .when_some(
                                name_color(&self.sync, user, Some(self.community), cx),
                                |name, color| name.text_color(color),
                            ),
                        )
                        .children(owner.then(|| {
                            h_flex()
                                .gap_1()
                                .items_center()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(KitIcon::new(Icon::CrownSimple).xsmall())
                                .child(tr::members::owner())
                        }))
                        .child(h_flex().flex_wrap().gap_1().children(tags))
                        .child(
                            h_flex()
                                .ml_auto()
                                .gap_2()
                                .children(role_picker)
                                .children(clear)
                                .children(ban)
                                .children(remove),
                        ),
                )
                .children(
                    confirming
                        .then(|| hint(tr::members::remove_confirm(&name, community_name), cx)),
                )
                .children(failed("member-failed", self.errors.get(&user).cloned(), cx))
                .test_support()
                .into_any_element(),
        )
    }

    fn banned(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let store = self.sync.store();
        let now = self.sync.client().server_now_ms();
        let bans = store.bans(self.community).map(|bans| {
            bans.into_iter()
                .filter(|ban| ban.until.is_none_or(|until| until.timestamp_millis() > now))
                .map(|ban| {
                    (
                        ban.user,
                        ban.until.map(|until| until.timestamp_millis()),
                        ban.reason.clone(),
                    )
                })
                .collect::<Vec<_>>()
        });
        let body = match bans {
            None => waiting::rows("banned-loading", tr::loading(), 2, waiting::SMALL_PICTURE)
                .into_any_element(),
            Some(bans) if bans.is_empty() => {
                hint(tr::members::banned_none(), cx).into_any_element()
            }
            Some(bans) => v_flex()
                .id("banned-list")
                .role(gpui_kit::Role::List)
                .aria_label(tr::members::banned_heading())
                .gap_1()
                .children(
                    bans.into_iter()
                        .enumerate()
                        .map(|(at, (user, until, reason))| {
                            let name = person_name(user, Some(self.community), &store)
                                .unwrap_or_else(tr::loading);
                            let busy = self.pending.contains(&user);
                            v_flex()
                                .id(("banned", at))
                                .role(gpui_kit::Role::ListItem)
                                .aria_label(name.clone())
                                .gap_1()
                                .px_3()
                                .py_2()
                                .rounded_md()
                                .border_1()
                                .border_color(theme.border)
                                .child(
                                    h_flex()
                                        .gap_3()
                                        .items_center()
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .child(name),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(theme.muted_foreground)
                                                        .child(ban_terms_line(
                                                            &self.io,
                                                            until,
                                                            reason.as_deref(),
                                                        )),
                                                ),
                                        )
                                        .child(
                                            Button::new(("lift-ban", at))
                                                .outline()
                                                .small()
                                                .label(if busy {
                                                    tr::members::lifting()
                                                } else {
                                                    tr::members::lift_ban()
                                                })
                                                .disabled(busy)
                                                .on_click(cx.listener(
                                                    move |members, _, window, cx| {
                                                        members.lift(user, window, cx)
                                                    },
                                                )),
                                        ),
                                )
                                .children(failed(
                                    "lift-failed",
                                    self.errors.get(&user).cloned(),
                                    cx,
                                ))
                                .test_support()
                        }),
                )
                .into_any_element(),
        };
        let more = !store.list_complete(PagedList::Bans(self.community));
        v_flex()
            .gap_2()
            .pt_4()
            .border_t_1()
            .border_color(theme.border)
            .child(
                spoken::heading("banned-heading", 3, tr::members::banned_heading())
                    .font_weight(FontWeight::MEDIUM),
            )
            .child(body)
            .children(failed("bans-failed", self.bans_error.clone(), cx))
            .children(more.then(|| {
                Button::new("bans-more")
                    .outline()
                    .small()
                    .label(tr::show_more())
                    .on_click(cx.listener(|members, _, window, cx| members.more_bans(window, cx)))
            }))
    }
}

impl Render for Members {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let may_mute = self
            .sync
            .store()
            .access(self.community)
            .is_some_and(|access| access.has(Permissions::MANAGE_CALLS));
        match (may_mute, self.voice_muted.is_some()) {
            (true, false) => {
                let (sync, io, community) = (self.sync.clone(), self.io.clone(), self.community);
                self.voice_muted = Some(cx.new(|cx| {
                    crate::calls::muted_list::MutedList::new(sync, io, community, window, cx)
                }));
            }
            (false, true) => self.voice_muted = None,
            (true, true) | (false, false) => {}
        }
        let text = self.query.read(cx).value().trim().to_owned();
        let search = self.search.read(cx);
        let may_search = search.may_search();
        let Offered {
            users,
            searching,
            error,
        } = search.offered(&text);
        let may_ban = self
            .sync
            .store()
            .access(self.community)
            .is_some_and(|access| access.has(Permissions::BAN_MEMBERS));
        let rows: Vec<AnyElement> = users
            .iter()
            .enumerate()
            .filter_map(|(at, user)| self.row(at, *user, cx))
            .collect();
        let empty = rows.is_empty().then(|| {
            if searching {
                let (id, picture) = ("members-loading", waiting::LARGE_PICTURE);
                waiting::rows(id, tr::loading(), 4, picture).into_any_element()
            } else {
                hint(tr::members::none_found(), cx).into_any_element()
            }
        });
        let (sync, io, community) = (self.sync.clone(), self.io.clone(), self.community);
        v_flex()
            .gap_3()
            .children(may_search.then(|| {
                labelled(
                    tr::members::search_label().into(),
                    Input::new(&self.query).aria_label(tr::members::search_label()),
                )
            }))
            .child(hint(
                if !text.is_empty() && may_search {
                    tr::members::search_hint()
                } else {
                    tr::members::sample_note()
                },
                cx,
            ))
            .children(failed("members-failed", error, cx))
            .children(empty)
            .child(
                v_flex()
                    .id("members-list")
                    .role(gpui_kit::Role::List)
                    .aria_label(tr::members::list_label())
                    .gap_1()
                    .children(rows),
            )
            .children(may_ban.then(|| {
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new("bulk-ban-open")
                            .outline()
                            .label(tr::bulk_ban::open())
                            .on_click(move |_, window, cx| {
                                open_bulk_ban(
                                    &sync,
                                    &io,
                                    BulkBanFrom::Community(community),
                                    None,
                                    window,
                                    cx,
                                )
                            }),
                    )
                    .child(hint(tr::bulk_ban::open_hint(), cx).min_w_0())
            }))
            .children(may_ban.then(|| anchor(Setting::CommunityBanned, self.banned(cx), cx)))
            .children(
                self.voice_muted
                    .clone()
                    .map(|muted| anchor(Setting::CommunityVoiceMuted, muted, cx)),
            )
    }
}
