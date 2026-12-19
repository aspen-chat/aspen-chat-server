//! The bots the user owns (`BotsDialog.tsx`), opened from developer mode in Settings: making one,
//! and for each its picture, whether it is public, the link that adds it with the permissions it
//! suggests, a new token, offering it to someone and withdrawing the offer, and deleting it. A
//! token is shown once, when it is issued. A new token and an offer ask for a recent verification
//! when the deployment wants one ([`with_reauth`]). Bots others offer the user are [`offers`];
//! what a bot's link opens is [`add`].

pub mod add;
pub mod offers;

use crate::avatar::{AvatarSize, avatar};
use crate::copy_id::{CopyIdButton, IdThing};
use crate::dialogs::LargeDialog as _;
use crate::edit_profile::{crop, pick_picture, within};
use crate::failure::failure_text;
use crate::fonts::CodeFont;
use crate::icons::Icon;
use crate::layout::medium_window;
use crate::manage::{failed, hint};
use crate::people_picker::{self, Choosing, Host};
use crate::security::reauth::with_reauth;
use crate::theme::ActiveTokens as _;
use aspen_client_api::BotTransfer;
use aspen_client_core::bots::{add_path, create_request};
use aspen_client_core::community_settings::{PermissionGroup, permission_hint, permission_name};
use aspen_client_core::i18n::{figures, tr};
use aspen_client_core::identity::{handle_of, shown_name};
use aspen_client_core::net::Error;
use aspen_client_core::store::Topic;
use aspen_client_core::sync::{ChangeSubscription, Sync};
use aspen_client_io::Io;
use aspen_wire::UserId;
use aspen_wire::message_enum::User;
use aspen_wire::message_enum::request::UserUpdateRequest;
use aspen_wire::permissions::Permissions;
use futures::channel::mpsc;
use futures::{FutureExt as _, StreamExt as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    Disableable as _, Icon as KitIcon, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;
use std::time::Duration;

/// Opens the user's bots over the window.
pub fn open(sync: &Sync, io: &Io, window: &mut Window, cx: &mut App) {
    let bots = cx.new(|cx| BotsDialog::new(sync.clone(), io.clone(), window, cx));
    // The new bot's fields make it on Enter; the rest of the dialog is no form.
    crate::dialogs::open(
        window,
        cx,
        crate::dialogs::Enter::InFields,
        move |dialog, _, _| {
            dialog
                .w(px(780.))
                .large()
                .title(tr::bots::heading())
                .child(bots.clone())
        },
    );
}

/// How long a copy button says it copied.
const COPIED: Duration = Duration::from_millis(1500);

/// Text to copy (`CopyField`): shown as it is, in a group named `label`, beside the button that
/// copies it, which says so for a moment after.
#[derive(IntoElement)]
pub(crate) struct CopyField {
    id: SharedString,
    label: String,
    value: String,
    copy_label: String,
}

#[derive(Default)]
struct Copied {
    copied: bool,
    _reset: Option<Task<()>>,
}

impl RenderOnce for CopyField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.tokens();
        let state = window.use_keyed_state(
            SharedString::from(format!("{}-copied", self.id)),
            cx,
            |_, _| Copied::default(),
        );
        let copied = state.read(cx).copied;
        let value = self.value.clone();
        h_flex()
            .id(self.id.clone())
            .test_support()
            .role(Role::Group)
            .aria_label(self.label)
            .gap_2()
            .items_center()
            .child(
                div()
                    .id(SharedString::from(format!("{}-text", self.id)))
                    .test_support()
                    .role(Role::Label)
                    .aria_label(self.value.clone())
                    .flex_1()
                    .min_w_0()
                    .p_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(tokens.line)
                    .bg(tokens.surface)
                    .code_font(cx)
                    .text_xs()
                    .child(self.value),
            )
            .child(
                Button::new(SharedString::from(format!("{}-copy", self.id)))
                    .outline()
                    .small()
                    .icon(Icon::Copy)
                    .label(if copied {
                        tr::bots::copied()
                    } else {
                        self.copy_label
                    })
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
                        state.update(cx, |state, cx| {
                            state.copied = true;
                            state._reset = Some(cx.spawn(async move |state, cx| {
                                cx.background_executor().timer(COPIED).await;
                                let _ = state.update(cx, |state, cx| {
                                    state.copied = false;
                                    cx.notify();
                                });
                            }));
                            cx.notify();
                        });
                    }),
            )
    }
}

