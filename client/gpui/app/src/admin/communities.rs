//! The deployment's communities (`CommunityDirectory` in `Directories.tsx`), searched by name and
//! sortable. A moderator opens any of them, or bans one (`CommunityBanDialog.tsx`): deleting it,
//! hiding or erasing what it holds, and banning its members.

use super::directory::{Column, Directory, Load, Shape};
use super::parts::{Cell, Width};
use crate::avatar::{AvatarSize, avatar};
use crate::copy_id::IdThing;
use crate::dialogs::{self, Enter};
use crate::failure::failure_text;
use crate::manage::bans::BanFields;
use crate::manage::{Send, failed, hint, labelled, open_confirm};
use crate::navigate::Navigate;
use crate::theme::ActiveTokens as _;
use aspen_client_api::{
    AdminCommunityEntry, CommunityReach, CommunityTakedown, CommunityTakedownRequest,
    MemberBanRequest, MemberBanRequestReason,
};
use aspen_client_core::admin::{
    COMMUNITIES_BY_CREATED, COMMUNITIES_BY_MEMBERS, COMMUNITIES_BY_NAME, NEWEST_FIRST,
};
use aspen_client_core::community_settings::BanChoice;
use aspen_client_core::i18n::{figures, tr};
use aspen_client_core::route::Destination;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::CommunityId;
use aspen_wire::deployment::DeploymentPermission;
use futures::FutureExt as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::RefCell;
use std::rc::Rc;

fn has(sync: &Sync, permission: DeploymentPermission) -> bool {
    sync.store()
        .deployment_permissions()
        .any(|held| held == permission)
}

pub struct Communities {
    directory: Entity<Directory<AdminCommunityEntry>>,
}

impl Communities {
    pub fn new(
        sync: Sync,
        io: Io,
        navigate: Navigate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let moderator = has(&sync, DeploymentPermission::ModerateCommunities);
        let communities = cx.entity().downgrade();
        let mut columns = vec![
            Column {
                heading: tr::admin::name(),
                width: Width::Share(2.),
                numeric: false,
                sort: Some(COMMUNITIES_BY_NAME),
                cell: {
                    let sync = sync.clone();
                    Rc::new(move |entry: &AdminCommunityEntry, _, cx| {
                        Cell::labelled(
                            div()
                                .flex_row_dir(cx)
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(avatar(&entry.name, entry.icon, AvatarSize::Sm, &sync, cx))
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(entry.name.clone()),
                                ),
                            entry.name.clone(),
                        )
                    })
                },
            },
            Column {
                heading: tr::admin::members(),
                width: Width::Fixed(112.),
                numeric: true,
                sort: Some(COMMUNITIES_BY_MEMBERS),
                cell: Rc::new(|entry: &AdminCommunityEntry, _, _| {
                    Cell::text(figures::count(entry.members))
                }),
            },
            Column {
                heading: tr::admin::created(),
                width: Width::Fixed(128.),
                numeric: false,
                sort: Some(COMMUNITIES_BY_CREATED),
                cell: {
                    let io = io.clone();
                    Rc::new(move |entry: &AdminCommunityEntry, _, _| {
                        Cell::text(figures::day(
                            io.local_time(entry.created_at.timestamp_millis()),
                        ))
                    })
                },
            },
        ];
        if moderator {
            let sync = sync.clone();
            columns.push(Column {
                heading: tr::admin::actions(),
                width: Width::Share(1.5),
                numeric: false,
                sort: None,
                cell: Rc::new(move |entry: &AdminCommunityEntry, _, cx| {
                    let (navigate, community) = (navigate.clone(), entry.id);
                    let (sync, entry, communities) =
                        (sync.clone(), entry.clone(), communities.clone());
                    Cell::element(
                        div()
                            .flex_row_dir(cx)
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new(SharedString::from(format!(
                                    "admin-community-open-{community}"
                                )))
                                .outline()
                                .xsmall()
                                .px_3()
                                .label(tr::admin::open_community())
                                .accessibility_label(tr::admin::open_community_label(&entry.name))
                                .on_click(
                                    move |_, window, cx| {
                                        navigate(Destination::Community(community), window, cx)
                                    },
                                ),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "admin-community-ban-{community}"
                                )))
                                .outline()
                                .xsmall()
                                .px_3()
                                .danger()
                                .label(tr::admin::ban_community())
                                .accessibility_label(tr::admin::ban_community_label(&entry.name))
                                .on_click(
                                    move |_, window, cx| {
                                        let banned = communities.clone();
                                        open_ban(&sync, &entry, banned, window, cx)
                                    },
                                ),
                            ),
                    )
                }),
            });
        }
        let shape = Shape {
            id: "admin-communities",
            title: tr::admin::communities(),
            search_label: tr::admin::search_communities(),
            row_key: |community: &AdminCommunityEntry| community.id.0.to_string(),
            id_thing: Some((IdThing::Community, |community: &AdminCommunityEntry| {
                community.id.0
            })),
            columns,
            default_sort: Some(NEWEST_FIRST),
        };
        let load: Load<AdminCommunityEntry> = Rc::new(|sync, query| {
            async move { sync.admin_communities(&query).await }.boxed_local()
        });
        let directory = cx.new(|cx| Directory::new(sync, shape, load, window, cx));
        Communities { directory }
    }
}

