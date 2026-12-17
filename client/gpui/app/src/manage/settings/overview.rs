//! Community settings' Overview: its name (for holders of Manage community, and a moderator of
//! the deployment) and its icon (for holders of Manage community), where new members start and
//! whether they are announced, how much of it a member is told of and their own nickname there,
//! who owns it and handing it on, deleting it (its owner, or a moderator of the deployment, who
//! confirm by typing its name), and leaving it (anyone but its owner).

use crate::avatar::{AvatarSize, avatar};
use crate::edit_profile::{crop, pick_picture};
use crate::failure::failure_text;
use crate::manage::menus::{LEVELS, level_name};
use crate::manage::picker::MemberPicker;
use crate::manage::{failed, hint, labelled};
use crate::named_menu::NamedDropdownMenu as _;
use crate::nickname_form::NicknameForm;
use crate::settings_search::index::CommunityContext;
use crate::settings_search::{Setting, anchor};
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::net::Error;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::channel::ChannelType;
use aspen_wire::message_enum::request::CommunityUpdateRequest;
use aspen_wire::notification_setting::NotificationLevel;
use aspen_wire::{ChannelId, CommunityId, UserId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Icon as KitIcon, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;
use std::sync::Arc;

/// What a part of the tab is doing: nothing, waiting on a request, or showing why one failed.
#[derive(Default)]
struct Work {
    pending: bool,
    error: Option<String>,
}

pub struct Overview {
    sync: Sync,
    io: Io,
    community: CommunityId,
    name: Entity<InputState>,
    /// The name the field was filled with as the tab opened.
    name_was: String,
    renaming: Work,
    /// A new icon cropped, uploaded, and set.
    picturing: Work,
    joining: Work,
    notifying: Work,
    /// The reader's own nickname here, shown while they are a member.
    nickname: Entity<NicknameForm>,
    picker: Entity<MemberPicker>,
    heir: Option<UserId>,
    /// Handing over asks once more, naming the member, before it is done.
    confirming_transfer: bool,
    transferring: Work,
    typed_name: Entity<InputState>,
    deleting: Work,
    confirming_leave: bool,
    leaving: Work,
    _events: Vec<Subscription>,
}

impl Overview {
    pub fn new(
        sync: Sync,
        io: Io,
        community: CommunityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let was = sync
            .store()
            .community(community)
            .map(|community| community.name.clone())
            .unwrap_or_default();
        let name = cx.new(|cx| InputState::new(window, cx));
        name.update(cx, |name, cx| name.set_value(was.clone(), window, cx));
        let typed_name = cx.new(|cx| InputState::new(window, cx));
        let nickname = cx.new(|cx| NicknameForm::new(sync.clone(), community, window, cx));
        let events = vec![
            cx.observe(&nickname, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &name,
                window,
                |overview, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => overview.rename(window, cx),
                        // What was refused is being corrected: the refusal no longer applies.
                        InputEvent::Change => overview.renaming.error = None,
                        InputEvent::Focus | InputEvent::Blur => {}
                    }
                    cx.notify();
                },
            ),
            cx.subscribe_in(&typed_name, window, |_, _, _: &InputEvent, _, cx| {
                cx.notify()
            }),
        ];
        let me = sync.store().my_user_id();
        let view = cx.entity().downgrade();
        let picker = cx.new(|cx| {
            MemberPicker::new(
                sync.clone(),
                community,
                tr::community_settings::transfer_label().into(),
                me.into_iter().collect(),
                Rc::new(move |user, _, cx| {
                    let _ = view.update(cx, |overview: &mut Overview, cx| {
                        overview.heir = user;
                        overview.confirming_transfer = false;
                        cx.notify();
                    });
                }),
                window,
                cx,
            )
        });
        Overview {
            sync,
            io,
            community,
            name,
            name_was: was,
            renaming: Work::default(),
            picturing: Work::default(),
            joining: Work::default(),
            notifying: Work::default(),
            nickname,
            picker,
            heir: None,
            confirming_transfer: false,
            transferring: Work::default(),
            typed_name,
            deleting: Work::default(),
            confirming_leave: false,
            leaving: Work::default(),
            _events: events,
        }
    }

    /// Runs `work`, keeping `part` of the tab told how it goes.
    fn run(
        &mut self,
        part: fn(&mut Overview) -> &mut Work,
        work: impl std::future::Future<Output = Result<(), Error>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doing = part(self);
        if doing.pending {
            return;
        }
        doing.pending = true;
        doing.error = None;
        cx.spawn_in(window, async move |overview, cx| {
            let done = work.await;
            let _ = overview.update(cx, |overview, cx| {
                let origin = overview.sync.client().base_url().to_owned();
                let doing = part(overview);
                doing.pending = false;
                doing.error = done.err().map(|error| failure_text(&error, &origin));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn held_name(&self) -> String {
        self.sync
            .store()
            .community(self.community)
            .map(|community| community.name.clone())
            .unwrap_or_default()
    }

    /// Whether the reader typed a name and has not saved it: one that is neither the name now
    /// nor the one the field was filled with, which a rename by someone else leaves behind; or
    /// a nickname of their own, while they are a member.
    pub fn unsaved(&self, cx: &App) -> bool {
        let typed = self.typed(cx);
        (typed != self.held_name() && typed != self.name_was)
            || (self.member() && self.nickname.read(cx).unsaved(cx))
    }

    fn member(&self) -> bool {
        let store = self.sync.store();
        store
            .my_user_id()
            .and_then(|me| store.member_roles(self.community, me))
            .is_some()
    }

    /// Asks for a picture, crops it, uploads it, and makes it the community's icon.
    fn pick_icon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = pick_picture(&self.io, window, cx);
        let view = cx.entity().downgrade();
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |_, cx| {
            let Some(bytes) = chosen.await else {
                return;
            };
            let _ = cx.update(|window, cx| {
                crop::open(
                    &sync,
                    bytes,
                    Rc::new(move |cropped, window, cx| {
                        let _ = view.update(cx, |overview: &mut Overview, cx| match cropped {
                            crop::Cropped::Uploading => {
                                overview.picturing = Work {
                                    pending: true,
                                    error: None,
                                };
                                cx.notify();
                            }
                            crop::Cropped::Icon(icon) => {
                                overview.picturing.pending = false;
                                overview.update_with(
                                    |overview| &mut overview.picturing,
                                    CommunityUpdateRequest {
                                        icon: Some(Some(icon)),
                                        ..Default::default()
                                    },
                                    window,
                                    cx,
                                );
                            }
                            crop::Cropped::Failed(error) => {
                                overview.picturing = Work {
                                    pending: false,
                                    error: Some(error),
                                };
                                cx.notify();
                            }
                        });
                    }),
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    fn set_notifications(
        &mut self,
        level: Option<NotificationLevel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (sync, community) = (self.sync.clone(), self.community);
        self.run(
            |overview| &mut overview.notifying,
            async move { sync.set_community_notifications(community, level).await },
            window,
            cx,
        );
    }

    fn typed(&self, cx: &App) -> String {
        self.name.read(cx).value().trim().to_owned()
    }

    fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.typed(cx);
        if name.is_empty() || name == self.held_name() {
            return;
        }
        let (sync, community) = (self.sync.clone(), self.community);
        let request = CommunityUpdateRequest {
            name: Some(name),
            ..Default::default()
        };
        self.run(
            |overview| &mut overview.renaming,
            async move { sync.update_community(community, request).await.map(drop) },
            window,
            cx,
        );
    }

    fn update(
        &mut self,
        request: CommunityUpdateRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_with(|overview| &mut overview.joining, request, window, cx);
    }

    /// Saves `request`, keeping `part` of the tab told how it goes.
    fn update_with(
        &mut self,
        part: fn(&mut Overview) -> &mut Work,
        request: CommunityUpdateRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (sync, community) = (self.sync.clone(), self.community);
        self.run(
            part,
            async move { sync.update_community(community, request).await.map(drop) },
            window,
            cx,
        );
    }

    /// The community's icon, with Change community icon.
    fn icon(&self, cx: &mut Context<Self>) -> Div {
        let (name, icon) = self
            .sync
            .store()
            .community(self.community)
            .map(|community| (community.name.clone(), community.icon))
            .unwrap_or_default();
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(avatar(&name, icon, AvatarSize::Lg, &self.sync, cx))
                    .child(
                        Button::new("community-icon")
                            .outline()
                            .label(if self.picturing.pending {
                                tr::crop::uploading()
                            } else {
                                tr::change_community_icon()
                            })
                            .disabled(self.picturing.pending)
                            .on_click(cx.listener(|overview, _, window, cx| {
                                overview.pick_icon(window, cx)
                            })),
                    ),
            )
            .children(failed("icon-failed", self.picturing.error.clone(), cx))
    }

    /// How much of the community the reader is told of: its default, or a level of their own
    /// (`CommunityNotifications.tsx`).
    fn notifications(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (own, inherited) = {
            let store = self.sync.store();
            (
                store.community_notification_level(self.community),
                store.community_default_notification_level(self.community),
            )
        };
        let selected = own
            .and_then(|own| LEVELS.iter().position(|level| *level == own))
            .map_or(0, |at| at + 1);
        let choices: Arc<[Option<NotificationLevel>]> = std::iter::once(None)
            .chain(LEVELS.into_iter().map(Some))
            .collect();
        let radios = choices.iter().enumerate().map(|(at, choice)| {
            Radio::new(("community-level", at)).label(match choice {
                None => tr::notifications::default(level_name(inherited)),
                Some(level) => level_name(*level),
            })
        });
        v_flex()
            .id("community-notifications")
            .role(Role::Group)
            .aria_label(tr::notifications::notify_me())
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.theme().muted_foreground)
                    .child(tr::notifications::notify_me()),
            )
            .child(hint(tr::notifications::community_hint(), cx))
            .child(
                RadioGroup::vertical("community-levels")
                    .gap_2()
                    .children(radios)
                    .selected_index(Some(selected))
                    .on_change(cx.listener(move |overview, at: &usize, window, cx| {
                        if *at == selected {
                            return;
                        }
                        if let Some(choice) = choices.get(*at) {
                            overview.set_notifications(*choice, window, cx);
                        }
                    })),
            )
            .children(failed(
                "notifications-failed",
                self.notifying.error.clone(),
                cx,
            ))
            .test_support()
    }

    fn transfer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(heir) = self.heir else {
            return;
        };
        if !self.confirming_transfer {
            self.confirming_transfer = true;
            cx.notify();
            return;
        }
        let (sync, community) = (self.sync.clone(), self.community);
        self.confirming_transfer = false;
        self.run(
            |overview| &mut overview.transferring,
            async move { sync.transfer_ownership(community, heir).await },
            window,
            cx,
        );
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.typed_name.read(cx).value().trim() != self.held_name() {
            return;
        }
        let (sync, community) = (self.sync.clone(), self.community);
        self.run(
            |overview| &mut overview.deleting,
            async move { sync.delete_community(community).await },
            window,
            cx,
        );
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.confirming_leave {
            self.confirming_leave = true;
            cx.notify();
            return;
        }
        let (sync, community) = (self.sync.clone(), self.community);
        self.run(
            |overview| &mut overview.leaving,
            async move { sync.leave_community(community).await },
            window,
            cx,
        );
    }

    fn joining(&self, cx: &mut Context<Self>) -> Option<Div> {
        let store = self.sync.store();
        let community = store.community(self.community)?;
        let chosen = community.default_channel;
        let suppressed = community.suppress_join_messages;
        let texts: Vec<(ChannelId, String)> = store
            .channels(self.community)
            .iter()
            .filter(|channel| channel.ty == ChannelType::Text)
            .map(|channel| (channel.id, channel.name.clone()))
            .collect();
        let shown = match chosen {
            None => tr::community_settings::no_default_channel(),
            Some(chosen) => texts
                .iter()
                .find(|(id, _)| *id == chosen)
                .map(|(_, name)| format!("# {name}"))
                .unwrap_or_else(tr::community_settings::default_channel_hidden),
        };
        let view = cx.entity().downgrade();
        let channel_choice = if texts.is_empty() {
            hint(tr::community_settings::no_text_channels(), cx).into_any_element()
        } else {
            let choice = v_flex()
                .gap_1()
                .child(labelled(
                    tr::community_settings::default_channel_label().into(),
                    Button::new("default-channel")
                        .outline()
                        .label(shown)
                        .icon(KitIcon::new(crate::icons::Icon::CaretDown).small())
                        .accessibility_label(tr::community_settings::default_channel_label())
                        .named_menu(
                            tr::community_settings::default_channel_label(),
                            move |menu, _, _| {
                                texts.iter().fold(menu, |menu, (id, name)| {
                                    let (id, view) = (*id, view.clone());
                                    menu.item(
                                        PopupMenuItem::new(format!("# {name}"))
                                            .checked(chosen == Some(id))
                                            .on_click(move |_, window, cx| {
                                                if chosen == Some(id) {
                                                    return;
                                                }
                                                let _ = view.update(
                                                    cx,
                                                    |overview: &mut Overview, cx| {
                                                        overview.update(
                                                            CommunityUpdateRequest {
                                                                default_channel: Some(Some(id)),
                                                                ..Default::default()
                                                            },
                                                            window,
                                                            cx,
                                                        )
                                                    },
                                                );
                                            }),
                                    )
                                })
                            },
                        ),
                ))
                .child(hint(tr::community_settings::default_channel_hint(), cx));
            anchor(Setting::CommunityDefaultChannel, choice, cx)
        };
        Some(
            section(tr::community_settings::joining_heading(), cx)
                .child(channel_choice)
                .child(anchor(
                    Setting::CommunitySuppressJoinMessages,
                    v_flex()
                        .gap_1()
                        .child(
                            Checkbox::new("suppress-join-messages")
                                .label(tr::community_settings::suppress_join_messages())
                                .checked(suppressed)
                                .on_click(cx.listener(|overview, checked: &bool, window, cx| {
                                    overview.update(
                                        CommunityUpdateRequest {
                                            suppress_join_messages: Some(*checked),
                                            ..Default::default()
                                        },
                                        window,
                                        cx,
                                    )
                                })),
                        )
                        .child(hint(
                            tr::community_settings::suppress_join_messages_hint(),
                            cx,
                        )),
                    cx,
                ))
                .children(failed("joining-failed", self.joining.error.clone(), cx)),
        )
    }
}

/// A part of the tab, without a heading of its own.
fn section_plane(cx: &App) -> Div {
    v_flex()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
}

/// A part of the tab, under its heading.
fn section(heading: String, cx: &App) -> Div {
    section_plane(cx).child(
        div()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(heading),
    )
}

impl Render for Overview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (context, owner_name, community_name) = {
            let store = self.sync.store();
            let context = CommunityContext::of(&store, self.community);
            let community = store.community(self.community);
            let owner_name = community
                .and_then(|community| community.owner)
                .map(|owner| {
                    store
                        .nickname(self.community, owner)
                        .map(str::to_owned)
                        .or_else(|| store.user(owner).map(|user| shown_name(user).to_owned()))
                        .unwrap_or_default()
                });
            (context, owner_name, self.held_name())
        };
        let CommunityContext {
            manage,
            moderator,
            member,
            owner,
            nickname: _,
            tabs: _,
            ban_members: _,
            manage_calls: _,
            manage_emoji: _,
        } = context;
        let danger = cx.theme().danger;
        let typed = self.typed(cx);
        let rename_ready = !self.renaming.pending && !typed.is_empty() && typed != community_name;
        let icon = manage.then(|| anchor(Setting::CommunityIcon, self.icon(cx), cx));
        let rename = (manage || moderator).then(|| {
            let section = section(tr::community_settings::name_label(), cx)
                .children(icon)
                .child(Input::new(&self.name).aria_label(tr::community_settings::name_label()))
                .children(failed("rename-failed", self.renaming.error.clone(), cx))
                .child(
                    h_flex().child(
                        Button::new("community-rename")
                            .primary()
                            .label(if self.renaming.pending {
                                tr::community_settings::saving()
                            } else {
                                tr::community_settings::save()
                            })
                            .disabled(!rename_ready)
                            .on_click(
                                cx.listener(|overview, _, window, cx| overview.rename(window, cx)),
                            ),
                    ),
                );
            anchor(Setting::CommunityName, section, cx)
        });
        let joining = manage
            .then(|| self.joining(cx))
            .flatten()
            .map(|joining| anchor(Setting::CommunityJoining, joining, cx));
        let notifications = member.then(|| {
            let plane = section_plane(cx).child(self.notifications(cx));
            anchor(Setting::CommunityNotifications, plane, cx)
        });
        let nickname = (member && self.nickname.read(cx).shown()).then(|| {
            let plane = section_plane(cx).child(self.nickname.clone());
            anchor(Setting::CommunityNickname, plane, cx)
        });
        let heir_name = self.heir.and_then(|heir| {
            self.sync
                .store()
                .user(heir)
                .map(|user| shown_name(user).to_owned())
        });
        let ownership = section(tr::community_settings::owner_heading(), cx)
            .child(hint(
                match &owner_name {
                    Some(name) => tr::community_settings::owner_is(name),
                    None => tr::community_settings::no_owner(),
                },
                cx,
            ))
            .when(owner, |section| {
                section
                    .child(anchor(Setting::CommunityTransfer, self.picker.clone(), cx))
                    .children(heir_name.filter(|_| self.confirming_transfer).map(|heir| {
                        div()
                            .text_sm()
                            .child(tr::community_settings::transfer_confirm(
                                &community_name,
                                heir,
                            ))
                    }))
                    .children(failed(
                        "transfer-failed",
                        self.transferring.error.clone(),
                        cx,
                    ))
                    .child(
                        h_flex().child(
                            Button::new("community-transfer")
                                .map(|button| {
                                    if self.confirming_transfer {
                                        button.danger()
                                    } else {
                                        button.outline()
                                    }
                                })
                                .label(tr::community_settings::transfer())
                                .disabled(self.heir.is_none() || self.transferring.pending)
                                .on_click(cx.listener(|overview, _, window, cx| {
                                    overview.transfer(window, cx)
                                })),
                        ),
                    )
            });
        let ownership = anchor(Setting::CommunityOwnership, ownership, cx);
        let typed_name = self.typed_name.read(cx).value().trim().to_owned();
        let delete = (owner || moderator).then(|| {
            let section = v_flex()
                .gap_2()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(danger)
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(danger)
                        .child(tr::community_settings::delete_heading()),
                )
                .child(hint(tr::community_settings::delete_hint(), cx))
                .child(labelled(
                    tr::community_settings::delete_confirm_label().into(),
                    Input::new(&self.typed_name)
                        .aria_label(tr::community_settings::delete_confirm_label()),
                ))
                .children(failed("delete-failed", self.deleting.error.clone(), cx))
                .child(
                    h_flex().child(
                        Button::new("community-delete")
                            .danger()
                            .label(if self.deleting.pending {
                                tr::community_settings::deleting()
                            } else {
                                tr::community_settings::delete()
                            })
                            .disabled(self.deleting.pending || typed_name != community_name)
                            .on_click(
                                cx.listener(|overview, _, window, cx| overview.delete(window, cx)),
                            ),
                    ),
                );
            anchor(Setting::CommunityDelete, section, cx)
        });
        let leave = (!owner && member).then(|| {
            let section = v_flex()
                .gap_2()
                .children(self.confirming_leave.then(|| {
                    div()
                        .text_sm()
                        .child(tr::community_settings::leave_confirm(&community_name))
                }))
                .children(failed("leave-failed", self.leaving.error.clone(), cx))
                .child(
                    h_flex().child(
                        Button::new("community-leave")
                            .map(|button| {
                                if self.confirming_leave {
                                    button.danger()
                                } else {
                                    button.outline()
                                }
                            })
                            .label(tr::community_settings::leave())
                            .disabled(self.leaving.pending)
                            .on_click(
                                cx.listener(|overview, _, window, cx| overview.leave(window, cx)),
                            ),
                    ),
                );
            anchor(Setting::CommunityLeave, section, cx)
        });
        let note = (moderator && !member).then(|| {
            div()
                .id("moderator-note")
                .role(Role::Note)
                .text_sm()
                .text_color(cx.tokens().accent_strong)
                .child(tr::community_settings::moderator_note())
        });
        v_flex()
            .gap_4()
            .children(note)
            .children(rename)
            .children(joining)
            .children(notifications)
            .children(nickname)
            .child(ownership)
            .children(delete)
            .children(leave)
    }
}
