//! A community's invites (`InviteDialog.tsx`'s `InviteManager`): making one that lasts as long
//! as the maker chooses, with a code of their own where they hold Manage invites, and the list,
//! each with its end, its link to copy, its QR code, a new end, and revoking. Without Manage
//! invites the deployment lists the caller's own alone, and without Create invites nothing new
//! is offered. Someone who may also make registration invites may make a dual invite here: a
//! link that makes an account on the deployment and joins this community with it. Links and
//! codes show once the deployment has said where its web client is.

use crate::copy_id::{CopyIdButton, IdThing};
use crate::dialogs::{self, Enter};
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::manage::{failed, hint, labelled};
use crate::media::Media;
use crate::named_menu::NamedDropdownMenu as _;
use crate::qr::invite_qr;
use crate::theme::ActiveTokens as _;
use aspen_client_api::RegistrationInviteRequest;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::invite_links::{
    InviteEnd, InviteLifetime, InviteLinks, registration_path, revocable,
};
use aspen_client_core::store::PagedList;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::CommunityId;
use aspen_wire::deployment::DeploymentPermission;
use aspen_wire::permissions::Permissions;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Icon as KitIcon, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// How long a copied link's button says so.
const COPIED_FOR: Duration = Duration::from_secs(2);

fn lifetime_name(lifetime: InviteLifetime) -> String {
    match lifetime {
        InviteLifetime::Never => tr::expiry::never(),
        InviteLifetime::Hour => tr::expiry::hour(),
        InviteLifetime::Day => tr::expiry::day(),
        InviteLifetime::Week => tr::expiry::week(),
    }
}

pub struct InviteManager {
    sync: Sync,
    io: Io,
    community: CommunityId,
    /// What links are made under, once the deployment has said.
    links: Option<InviteLinks>,
    lifetime: InviteLifetime,
    code: Entity<InputState>,
    /// Whether the invite made is a dual one, for those who may make registration invites.
    dual: bool,
    /// How many accounts a dual invite makes.
    dual_uses: Entity<InputState>,
    /// The dual invite just made, by its registration code, whose link is what to share.
    made: Option<String>,
    creating: bool,
    error: Option<String>,
    load_error: Option<String>,
    loading_more: bool,
    /// The invite whose QR code shows: the one just made, or one asked for.
    shown: Option<String>,
    copied: Option<String>,
    revoking: HashSet<String>,
    /// Why changing or revoking an invite failed, by its code.
    row_errors: HashMap<String, String>,
    /// When the list was opened, on the deployment's clock, which decides an invite's end:
    /// what Expired is judged against, a label rather than a timer.
    opened_ms: i64,
    /// Manage invites as the list was last read with, since it decides whose invites the
    /// deployment lists, and no event brings those made before it was gained.
    managing: bool,
    _load: Task<()>,
    _links: Task<()>,
    _copied: Task<()>,
    _events: Subscription,
}