impl Render for Communities {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex().gap_4().child(self.directory.clone())
    }
}

fn open_ban(
    sync: &Sync,
    community: &AdminCommunityEntry,
    banned: WeakEntity<Communities>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = tr::admin::ban_community_heading(&community.name);
    let (sync, id, name) = (sync.clone(), community.id, community.name.clone());
    let dialog = cx.new(|cx| CommunityBan::new(sync, id, name, banned, window, cx));
    dialogs::open(window, cx, Enter::Nothing, move |dialog_box, _, _| {
        dialog_box
            .title(title.clone())
            .w(px(560.))
            .child(dialog.clone())
    });
}

/// What a takedown does with what the community held: hidden, as its owner's deletion does, or
/// erased outright.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Contents {
    Hide,
    Erase,
}

/// Takes a community down from the dashboard (`CommunityBanDialog`): it is deleted for everyone,
/// and the moderator chooses, with no choice made for them, whether everything it holds is
/// hidden or erased, and, holding Ban users, whether its members are banned from the deployment,
/// with a ban's reason, end, and (holding Remove content) deletion window. Going on asks the
/// deployment whom it reaches and confirms with that count, saying it cannot be undone; done, it
/// says so in a toast and closes.
pub struct CommunityBan {
    sync: Sync,
    community: CommunityId,
    name: String,
    contents: Option<Contents>,
    ban_members: bool,
    fields: Entity<BanFields>,
    counting: bool,
    error: Option<String>,
    banned: WeakEntity<Communities>,
}

impl CommunityBan {
    fn new(
        sync: Sync,
        community: CommunityId,
        name: String,
        banned: WeakEntity<Communities>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let deleting = has(&sync, DeploymentPermission::RemoveContent);
        let fields = cx.new(|cx| {
            BanFields::new(&sync, BanChoice::default(), deleting, window, cx).for_members()
        });
        CommunityBan {
            sync,
            community,
            name,
            contents: None,
            ban_members: false,
            fields,
            counting: false,
            error: None,
            banned,
        }
    }

    fn banning(&self) -> bool {
        self.ban_members && has(&self.sync, DeploymentPermission::BanUsers)
    }