/// A freshly issued token of the bot `name` (`TokenReveal`), shown this once, with a way to copy
/// it.
pub(crate) fn token_reveal(id: &str, name: &str, token: &str, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    let heading = tr::bots::token_heading(name);
    v_flex()
        .gap_2()
        .rounded_md()
        .border_1()
        .border_color(tokens.accent)
        .bg(tokens.accent_soft)
        .p_3()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(heading.clone()),
        )
        .child(
            div()
                .text_xs()
                .text_color(tokens.ink_muted)
                .child(tr::bots::token_hint()),
        )
        .child(CopyField {
            id: SharedString::from(format!("{id}-token")),
            label: heading,
            value: token.to_owned(),
            copy_label: tr::bots::copy_token(),
        })
        .into_any_element()
}

/// Calls `heard` on `view` for each change to the store that touches `wanted` topics, until the
/// subscription drops: a dialog follows a little of the store from outside the home.
fn follow<V: 'static>(
    sync: &Sync,
    wanted: fn(&Topic) -> bool,
    cx: &mut Context<V>,
    heard: fn(&mut V, &mut Context<V>),
) -> (ChangeSubscription, Task<()>) {
    let (told, mut changes) = mpsc::unbounded();
    let subscription = sync.on_change(Rc::new(move |topics: &[Topic]| {
        if topics.iter().any(wanted) {
            let _ = told.unbounded_send(());
        }
    }));
    let following = cx.spawn(async move |view, cx| {
        while changes.next().await.is_some() {
            while changes.try_recv().is_ok() {}
            if view.update(cx, heard).is_err() {
                break;
            }
        }
    });
    (subscription, following)
}

/// What a press of New token or Delete waits on: the second press does it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Confirming {
    Token,
    Delete,
}

/// What the editor of the bot shown holds, made afresh when another is chosen.
#[derive(Default)]
struct Editor {
    bot: Option<UserId>,
    /// The permissions its link suggests.
    suggested: Permissions,
    permissions_open: bool,
    confirming: Option<Confirming>,
    error: Option<String>,
    /// Reading, cutting, or uploading a picture.
    picturing: bool,
}

pub struct BotsDialog {
    sync: Sync,
    io: Io,
    selected: Option<UserId>,
    /// The token issued last, and the bot it was issued for: shown only while that bot is.
    token: Option<(UserId, String)>,
    /// The standing offers the user made of their bots.
    offers: Vec<BotTransfer>,
    error: Option<String>,
    /// Where links point, once the deployment's profile has said.
    share: Option<String>,
    name: Entity<InputState>,
    display_name: Entity<InputState>,
    making: bool,
    make_error: Option<String>,
    editor: Editor,
    _changes: (ChangeSubscription, Task<()>),
    _reads: Vec<Task<()>>,
    _inputs: Vec<Subscription>,
}

