//! What a bot's link opens (`BotAddScreen.tsx`), in place of a channel: the bot, the caller's
//! communities they may add bots to, and the permissions the link suggests, each of which the
//! caller may leave out. Giving any takes Manage roles and Assign roles there, and only
//! permissions the caller holds may be given ([`grantable`]); the rest are shown and cannot be
//! chosen. A private bot only its owner may add ([`may_add`]). Once added, the community opens.

use super::follow;
use crate::avatar::{AvatarSize, avatar};
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::manage::{failed, hint};
use crate::named_menu::NamedDropdownMenu as _;
use crate::navigate::Navigate;
use crate::profile_card::badge;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_core::bots::{giving, grantable, may_add};
use aspen_client_core::community_settings::{permission_hint, permission_name};
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::route::Destination;
use aspen_client_core::store::Topic;
use aspen_client_core::sync::{ChangeSubscription, Sync};
use aspen_wire::message_enum::User;
use aspen_wire::permissions::{Permission, Permissions};
use aspen_wire::{CommunityId, UserId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Disableable as _, Icon as KitIcon, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

/// What the deployment says of the bot the link names.
enum Found {
    Reading,
    /// It has no account by that id.
    Gone,
    /// It could not be asked, and why.
    Failed(String),
    Here,
}

pub struct BotAddScreen {
    sync: Sync,
    navigate: Navigate,
    bot: UserId,
    suggested: Vec<Permission>,
    found: Found,
    /// The community chosen; the first the caller may add bots to while none is.
    chosen: Option<CommunityId>,
    /// The suggested permissions the caller chose not to give.
    left: Permissions,
    pending: bool,
    error: Option<String>,
    _changes: (ChangeSubscription, Task<()>),
    _read: Task<()>,
}

impl BotAddScreen {
    pub fn new(
        sync: Sync,
        navigate: Navigate,
        bot: UserId,
        suggested: Vec<Permission>,
        cx: &mut Context<Self>,
    ) -> Self {
        let changes = follow(
            &sync,
            |topic| {
                matches!(
                    topic,
                    Topic::Communities
                        | Topic::Community(_)
                        | Topic::Access(_)
                        | Topic::User(_)
                        | Topic::Icon(_)
                )
            },
            cx,
            |_, cx| cx.notify(),
        );
        let read = cx.spawn({
            let sync = sync.clone();
            async move |view, cx| {
                let read = sync.load_users(&[bot]).await;
                let _ = view.update(cx, |view, cx| {
                    view.found = match read {
                        Ok(users) if users.first().is_some_and(Option::is_some) => Found::Here,
                        Ok(_) => Found::Gone,
                        Err(error) => {
                            Found::Failed(failure_text(&error, view.sync.client().base_url()))
                        }
                    };
                    cx.notify();
                });
            }
        });
        BotAddScreen {
            sync,
            navigate,
            bot,
            suggested,
            found: Found::Reading,
            chosen: None,
            left: Permissions::empty(),
            pending: false,
            error: None,
            _changes: changes,
            _read: read,
        }
    }

    /// The communities the caller may add bots to, in their order.
    fn places(&self) -> Vec<(CommunityId, String)> {
        let store = self.sync.store();
        store
            .communities()
            .into_iter()
            .filter(|community| {
                store
                    .access(community.id)
                    .is_some_and(|access| access.has(Permissions::ADD_BOTS))
            })
            .map(|community| (community.id, community.name.clone()))
            .collect()
    }

    fn add(&mut self, community: CommunityId, window: &mut Window, cx: &mut Context<Self>) {
        let access = self.sync.store().access(community);
        let permissions = giving(&self.suggested, access.as_ref(), self.left);
        self.pending = true;
        self.error = None;
        let (sync, bot) = (self.sync.clone(), self.bot);
        cx.spawn_in(window, async move |view, cx| {
            let added = sync.add_bot(community, bot, permissions).await;
            let _ = view.update_in(cx, |view, window, cx| {
                match added {
                    Ok(()) => (view.navigate)(Destination::Community(community), window, cx),
                    Err(error) => {
                        view.pending = false;
                        view.error = Some(failure_text(&error, view.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn heading(&self, bot: Option<&User>, cx: &mut Context<Self>) -> AnyElement {
        let Some(bot) = bot else {
            return waiting::loading("bot-add-loading")
                .flex_row()
                .gap_3()
                .items_center()
                .child(waiting::skeleton().size(px(48.)).rounded_full())
                .child(waiting::skeleton().h(px(24.)).w(px(192.)))
                .into_any_element();
        };
        let name = shown_name(bot).to_owned();
        let heading = tr::bots::add_heading(&name);
        h_flex()
            .gap_3()
            .items_center()
            .child(avatar(&name, bot.icon, AvatarSize::Lg, &self.sync, cx))
            .child(
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .id("bot-add-heading")
                            .test_support()
                            .role(Role::Heading)
                            .aria_label(heading.clone())
                            .truncate()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(heading),
                    )
                    .child(badge("bot-add-badge", tr::bots::badge(), cx)),
            )
            .into_any_element()
    }

    fn form(&self, bot: Option<&User>, cx: &mut Context<Self>) -> AnyElement {
        let places = self.places();
        let Some(&(first, _)) = places.first() else {
            return crate::spoken::said("bot-add-nowhere", tr::bots::add_no_communities())
                .test_support()
                .text_sm()
                .text_color(cx.tokens().ink_muted)
                .into_any_element();
        };
        let community = self
            .chosen
            .filter(|chosen| places.iter().any(|(id, _)| id == chosen))
            .unwrap_or(first);
        let chosen_name = places
            .iter()
            .find(|(id, _)| *id == community)
            .map(|(_, name)| name.clone())
            .unwrap_or_default();
        let access = self.sync.store().access(community);
        let may = bot.is_some_and(|bot| may_add(bot, self.sync.store().my_user_id()));
        let view = cx.entity().downgrade();
        let permissions = (!self.suggested.is_empty()).then(|| {
            v_flex()
                .id("bot-add-permissions")
                .role(Role::Group)
                .aria_label(tr::bots::add_permissions())
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr::bots::add_permissions()),
                )
                .child(hint(tr::bots::add_permissions_hint(), cx).text_xs())
                .children(self.suggested.iter().map(|&permission| {
                    let may_give = grantable(access.as_ref(), permission);
                    let bits = permission.bits();
                    v_flex()
                        .child(
                            Checkbox::new(SharedString::from(format!("bot-add-{permission:?}")))
                                .label(permission_name(permission))
                                .checked(may_give && !self.left.contains(bits))
                                .disabled(!may_give)
                                .on_click(cx.listener(move |view, checked: &bool, _, cx| {
                                    view.left.set(bits, !*checked);
                                    cx.notify();
                                })),
                        )
                        .child(div().pl_6().child(hint(permission_hint(permission), cx)))
                }))
        });
        v_flex()
            .id("bot-add-form")
            .role(Role::Form)
            .aria_label(tr::bots::add())
            .gap_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr::bots::add_community()),
                    )
                    .child(
                        h_flex().child(
                            Button::new("bot-add-community")
                                .outline()
                                .label(chosen_name)
                                .icon(KitIcon::new(Icon::CaretDown).small())
                                .named_menu(tr::bots::add_community(), move |menu, _, _| {
                                    places.iter().fold(menu, |menu, (id, name)| {
                                        let (view, id) = (view.clone(), *id);
                                        menu.item(PopupMenuItem::new(name.clone()).on_click(
                                            move |_, _, cx| {
                                                let _ = view.update(cx, |view, cx| {
                                                    view.chosen = Some(id);
                                                    cx.notify();
                                                });
                                            },
                                        ))
                                    })
                                }),
                        ),
                    ),
            )
            .children(permissions)
            .children(failed("bot-add-error", self.error.clone(), cx))
            .child(
                h_flex().child(
                    Button::new("bot-add")
                        .primary()
                        .label(if self.pending {
                            tr::bots::adding()
                        } else {
                            tr::bots::add()
                        })
                        .disabled(self.pending || !may)
                        .on_click(
                            cx.listener(move |view, _, window, cx| view.add(community, window, cx)),
                        ),
                ),
            )
            .into_any_element()
    }
}

impl Render for BotAddScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let bot = self.sync.store().user(self.bot).cloned();
        let body: Vec<AnyElement> = match (&self.found, &bot) {
            (Found::Gone, _) | (_, Some(User { bot: false, .. })) => {
                vec![
                    crate::spoken::said("bot-add-none", tr::bots::not_a_bot())
                        .test_support()
                        .into_any_element(),
                ]
            }
            (Found::Failed(error), None) => failed("bot-add-unread", Some(error.clone()), cx)
                .into_iter()
                .collect(),
            (Found::Reading | Found::Failed(_) | Found::Here, _) => {
                let private = bot
                    .as_ref()
                    .is_some_and(|bot| !may_add(bot, self.sync.store().my_user_id()));
                let mut body = vec![self.heading(bot.as_ref(), cx)];
                if private {
                    body.push(
                        crate::spoken::said("bot-add-private", tr::bots::private_bot())
                            .test_support()
                            .text_sm()
                            .text_color(tokens.danger)
                            .into_any_element(),
                    );
                }
                body.push(self.form(bot.as_ref(), cx));
                body
            }
        };
        div()
            .id("bot-add-screen")
            .test_support()
            .role(Role::ScrollView)
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .bg(tokens.surface)
            .child(
                v_flex()
                    .mx_auto()
                    .w_full()
                    .max_w(px(672.))
                    .gap_6()
                    .px_6()
                    .py_6()
                    .children(body),
            )
    }
}