impl InviteManager {
    pub fn new(
        sync: Sync,
        community: CommunityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let limit = sync
            .client()
            .known_limits()
            .map(|limits| limits.invite_code_chars as usize);
        let code = cx.new(|cx| {
            InputState::new(window, cx)
                .validate(move |text, _| limit.is_none_or(|limit| text.chars().count() <= limit))
        });
        let dual_uses = cx.new(|cx| InputState::new(window, cx).default_value("1"));
        let events = cx.subscribe_in(
            &code,
            window,
            |manager, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::PressEnter { .. } => manager.create(window, cx),
                    // What was refused is being corrected: the refusal no longer applies.
                    InputEvent::Change => {
                        if manager.error.take().is_some() {
                            cx.notify();
                        }
                    }
                    InputEvent::Focus | InputEvent::Blur => {}
                }
            },
        );
        // In a browser, the page is the deployment's web client.
        let page = cfg!(target_family = "wasm").then(|| sync.client().base_url().to_owned());
        let reader = sync.clone();
        let links = cx.spawn(async move |manager, cx| {
            let links = reader.invite_links(page).await;
            let _ = manager.update(cx, |manager, cx| {
                manager.links = Some(links);
                cx.notify();
            });
        });
        let mut manager = InviteManager {
            io: Media::global(cx).io().clone(),
            opened_ms: sync.client().server_now_ms(),
            managing: may(&sync, community, Permissions::MANAGE_INVITES),
            sync,
            community,
            links: None,
            lifetime: InviteLifetime::Week,
            code,
            dual: false,
            dual_uses,
            made: None,
            creating: false,
            error: None,
            load_error: None,
            loading_more: false,
            shown: None,
            copied: None,
            revoking: HashSet::new(),
            row_errors: HashMap::new(),
            _load: Task::ready(()),
            _links: links,
            _copied: Task::ready(()),
            _events: events,
        };
        manager.load(false, cx);
        manager
    }

    /// Reads the first page of invites, or with `more` the page after those held.
    fn load(&mut self, more: bool, cx: &mut Context<Self>) {
        let (sync, community) = (self.sync.clone(), self.community);
        self.loading_more = more;
        self._load = cx.spawn(async move |manager, cx| {
            let loaded = sync.load_invites(community, more).await;
            let _ = manager.update(cx, |manager, cx| {
                manager.loading_more = false;
                manager.load_error = loaded
                    .err()
                    .map(|error| failure_text(&error, manager.sync.client().base_url()));
                cx.notify();
            });
        });
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.creating {
            return;
        }
        if self.dual && may_dual(&self.sync) {
            return self.create_dual(window, cx);
        }
        let chosen = self.code.read(cx).value().trim().to_owned();
        let custom = may(&self.sync, self.community, Permissions::MANAGE_INVITES)
            .then_some(chosen)
            .filter(|code| !code.is_empty());
        let ends = self.lifetime.ends(self.sync.client().server_now_ms());
        let (sync, community) = (self.sync.clone(), self.community);
        self.creating = true;
        self.error = None;
        cx.spawn_in(window, async move |manager, cx| {
            let made = sync.create_invite(community, ends, custom).await;
            let _ = manager.update_in(cx, |manager, window, cx| {
                manager.creating = false;
                match made {
                    Ok(invite) => {
                        manager.shown = Some(invite.code);
                        manager
                            .code
                            .update(cx, |code, cx| code.set_value("", window, cx));
                    }
                    Err(error) => {
                        manager.error =
                            Some(failure_text(&error, manager.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Makes a dual invite: a registration invite carrying an invite to this community.
    fn create_dual(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // As the TypeScript client's number field reads it: what is not a number is one, and
        // the count is kept within the deployment's limit.
        let most = self
            .sync
            .client()
            .known_limits()
            .map_or(i32::MAX, |limits| {
                i32::try_from(limits.registration_invite_uses).unwrap_or(i32::MAX)
            });
        let uses = self
            .dual_uses
            .read(cx)
            .value()
            .trim()
            .parse::<i32>()
            .unwrap_or(1)
            .clamp(1, most.max(1));
        let request = RegistrationInviteRequest {
            community: Some(self.community),
            expires_in_seconds: self.lifetime.seconds(),
            max_uses: Some(uses),
            note: None,
        };
        let sync = self.sync.clone();
        self.creating = true;
        self.error = None;
        cx.spawn_in(window, async move |manager, cx| {
            let made = sync.create_registration_invite(&request).await;
            let _ = manager.update(cx, |manager, cx| {
                manager.creating = false;
                match made {
                    Ok(invite) => {
                        manager.made = Some(invite.code);
                        manager.shown = None;
                    }
                    Err(error) => {
                        manager.error =
                            Some(failure_text(&error, manager.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn change(&mut self, code: String, lifetime: InviteLifetime, cx: &mut Context<Self>) {
        let ends = lifetime.ends(self.sync.client().server_now_ms());
        let sync = self.sync.clone();
        self.row_errors.remove(&code);
        cx.spawn(async move |manager, cx| {
            let changed = sync.update_invite(&code, ends).await;
            let _ = manager.update(cx, |manager, cx| {
                if let Err(error) = changed {
                    let error = failure_text(&error, manager.sync.client().base_url());
                    manager.row_errors.insert(code, error);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn revoke(&mut self, code: String, cx: &mut Context<Self>) {
        if !self.revoking.insert(code.clone()) {
            return;
        }
        let sync = self.sync.clone();
        self.row_errors.remove(&code);
        cx.spawn(async move |manager, cx| {
            let revoked = sync.revoke_invite(&code).await;
            let _ = manager.update(cx, |manager, cx| {
                manager.revoking.remove(&code);
                if let Err(error) = revoked {
                    let error = failure_text(&error, manager.sync.client().base_url());
                    manager.row_errors.insert(code, error);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn copy(&mut self, code: String, cx: &mut Context<Self>) {
        let Some(links) = &self.links else {
            return;
        };
        let link = links.link(&code);
        self.copy_link(code, link, cx);
    }

    /// Copies `link`, its button, named `copied`, saying so for a moment.
    fn copy_link(&mut self, copied: String, link: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(link));
        self.copied = Some(copied);
        self._copied = cx.spawn(async move |manager, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = manager.update(cx, |manager, cx| {
                manager.copied = None;
                cx.notify();
            });
        });
        cx.notify();
    }

    fn form(&self, manage_all: bool, cx: &mut Context<Self>) -> Div {
        let manager = cx.entity().downgrade();
        let lifetime = self.lifetime;
        let may_dual = may_dual(&self.sync);
        let dual = self.dual && may_dual;
        let expiry = Button::new("invite-expiry")
            .outline()
            .label(lifetime_name(lifetime))
            .icon(KitIcon::new(Icon::CaretDown).small())
            .accessibility_label(tr::expiry_label())
            .named_menu(tr::expiry_label(), move |menu, _, _| {
                InviteLifetime::ALL.into_iter().fold(menu, |menu, choice| {
                    let manager = manager.clone();
                    menu.item(
                        PopupMenuItem::new(lifetime_name(choice))
                            .checked(choice == lifetime)
                            .on_click(move |_, _, cx| {
                                let _ = manager.update(cx, |manager, cx| {
                                    manager.lifetime = choice;
                                    cx.notify();
                                });
                            }),
                    )
                })
            });
        let max = self
            .sync
            .client()
            .known_limits()
            .map(|limits| limits.invite_code_chars);
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .items_end()
                    .child(labelled(tr::expiry_label().into(), expiry).flex_1())
                    .when(dual, |row| {
                        row.child(
                            labelled(
                                tr::qr::dual_uses().into(),
                                Input::new(&self.dual_uses).aria_label(tr::qr::dual_uses()),
                            )
                            .w(px(96.)),
                        )
                    })
                    .child(
                        Button::new("invite-create")
                            .primary()
                            .label(if self.creating {
                                tr::creating_invite()
                            } else {
                                tr::create_invite()
                            })
                            .disabled(self.creating)
                            .on_click(
                                cx.listener(|manager, _, window, cx| manager.create(window, cx)),
                            ),
                    ),
            )
            .when(manage_all && !dual, |form| {
                form.child(
                    labelled(
                        tr::custom_invite_code().into(),
                        Input::new(&self.code).aria_label(tr::custom_invite_code()),
                    )
                    .children(max.map(|max| hint(tr::custom_invite_code_hint(max), cx))),
                )
            })
            .when(may_dual, |form| {
                let manager = cx.entity().downgrade();
                form.child(crate::settings::choice(
                    "invite-dual",
                    tr::qr::dual_label(),
                    tr::qr::dual_hint(),
                    self.dual,
                    false,
                    move |checked, _, cx| {
                        let _ = manager.update(cx, |manager, cx| {
                            manager.dual = checked;
                            cx.notify();
                        });
                    },
                    cx,
                ))
            })
    }

    /// The dual invite just made: its registration link, which is what to share, its QR code,
    /// and copying it. Its community invite is listed with the others.
    fn made(
        &self,
        code: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let links = self.links.as_ref()?;
        let link = links.base.clone() + &registration_path(code);
        let tokens = cx.tokens();
        let copied = self.copied.as_deref() == Some(code);
        let (key, copying) = (code.to_owned(), link.clone());
        Some(
            v_flex()
                .id("invite-dual-made")
                .role(Role::Group)
                .aria_label(tr::qr::dual_made())
                .gap_2()
                .rounded_md()
                .border_1()
                .border_color(tokens.accent.opacity(0.4))
                .px_3()
                .py_3()
                .text_sm()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr::qr::dual_made()),
                )
                .child(hint(tr::qr::dual_made_hint(), cx))
                .child(
                    div()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_xs()
                        .child(link.clone()),
                )
                .children(invite_qr(
                    "invite-dual-code",
                    &self.io,
                    &link,
                    tr::qr::invite_label(code.to_owned()),
                    format!("aspen-invite-{code}"),
                    window,
                ))
                .child(
                    h_flex().child(
                        Button::new("invite-dual-copy")
                            .outline()
                            .label(if copied {
                                tr::copied()
                            } else {
                                tr::copy_link()
                            })
                            .on_click(cx.listener(move |manager, _, _, cx| {
                                manager.copy_link(key.clone(), copying.clone(), cx)
                            })),
                    ),
                ),
        )
    }

    fn row(
        &self,
        at: usize,
        code: &str,
        end: InviteEnd,
        revocable: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (expired, end_text) = match end {
            InviteEnd::Never => (false, tr::never_expires()),
            InviteEnd::Expired => (true, tr::expired()),
            InviteEnd::On(ms) => (
                false,
                tr::expires_on(i18n::date_time(self.io.local_time(ms))),
            ),
        };
        let link = self.links.as_ref().map(|links| links.link(code));
        let shown = self.shown.as_deref() == Some(code);
        let busy = self.revoking.contains(code);
        let owned = code.to_owned();
        let change = revocable.then(|| {
            let manager = cx.entity().downgrade();
            let code = owned.clone();
            Button::new(("invite-change", at))
                .outline()
                .small()
                .label(tr::change_expiry())
                .accessibility_label(tr::change_invite_expiry(code.clone()))
                .named_menu(tr::change_invite_expiry(code.clone()), move |menu, _, _| {
                    InviteLifetime::ALL.into_iter().fold(menu, |menu, choice| {
                        let (manager, code) = (manager.clone(), code.clone());
                        menu.item(PopupMenuItem::new(lifetime_name(choice)).on_click(
                            move |_, _, cx| {
                                let _ = manager.update(cx, |manager, cx| {
                                    manager.change(code.clone(), choice, cx)
                                });
                            },
                        ))
                    })
                })
        });
        let copy = {
            let code = owned.clone();
            Button::new(("invite-copy", at))
                .outline()
                .small()
                .icon(KitIcon::new(Icon::Copy))
                .label(if self.copied.as_deref() == Some(code.as_str()) {
                    tr::copied()
                } else {
                    tr::copy_link()
                })
                .disabled(link.is_none())
                .on_click(cx.listener(move |manager, _, _, cx| manager.copy(code.clone(), cx)))
        };
        let toggle = {
            let code = owned.clone();
            Button::new(("invite-qr", at))
                .outline()
                .small()
                .icon(KitIcon::new(Icon::QrCode))
                .accessibility_label(tr::qr::show())
                .tooltip(tr::qr::show())
                .selected(shown)
                .disabled(link.is_none())
                .on_click(cx.listener(move |manager, _, _, cx| {
                    manager.shown =
                        (manager.shown.as_deref() != Some(code.as_str())).then(|| code.clone());
                    cx.notify();
                }))
        };
        let revoke = revocable.then(|| {
            let code = owned.clone();
            Button::new(("invite-revoke", at))
                .outline()
                .small()
                .danger()
                .label(tr::revoke())
                .disabled(busy)
                .on_click(cx.listener(move |manager, _, _, cx| manager.revoke(code.clone(), cx)))
        });
        let qr = link.filter(|_| shown).and_then(|link| {
            invite_qr(
                ("invite-code", at),
                &self.io,
                &link,
                tr::qr::invite_label(owned.clone()),
                format!("aspen-invite-{owned}"),
                window,
            )
        });
        v_flex()
            .id(("invite", at))
            .role(Role::ListItem)
            .aria_label(owned.clone())
            .gap_1()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .text_sm()
            .child(
                div()
                    .truncate()
                    .font_family(crate::fonts::CODE_FAMILY)
                    .child(owned.clone()),
            )
            .child(
                div()
                    .id(("invite-end", at))
                    .text_color(if expired {
                        theme.danger
                    } else {
                        theme.muted_foreground
                    })
                    .aria_label(end_text.clone())
                    .child(end_text)
                    .test_support(),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(change)
                    .child(copy)
                    .child(toggle)
                    .children(revoke)
                    .when(crate::copy_id::on(&self.sync), |actions| {
                        actions.child(CopyIdButton::code(
                            ("invite-id", at),
                            &owned,
                            IdThing::Invite,
                        ))
                    }),
            )
            .children(failed(
                ("invite-row-failed", at),
                self.row_errors.get(code).cloned(),
                cx,
            ))
            .children(qr)
            .test_support()
            .into_any_element()
    }
}

/// Whether the caller holds `permission` in `community`.
/// Whether the caller may make registration invites, and so dual invites.
fn may_dual(sync: &Sync) -> bool {
    sync.store()
        .deployment_permissions()
        .any(|held| held == DeploymentPermission::ManageRegistrationInvites)
}

fn may(sync: &Sync, community: CommunityId, permission: Permissions) -> bool {
    sync.store()
        .access(community)
        .is_some_and(|access| access.has(permission))
}

impl Render for InviteManager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let may_create = may(&self.sync, self.community, Permissions::CREATE_INVITES);
        let manage_all = may(&self.sync, self.community, Permissions::MANAGE_INVITES);
        if manage_all != self.managing {
            self.managing = manage_all;
            self.load(false, cx);
        }
        let (invites, more) = {
            let store = self.sync.store();
            let me = store.my_user_id();
            let invites: Vec<(String, InviteEnd, bool)> = store
                .invites(self.community)
                .into_iter()
                .map(|invite| {
                    (
                        invite.code.clone(),
                        InviteEnd::of(invite, self.opened_ms),
                        revocable(invite, me, manage_all),
                    )
                })
                .collect();
            let more = !store.list_complete(PagedList::Invites(self.community));
            (invites, more)
        };
        let list = match &self.load_error {
            Some(_) => None,
            None if invites.is_empty() => Some(
                hint(tr::no_invites_yet(), cx)
                    .id("no-invites")
                    .aria_label(tr::no_invites_yet())
                    .test_support()
                    .into_any_element(),
            ),
            None => Some(
                v_flex()
                    .id("invites")
                    .role(Role::List)
                    .max_h(px(384.))
                    .overflow_y_scroll()
                    .gap_2()
                    .children(
                        invites
                            .iter()
                            .enumerate()
                            .map(|(at, (code, end, revocable))| {
                                self.row(at, code, *end, *revocable, window, cx)
                            }),
                    )
                    .into_any_element(),
            ),
        };
        let show_more = (more && self.load_error.is_none()).then(|| {
            Button::new("invites-more")
                .outline()
                .small()
                .label(tr::show_more())
                .loading(self.loading_more)
                .disabled(self.loading_more)
                .on_click(cx.listener(|manager, _, _, cx| manager.load(true, cx)))
        });
        v_flex()
            .gap_4()
            .when(may_create, |manager| {
                manager.child(self.form(manage_all, cx))
            })
            .children(failed("invite-create-failed", self.error.clone(), cx))
            .children(
                self.made
                    .clone()
                    .and_then(|code| self.made(&code, window, cx)),
            )
            .children(failed("invites-failed", self.load_error.clone(), cx))
            .children(list)
            .children(show_more)
    }
}

/// Opens `community`'s invites in a dialog.
pub fn open_invites(sync: &Sync, community: CommunityId, window: &mut Window, cx: &mut App) {
    let name = sync
        .store()
        .community(community)
        .map(|community| community.name.clone())
        .unwrap_or_default();
    let sync = sync.clone();
    let view = cx.new(|cx| InviteManager::new(sync, community, window, cx));
    let title: SharedString = tr::invite_dialog_heading(name).into();
    dialogs::open(window, cx, Enter::InFields, move |dialog, _, _| {
        dialog.title(title.clone()).child(view.clone())
    });
}

/// Whether the caller may make invites to `community` or manage them, so is offered the dialog.
pub fn offers_invites(sync: &Sync, community: CommunityId) -> bool {
    may(sync, community, Permissions::CREATE_INVITES)
        || may(sync, community, Permissions::MANAGE_INVITES)
}