impl BotsDialog {
    fn new(sync: Sync, io: Io, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let limits = sync.client().known_limits();
        // Each field of the new bot's form keeps to its limit, and makes the bot on Enter.
        let held_to = |max: Option<u32>| {
            move |dialog: &mut BotsDialog,
                  input: &Entity<InputState>,
                  event: &InputEvent,
                  window: &mut Window,
                  cx: &mut Context<BotsDialog>| {
                match event {
                    InputEvent::Change => {
                        if let Some(cut) = within(&input.read(cx).value(), max) {
                            input.update(cx, |input, cx| input.set_value(cut, window, cx));
                        }
                    }
                    InputEvent::PressEnter { .. } => {
                        if !dialog.making {
                            dialog.create(window, cx);
                        }
                    }
                    InputEvent::Focus | InputEvent::Blur => {}
                }
                cx.notify();
            }
        };
        let name = cx.new(|cx| InputState::new(window, cx));
        let display_name = cx.new(|cx| InputState::new(window, cx));
        let inputs = vec![
            cx.subscribe_in(
                &name,
                window,
                held_to(limits.map(|limits| limits.username_chars)),
            ),
            cx.subscribe_in(
                &display_name,
                window,
                held_to(limits.map(|limits| limits.display_name_chars)),
            ),
        ];
        let changes = follow(
            &sync,
            |topic| matches!(topic, Topic::Bots | Topic::User(_) | Topic::Icon(_)),
            cx,
            |_, cx| cx.notify(),
        );
        let reads = vec![
            cx.spawn({
                let sync = sync.clone();
                async move |view, cx| {
                    let loaded = sync.load_bots().await;
                    let _ = view.update(cx, |view, cx| {
                        if let Err(error) = loaded {
                            view.error = Some(failure_text(&error, view.sync.client().base_url()));
                        }
                        cx.notify();
                    });
                }
            }),
            cx.spawn({
                let sync = sync.clone();
                async move |view, cx| {
                    let read = sync.load_bot_transfers().await;
                    let _ = view.update(cx, |view, cx| {
                        let me = view.sync.store().my_user_id();
                        match read {
                            Ok(all) => {
                                view.offers = all
                                    .into_iter()
                                    .filter(|offer| Some(offer.from.id) == me)
                                    .collect();
                            }
                            Err(error) => {
                                view.error =
                                    Some(failure_text(&error, view.sync.client().base_url()));
                            }
                        }
                        cx.notify();
                    });
                }
            }),
            cx.spawn({
                let sync = sync.clone();
                async move |view, cx| {
                    let base = sync.share_base().await;
                    let _ = view.update(cx, |view, cx| {
                        view.share = Some(base);
                        cx.notify();
                    });
                }
            }),
        ];
        BotsDialog {
            sync,
            io,
            selected: None,
            token: None,
            offers: Vec::new(),
            error: None,
            share: None,
            name,
            display_name,
            making: false,
            make_error: None,
            editor: Editor::default(),
            _changes: changes,
            _reads: reads,
            _inputs: inputs,
        }
    }