    fn count(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.counting || self.contents.is_none() {
            return;
        }
        self.counting = true;
        self.error = None;
        let (sync, community) = (self.sync.clone(), self.community);
        cx.spawn_in(window, async move |dialog, cx| {
            let counted = sync.community_reach(community).await;
            let _ = dialog.update_in(cx, |dialog, window, cx| {
                dialog.counting = false;
                match counted {
                    Ok(reach) => dialog.confirm(&reach, window, cx),
                    Err(error) => {
                        dialog.error = Some(failure_text(&error, dialog.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The confirmation, once the reach is counted: whom it reaches, what it does with what the
    /// community held, and that it cannot be undone.
    fn explanation(&self, reach: &CommunityReach, contents: Contents) -> String {
        let mut said = vec![tr::admin::confirm_ban_community_members(
            &self.name,
            reach.members,
        )];
        if self.banning() && reach.members > 0 {
            said.push(tr::admin::confirm_ban_community_bans(reach.bannable));
        }
        said.push(match contents {
            Contents::Erase => tr::admin::confirm_ban_community_erase(),
            Contents::Hide => tr::admin::confirm_ban_community_hide(),
        });
        said.push(tr::admin::confirm_ban_community_permanent());
        said.join(" ")
    }

    /// What the takedown asks, or `None` while the choices cannot be sent.
    fn request(&self, cx: &App) -> Option<CommunityTakedownRequest> {
        let contents = self.contents?;
        let deleting = has(&self.sync, DeploymentPermission::RemoveContent);
        let ban_members = if self.banning() {
            let terms = self
                .fields
                .read(cx)
                .choice(cx)
                .terms::<MemberBanRequestReason>(deleting)?;
            Some(MemberBanRequest {
                reason: terms.reason,
                duration_seconds: terms.duration_seconds,
                delete_messages_seconds: terms.delete_messages_seconds,
            })
        } else {
            None
        };
        Some(CommunityTakedownRequest {
            erase: contents == Contents::Erase,
            ban_members,
        })
    }

    /// Asks, over this dialog, before taking the community down; done, both close and a toast
    /// says so.
    fn confirm(&mut self, reach: &CommunityReach, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(contents), Some(request)) = (self.contents, self.request(cx)) else {
            return;
        };
        let community = self.community;
        let (done, outcome) = futures::channel::oneshot::channel::<CommunityTakedown>();
        let done = Rc::new(RefCell::new(Some(done)));
        let work: Send<()> = Rc::new(move |sync, ()| {
            let (request, done) = (request.clone(), done.clone());
            async move {
                let outcome = sync.take_down_community(community, &request).await?;
                if let Some(done) = done.borrow_mut().take() {
                    let _ = done.send(outcome);
                }
                Ok(())
            }
            .boxed_local()
        });
        open_confirm(
            &self.sync,
            tr::admin::confirm_ban_community_heading(&self.name).into(),
            self.explanation(reach, contents).into(),
            tr::admin::confirm_ban_community_action(&self.name).into(),
            None,
            work,
            window,
            cx,
        );
        cx.spawn_in(window, async move |dialog, cx| {
            let Ok(outcome) = outcome.await else {
                return;
            };
            let _ = dialog.update_in(cx, |dialog, window, cx| {
                let said = if outcome.banned_members > 0 {
                    tr::admin::banned_community_and_members(&dialog.name, outcome.banned_members)
                } else {
                    tr::admin::banned_community(&dialog.name)
                };
                window.close_dialog(cx);
                window.push_notification(Notification::new().message(said), cx);
                let _ = dialog.banned.update(cx, |communities, cx| {
                    communities
                        .directory
                        .update(cx, |directory, cx| directory.reload(cx))
                });
            });
        })
        .detach();
    }
}

impl Render for CommunityBan {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let may_ban = has(&self.sync, DeploymentPermission::BanUsers);
        let selected = self.contents.map(|contents| match contents {
            Contents::Hide => 0,
            Contents::Erase => 1,
        });
        let choice = |id: &'static str, label: String, hint_text: String, cx: &App| {
            Radio::new(id).label(label).child(hint(hint_text, cx))
        };
        let tokens = cx.tokens();
        v_flex()
            .gap_3()
            .child(hint(tr::admin::ban_community_hint(), cx))
            .child(labelled(
                tr::admin::community_contents().into(),
                div()
                    .id("community-ban-contents")
                    .role(Role::RadioGroup)
                    .aria_label(tr::admin::community_contents())
                    .child(
                        RadioGroup::vertical("community-ban-contents-group")
                            .child(choice(
                                "community-ban-hide",
                                tr::admin::hide_contents(),
                                tr::admin::hide_contents_hint(),
                                cx,
                            ))
                            .child(choice(
                                "community-ban-erase",
                                tr::admin::erase_contents(),
                                tr::admin::erase_contents_hint(),
                                cx,
                            ))
                            .selected_index(selected)
                            .on_click(cx.listener(|dialog, at: &usize, _, cx| {
                                dialog.contents = Some(if *at == 1 {
                                    Contents::Erase
                                } else {
                                    Contents::Hide
                                });
                                cx.notify();
                            })),
                    ),
            ))
            .when(may_ban, |dialog| {
                dialog.child(
                    v_flex()
                        .gap_1()
                        .child(
                            Checkbox::new("community-ban-members")
                                .label(tr::admin::ban_members())
                                .checked(self.ban_members)
                                .on_click(cx.listener(|dialog, checked: &bool, _, cx| {
                                    dialog.ban_members = *checked;
                                    cx.notify();
                                })),
                        )
                        .child(hint(tr::admin::ban_members_hint(), cx).pl(px(24.))),
                )
            })
            .when(self.banning(), |dialog| dialog.child(self.fields.clone()))
            .children(failed("community-ban-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("community-ban-continue")
                        .danger()
                        .label(if self.counting {
                            tr::admin::ban_community_counting()
                        } else {
                            tr::admin::ban_community_continue()
                        })
                        .disabled(self.contents.is_none() || self.counting)
                        .on_click(cx.listener(|dialog, _, window, cx| dialog.count(window, cx))),
                ),
            )
            .text_color(tokens.ink)
    }
}