    /// The bot shown: the one chosen, or the first while none is.
    fn current(&self) -> Option<User> {
        let store = self.sync.store();
        let bots = store.owned_bots();
        bots.iter()
            .find(|bot| Some(bot.id) == self.selected)
            .or(bots.first())
            .map(|bot| (*bot).clone())
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = create_request(
            &self.name.read(cx).value(),
            &self.display_name.read(cx).value(),
        ) else {
            return;
        };
        self.making = true;
        self.make_error = None;
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |view, cx| {
            let made = sync.create_bot(&request).await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.making = false;
                match made {
                    Ok(made) => {
                        for input in [&view.name, &view.display_name] {
                            input.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        view.selected = Some(made.bot.id);
                        view.token = Some((made.bot.id, made.token));
                    }
                    Err(error) => {
                        view.make_error = Some(failure_text(&error, view.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Does `work` to the bot shown, saying why it failed in its editor; `then` follows success.
    fn run(
        &mut self,
        work: impl Future<Output = Result<(), Error>> + 'static,
        then: impl FnOnce(&mut Self) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.editor.error = None;
        cx.spawn(async move |view, cx| {
            let done = work.await;
            let _ = view.update(cx, |view, cx| {
                match done {
                    Ok(()) => {
                        view.editor.confirming = None;
                        then(view);
                    }
                    Err(error) => {
                        view.editor.error =
                            Some(failure_text(&error, view.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_public(&mut self, bot: UserId, public: bool, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        self.run(
            async move { sync.set_bot_public(bot, public).await },
            |_| {},
            cx,
        );
    }

    fn set_icon(&mut self, bot: UserId, icon: Option<aspen_wire::IconId>, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        let patch = UserUpdateRequest {
            icon: Some(icon),
            ..Default::default()
        };
        self.editor.picturing = true;
        self.run(
            async move { sync.update_bot_profile(bot, &patch).await },
            |view| view.editor.picturing = false,
            cx,
        );
    }

    fn pick_icon(&mut self, bot: UserId, window: &mut Window, cx: &mut Context<Self>) {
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
                    Rc::new(move |cropped, _, cx| {
                        let _ = view.update(cx, |view: &mut BotsDialog, cx| match cropped {
                            crop::Cropped::Uploading => {
                                view.editor.picturing = true;
                                view.editor.error = None;
                                cx.notify();
                            }
                            crop::Cropped::Icon(icon) => view.set_icon(bot, Some(icon), cx),
                            crop::Cropped::Failed(error) => {
                                view.editor.picturing = false;
                                view.editor.error = Some(error);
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

    /// A first press asks; the second issues a new token, after verifying again where the
    /// deployment wants it.
    fn new_token(&mut self, bot: UserId, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.confirming != Some(Confirming::Token) {
            self.editor.confirming = Some(Confirming::Token);
            return cx.notify();
        }
        self.editor.error = None;
        let (sync, io) = (self.sync.clone(), self.io.clone());
        cx.spawn_in(window, async move |view, cx| {
            let client = sync.client().clone();
            let issued = with_reauth(
                &client,
                &io,
                || {
                    let sync = sync.clone();
                    async move { sync.rotate_bot_token(bot).await }
                },
                cx,
            )
            .await;
            let _ = view.update(cx, |view, cx| {
                match issued {
                    Ok(Some(token)) => {
                        view.editor.confirming = None;
                        view.token = Some((bot, token));
                    }
                    Ok(None) => {}
                    Err(error) => {
                        view.editor.error =
                            Some(failure_text(&error, view.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Asks whom to offer the bot `name` to, and offers it, after verifying again where the
    /// deployment wants it.
    fn offer(&mut self, bot: UserId, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let me = self.sync.store().my_user_id();
        let (sync, io) = (self.sync.clone(), self.io.clone());
        let dialog = cx.entity().downgrade();
        let choosing = Choosing {
            heading: tr::bots::transfer_heading(name),
            above: Some(tr::bots::transfer_hint()),
            confirm_label: tr::bots::transfer(),
            pending_label: tr::bots::transfer(),
            exclude: std::iter::once(bot).chain(me).collect(),
            hosts: Host::only(&self.sync, 1),
            chosen: 0,
            confirm: Rc::new(move |people, _, window, cx| {
                let (sync, io, dialog) = (sync.clone(), io.clone(), dialog.clone());
                let mut cx = window.to_async(cx);
                async move {
                    let Some(&owner) = people.first() else {
                        return Ok(());
                    };
                    let client = sync.client().clone();
                    let made = with_reauth(
                        &client,
                        &io,
                        || {
                            let sync = sync.clone();
                            async move { sync.offer_bot_transfer(bot, owner).await }
                        },
                        &mut cx,
                    )
                    .await?;
                    if let Some(made) = made {
                        let _ = dialog.update(&mut cx, |dialog, cx| {
                            dialog.offers.retain(|other| other.bot.id != bot);
                            dialog.offers.push(made);
                            cx.notify();
                        });
                    }
                    Ok(())
                }
                .boxed_local()
            }),
        };
        people_picker::open(choosing, window, cx);
    }

    fn withdraw(&mut self, bot: UserId, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        self.run(
            async move { sync.end_bot_transfer(bot).await },
            move |view| view.offers.retain(|offer| offer.bot.id != bot),
            cx,
        );
    }

    /// A first press asks; the second deletes the bot.
    fn delete(&mut self, bot: UserId, cx: &mut Context<Self>) {
        if self.editor.confirming != Some(Confirming::Delete) {
            self.editor.confirming = Some(Confirming::Delete);
            return cx.notify();
        }
        let sync = self.sync.clone();
        self.run(
            async move { sync.delete_bot(bot).await },
            |view| {
                view.selected = None;
                view.token = None;
            },
            cx,
        );
    }

    fn list(&self, current: Option<UserId>, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let bots: Vec<User> = self
            .sync
            .store()
            .owned_bots()
            .into_iter()
            .cloned()
            .collect();
        if bots.is_empty() {
            return crate::spoken::said("bots-none", tr::bots::none())
                .test_support()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(tokens.line)
                .text_sm()
                .text_color(tokens.ink_muted)
                .into_any_element();
        }
        v_flex()
            .id("bots-list")
            .test_support()
            .role(Role::List)
            .aria_label(tr::bots::heading())
            .gap_0p5()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(tokens.line)
            .bg(tokens.surface)
            .children(bots.into_iter().map(|bot| {
                let chosen = Some(bot.id) == current;
                let name = shown_name(&bot).to_owned();
                let id = bot.id;
                Button::new(SharedString::from(format!("bot-{}", bot.id.0)))
                    .ghost()
                    .w_full()
                    .justify_start()
                    .selected(chosen)
                    .toggled(chosen)
                    .accessibility_label(name.clone())
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(avatar(&name, bot.icon, AvatarSize::Sm, &self.sync, cx))
                            .child(div().min_w_0().truncate().child(name)),
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.selected = Some(id);
                        cx.notify();
                    }))
            }))
            .into_any_element()
    }

    fn create_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let blank = self.name.read(cx).value().trim().is_empty();
        v_flex()
            .id("bots-create")
            .role(Role::Form)
            .aria_label(tr::bots::create())
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(tokens.line)
            .child(
                crate::spoken::said("bots-create-heading", tr::bots::create())
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens.ink_muted),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child(tr::bots::name_label()))
                    .child(
                        Input::new(&self.name)
                            .id("bot-name")
                            .aria_label(tr::bots::name_label()),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child(tr::bots::display_name_label()))
                    .child(
                        Input::new(&self.display_name)
                            .id("bot-display-name")
                            .aria_label(tr::bots::display_name_label()),
                    ),
            )
            .children(failed("bots-make-error", self.make_error.clone(), cx))
            .child(
                Button::new("bot-make")
                    .primary()
                    .icon(Icon::Plus)
                    .label(if self.making {
                        tr::bots::making()
                    } else {
                        tr::bots::make()
                    })
                    .disabled(self.making || blank)
                    .on_click(cx.listener(|view, _, window, cx| view.create(window, cx))),
            )
            .into_any_element()
    }

    /// The permissions the link suggests, grouped as a role's are, each of which may be suggested.
    fn suggestions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let suggested = self.editor.suggested;
        v_flex()
            .gap_3()
            .children(PermissionGroup::ALL.into_iter().map(|group| {
                v_flex()
                    .id(SharedString::from(format!("bot-link-group-{group:?}")))
                    .role(Role::Group)
                    .aria_label(group.name())
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.ink_muted)
                            .child(group.name()),
                    )
                    .children(group.permissions().iter().map(|&permission| {
                        let bits = permission.bits();
                        v_flex()
                            .child(
                                Checkbox::new(SharedString::from(format!(
                                    "bot-link-{permission:?}"
                                )))
                                .label(permission_name(permission))
                                .checked(suggested.contains(bits))
                                .on_click(cx.listener(
                                    move |view, checked: &bool, _, cx| {
                                        view.editor.suggested.set(bits, *checked);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(div().pl_6().child(hint(permission_hint(permission), cx)))
                    }))
            }))
    }

    fn editor(&self, bot: &User, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let id = bot.id;
        let name = shown_name(bot).to_owned();
        let confirming = self.editor.confirming;
        let token = self
            .token
            .as_ref()
            .filter(|(issued_to, _)| *issued_to == id)
            .map(|(_, token)| token_reveal("bot", &name, token, cx));
        let link = self.share.as_ref().map(|base| CopyField {
            id: "bot-link".into(),
            label: tr::bots::add_link(),
            value: format!("{base}{}", add_path(id, self.editor.suggested)),
            copy_label: tr::bots::copy_link(),
        });
        let offer = self
            .offers
            .iter()
            .find(|offer| offer.bot.id == id)
            .map(|offer| {
                let until =
                    figures::instant(self.io.local_time(offer.expires_at.timestamp_millis()));
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .child(
                        crate::spoken::said(
                            "bot-offered",
                            tr::bots::offered(shown_name(&offer.to), until),
                        )
                        .test_support()
                        .text_sm(),
                    )
                    .child(
                        Button::new("bot-withdraw")
                            .outline()
                            .small()
                            .label(tr::bots::withdraw())
                            .on_click(cx.listener(move |view, _, _, cx| view.withdraw(id, cx))),
                    )
            });
        let confirm_text = confirming.map(|confirming| {
            let text = match confirming {
                Confirming::Token => tr::bots::new_token_confirm(),
                Confirming::Delete => tr::bots::delete_confirm(&name),
            };
            crate::spoken::said("bot-confirm", text)
                .test_support()
                .text_sm()
        });
        let offer_name = name.clone();
        let _ = window;
        v_flex()
            .id("bot-editor")
            .test_support()
            .role(Role::Group)
            .aria_label(name.clone())
            .flex_1()
            .min_w_0()
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(tokens.line)
            .bg(tokens.surface_raised)
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(avatar(&name, bot.icon, AvatarSize::Lg, &self.sync, cx))
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .text_color(tokens.ink_muted)
                                    .child(handle_of(bot)),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("bot-profile")
                            .outline()
                            .small()
                            .label(tr::profile::edit())
                            .on_click(cx.listener(move |view, _, window, cx| {
                                crate::edit_profile::open_bot(&view.sync, &view.io, id, window, cx)
                            })),
                    )
                    .child(
                        Button::new("bot-picture")
                            .outline()
                            .small()
                            .label(tr::profile::change_avatar())
                            .disabled(self.editor.picturing)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.pick_icon(id, window, cx)
                            })),
                    )
                    .when(bot.icon.is_some(), |row| {
                        row.child(
                            Button::new("bot-picture-remove")
                                .outline()
                                .small()
                                .label(tr::profile::remove_avatar())
                                .disabled(self.editor.picturing)
                                .on_click(
                                    cx.listener(move |view, _, _, cx| view.set_icon(id, None, cx)),
                                ),
                        )
                    }),
            )
            .children(token)
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("bot-public")
                            .label(tr::bots::public())
                            .checked(bot.bot_public)
                            .on_click(cx.listener(move |view, checked: &bool, _, cx| {
                                view.set_public(id, *checked, cx)
                            })),
                    )
                    .child(hint(tr::bots::public_hint(), cx).pl(px(24.))),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.ink_muted)
                            .child(tr::bots::add_link()),
                    )
                    .children(link)
                    .child(
                        h_flex().child(
                            Button::new("bot-link-permissions")
                                .ghost()
                                .small()
                                .icon(KitIcon::new(if self.editor.permissions_open {
                                    Icon::CaretDown
                                } else {
                                    Icon::CaretRight
                                }))
                                .label(tr::bots::add_link_hint())
                                .aria_expanded(self.editor.permissions_open)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.editor.permissions_open = !view.editor.permissions_open;
                                    cx.notify();
                                })),
                        ),
                    )
                    .when(self.editor.permissions_open, |section| {
                        section.child(self.suggestions(cx))
                    }),
            )
            .children(offer)
            .children(confirm_text)
            .children(failed("bot-error", self.editor.error.clone(), cx))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .child(
                        Button::new("bot-new-token")
                            .map(|button| {
                                if confirming == Some(Confirming::Token) {
                                    button.danger()
                                } else {
                                    button.outline()
                                }
                            })
                            .label(tr::bots::new_token())
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.new_token(id, window, cx)
                            })),
                    )
                    .child(
                        Button::new("bot-transfer")
                            .outline()
                            .label(tr::bots::transfer())
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.offer(id, &offer_name, window, cx)
                            })),
                    )
                    .child(
                        Button::new("bot-delete")
                            .map(|button| {
                                if confirming == Some(Confirming::Delete) {
                                    button.danger()
                                } else {
                                    button.outline().text_color(tokens.danger)
                                }
                            })
                            .label(tr::bots::delete())
                            .on_click(cx.listener(move |view, _, _, cx| view.delete(id, cx))),
                    )
                    .when(crate::copy_id::on(&self.sync), |row| {
                        row.child(CopyIdButton::new("bot-copy-id", id.0, IdThing::Bot))
                    }),
            )
            .into_any_element()
    }
}

impl Render for BotsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.current();
        let current_id = current.as_ref().map(|bot| bot.id);
        // Another bot shown is edited afresh, as the TypeScript client keys its editor by id.
        if self.editor.bot != current_id {
            self.editor = Editor {
                bot: current_id,
                ..Editor::default()
            };
        }
        let list = self.list(current_id, cx);
        let form = self.create_form(cx);
        let editor = current.map(|bot| self.editor(&bot, window, cx));
        // The editor grows with what it shows (a token, the link's permissions), so the dialog
        // scrolls within the window rather than running past it, by its own body where it fills a
        // touch screen.
        div()
            .id("bots")
            .test_support()
            .role(Role::ScrollView)
            .when(!crate::layout::touch_only(), |bots| {
                bots.max_h(window.viewport_size().height * 0.75)
                    .overflow_y_scroll()
            })
            .child(
                div()
                    .flex()
                    .map(|panes| match medium_window(window) {
                        true => panes.flex_row().items_start(),
                        false => panes.flex_col(),
                    })
                    .gap_4()
                    .child(
                        v_flex()
                            .when(medium_window(window), |list| list.w(px(240.)))
                            .flex_none()
                            .gap_4()
                            .child(list)
                            .child(form)
                            .children(failed("bots-error", self.error.clone(), cx)),
                    )
                    .children(editor),
            )
    }
}
