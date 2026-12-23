//! Sign-in and security (`SecurityPanel.tsx`, `SecurityDialog.tsx`): the password, an
//! authenticator app, passkeys, linked identity providers, recovery codes, signing other
//! devices in by a code, signing out everywhere else, and deleting the account. Every change
//! that needs a fresh verification asks for one first ([`reauth::with_reauth`]).
//!
//! It is read on opening, after each of its own changes, and, where the account's sync runs, on
//! each `securityChanged` event (`Topic::Security`), so another device's changes and uses show.
//! The enrollment screen has no sync, and reads only on opening and after its own changes.

pub mod codes;
pub mod gates;
pub mod reauth;

use crate::dialogs::{
    Enter, InLargeDialog as _, LargeDialog as _, PlanesDialog as _, PlanesFrame, plane,
};
use crate::failure::failure_text;
use crate::fonts::{CodeFont, Tracking as _};
use crate::handoff::{self, Passkeys};
use crate::icons::Icon;
use crate::layout::BesideLarge as _;
use crate::manage::{failed, field_label, hint, labelled};
use crate::root::AccountsHandle;
use crate::settings_search::{Reveal, Setting, Surface, anchor};
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::{
    ChangePasswordRequest, IdentityProviderPurpose, LinkedIdentity, OfferedIdentityProvider,
    Passkey, PasskeyId, PasskeyPurpose, PasskeyUpdateRequest, ProblemCode, SecuritySettings,
    TotpConfirmation, TotpEnrollment, operations,
};
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::net::{
    Client, Error, PasskeyOutcome, PasskeyRequest, ProviderOutcome, has_password,
    linked_identities, me, offered_providers,
};
use aspen_client_core::qr::QrDrawing;
use aspen_client_core::store::Topic;
use aspen_client_core::sync::{ChangeSubscription, Sync};
use aspen_client_io::Io;
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// How wide the authenticator's QR code is shown, at most (`QrCode`'s default).
const TOTP_CODE_SIZE: f32 = 160.;

/// Opens Sign-in and security over what is open, for the account `sync` signs in, which
/// `accounts` holds, and goes to `setting`, one of its sections the settings search picked, once
/// it is drawn. Asked to close while a password is half typed or a passkey half renamed, it asks
/// first (`unsaved::open`).
pub fn open(
    sync: &Sync,
    io: &Io,
    accounts: &AccountsHandle,
    setting: Option<Setting>,
    window: &mut Window,
    cx: &mut App,
) {
    let panel = cx.new(|cx| {
        SecurityPanel::new(
            sync.client().clone(),
            io.clone(),
            Some((sync.clone(), accounts.clone())),
            window,
            cx,
        )
    });
    let scroll = ScrollHandle::new();
    let tracked = scroll.clone();
    let surface = Surface::default();
    if let Some(setting) = setting {
        Reveal::go(setting, scroll, &surface, window, cx);
    }
    crate::unsaved::open(&panel, Enter::InFields, window, cx, {
        let panel = panel.clone();
        move |dialog, window, cx| {
            // Held by the dialog, so a jump into it is given up once it closes.
            let _open = &surface;
            let room = (window.viewport_size().height - px(200.)).max(px(240.));
            let (panel, tracked) = (panel.clone(), tracked.clone());
            dialog
                .w(PlanesFrame::Narrow.width(window))
                .holds_planes(cx)
                .title(tr::security::title())
                .large_around(move || {
                    div()
                        .id("security-scroll")
                        .role(Role::ScrollView)
                        .scrolls_in_large(room)
                        .overflow_y_scroll()
                        .track_scroll(&tracked)
                        .child(panel.clone())
                        .test_support()
                        .into_any_element()
                })
        }
    });
}

/// What a change ends with, beyond reading the settings again.
pub(crate) enum Changed {
    Nothing,
    /// Recovery codes the change issued, shown once.
    Codes(Vec<String>),
    /// Something to tell in a toast.
    Said(String),
}

/// The password form, open.
struct PasswordForm {
    current: Entity<InputState>,
    new: Entity<InputState>,
    confirm: Entity<InputState>,
    errors: PasswordErrors,
    pending: bool,
    _inputs: Vec<Subscription>,
}

#[derive(Default)]
struct PasswordErrors {
    current: Option<String>,
    new: Option<String>,
    confirm: Option<String>,
    form: Option<String>,
}

/// What the password section last said was done.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PasswordDone {
    Changed,
    Set,
}

/// The authenticator being set up: the secret, its code, and the code typed back.
struct TotpSetup {
    enrollment: TotpEnrollment,
    drawing: Option<Rc<QrDrawing>>,
    code: Entity<InputState>,
    error: Option<String>,
    pending: bool,
    _code: Subscription,
}

pub struct SecurityPanel {
    client: Client,
    io: Io,
    sync: Option<Sync>,
    /// The window's accounts, which sign this one out everywhere once it is deleted.
    accounts: Option<AccountsHandle>,
    settings: Option<SecuritySettings>,
    failed: bool,
    /// The providers the deployment offers, and whether it takes passkeys, as `GET
    /// /auth/methods` says.
    offered: Vec<OfferedIdentityProvider>,
    passkeys: Option<Passkeys>,
    error: Option<String>,
    password: Option<PasswordForm>,
    password_done: Option<PasswordDone>,
    totp: Option<TotpSetup>,
    passkey_name: Entity<InputState>,
    adding_passkey: bool,
    renaming: Option<(PasskeyId, Entity<InputState>)>,
    linking: Option<aspen_wire::IdentityProviderId>,
    ending: bool,
    ended: bool,
    end_error: Option<String>,
    reading: Option<Task<()>>,
    _changes: Option<(ChangeSubscription, Task<()>)>,
}

impl crate::unsaved::Unsaved for SecurityPanel {
    /// What closing would lose: a password typed into the open form, or a passkey's name changed
    /// from the one it has, as `SecurityPanel.tsx` registers them.
    fn unsaved(&self, cx: &App) -> bool {
        let typed = self.password.as_ref().is_some_and(|form| {
            [&form.current, &form.new, &form.confirm]
                .iter()
                .any(|field| !field.read(cx).value().is_empty())
        });
        let renamed = self.renaming.as_ref().is_some_and(|(id, input)| {
            let held = self
                .settings
                .as_ref()
                .and_then(|settings| settings.passkeys.iter().find(|passkey| passkey.id == *id));
            held.is_some_and(|passkey| input.read(cx).value() != passkey.name.as_str())
        });
        typed || renamed
    }
}

impl SecurityPanel {
    /// `home` is the signed-in account's sync and the window's accounts holding it; `None` in
    /// a gate the deployment holds the account at before its home opens.
    pub fn new(
        client: Client,
        io: Io,
        home: Option<(Sync, AccountsHandle)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (sync, accounts) = home.unzip();
        let changes = sync.as_ref().map(|sync| {
            let (told, mut heard) = mpsc::unbounded();
            let subscription = sync.on_change(Rc::new(move |topics: &[Topic]| {
                if topics.contains(&Topic::Security) {
                    let _ = told.unbounded_send(());
                }
            }));
            let sync = sync.clone();
            let following = cx.spawn(async move |panel, cx| {
                while heard.next().await.is_some() {
                    sync.committed().await;
                    while heard.try_recv().is_ok() {}
                    if panel.update(cx, |panel, cx| panel.reload(cx)).is_err() {
                        break;
                    }
                }
            });
            (subscription, following)
        });
        let passkey_name = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr::security::passkey_name_placeholder())
        });
        let mut panel = SecurityPanel {
            client,
            io,
            sync,
            accounts,
            settings: None,
            failed: false,
            offered: Vec::new(),
            passkeys: None,
            error: None,
            password: None,
            password_done: None,
            totp: None,
            passkey_name,
            adding_passkey: false,
            renaming: None,
            linking: None,
            ending: false,
            ended: false,
            end_error: None,
            reading: None,
            _changes: changes,
        };
        panel.reload(cx);
        let client = panel.client.clone();
        cx.spawn(async move |panel, cx| {
            // The ways the deployment offers, beside its profile for the limits the password form
            // says when they are not held yet.
            let limits = async {
                if client.known_limits().is_none() {
                    let _ = client.deployment_profile().await;
                }
            };
            let (_, methods) = futures::join!(limits, client.auth_methods());
            let _ = panel.update(cx, |panel, cx| {
                if let Ok(methods) = methods {
                    panel.offered = offered_providers(&methods).to_vec();
                    panel.passkeys = Passkeys::of(&panel.io, &methods);
                }
                cx.notify();
            });
        })
        .detach();
        panel
    }

    /// Reads the settings again; what shows stays until the read answers.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.reading = Some(cx.spawn(async move |panel, cx| {
            let read = client.security_settings().await;
            let _ = panel.update(cx, |panel, cx| {
                match read {
                    Ok(settings) => {
                        panel.settings = Some(settings);
                        panel.failed = false;
                    }
                    Err(_) => panel.failed = true,
                }
                cx.notify();
            });
        }));
    }

    /// Whether the caller is a user of another deployment, whose home holds their password,
    /// providers, sign-ins, and account.
    fn foreign(&self) -> bool {
        self.sync
            .as_ref()
            .and_then(|sync| sync.store().me().map(|me| me.home_domain.is_some()))
            .unwrap_or(false)
    }

    /// Runs a change that may need a fresh verification, shows what it ended with, says why it
    /// failed, and reads the settings again.
    fn change<Fut>(
        &mut self,
        run: impl Fn(Client) -> Fut + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) where
        Fut: Future<Output = Result<Changed, Error>> + 'static,
    {
        self.error = None;
        cx.notify();
        let (client, io) = (self.client.clone(), self.io.clone());
        cx.spawn_in(window, async move |panel, cx| {
            let done = reauth::with_reauth(&client, &io, || run(client.clone()), cx).await;
            let _ = panel.update_in(cx, |panel, window, cx| {
                panel.adding_passkey = false;
                panel.linking = None;
                match done {
                    Ok(Some(Changed::Codes(issued))) => {
                        codes::show(&panel.client, &panel.io, issued, window, cx)
                    }
                    Ok(Some(Changed::Said(said))) => toast(said, window, cx),
                    Ok(Some(Changed::Nothing) | None) => {}
                    Err(error) => panel.error = Some(failure_text(&error, panel.client.base_url())),
                }
                panel.reload(cx);
            });
        })
        .detach();
    }

    fn open_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = cx.new(|cx| InputState::new(window, cx).masked(true));
        let new = cx.new(|cx| InputState::new(window, cx).masked(true));
        let confirm = cx.new(|cx| InputState::new(window, cx).masked(true));
        let inputs = [(&current, 0), (&new, 1), (&confirm, 2)]
            .into_iter()
            .map(|(input, which)| {
                cx.subscribe_in(
                    input,
                    window,
                    move |panel, _, event: &InputEvent, window, cx| {
                        match event {
                            InputEvent::PressEnter { .. } => panel.submit_password(window, cx),
                            // A field marked wrong is being corrected: its error goes.
                            InputEvent::Change => {
                                if let Some(form) = &mut panel.password {
                                    let errors = &mut form.errors;
                                    match which {
                                        0 => errors.current = None,
                                        1 => errors.new = None,
                                        _ => errors.confirm = None,
                                    }
                                    cx.notify();
                                }
                            }
                            InputEvent::Focus | InputEvent::Blur => {}
                        }
                    },
                )
            })
            .collect();
        let has_password = self.settings.as_ref().is_none_or(has_password);
        let first = if has_password { &current } else { &new };
        first.update(cx, |input, cx| input.focus(window, cx));
        self.password_done = None;
        self.password = Some(PasswordForm {
            current,
            new,
            confirm,
            errors: PasswordErrors::default(),
            pending: false,
            _inputs: inputs,
        });
        cx.notify();
    }

    fn submit_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_password = self.settings.as_ref().is_none_or(has_password);
        let limits = self.client.known_limits();
        let Some(form) = &mut self.password else {
            return;
        };
        if form.pending {
            return;
        }
        let current = has_password.then(|| form.current.read(cx).value().to_string());
        let new = form.new.read(cx).value().to_string();
        let confirm = form.confirm.read(cx).value().to_string();
        form.errors = PasswordErrors::default();
        if let Some(short) = short_password(&new, limits) {
            form.errors.new = Some(short);
            cx.notify();
            return;
        }
        if new != confirm {
            form.errors.confirm = Some(tr::passwords_do_not_match());
            cx.notify();
            return;
        }
        form.pending = true;
        cx.notify();
        let (client, io) = (self.client.clone(), self.io.clone());
        cx.spawn_in(window, async move |panel, cx| {
            let request = ChangePasswordRequest {
                new_password: new,
                old_password: current,
            };
            let done = reauth::with_reauth(
                &client,
                &io,
                || client.call(operations::change_password(&me(), &request)),
                cx,
            )
            .await;
            let _ = panel.update(cx, |panel, cx| {
                let Some(form) = &mut panel.password else {
                    return;
                };
                form.pending = false;
                match done {
                    Ok(Some(())) => {
                        panel.password = None;
                        panel.password_done = Some(if has_password {
                            PasswordDone::Changed
                        } else {
                            PasswordDone::Set
                        });
                        panel.reload(cx);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        let text = failure_text(&error, client.base_url());
                        if error.is(ProblemCode::OldPasswordIncorrect) {
                            form.errors.current = Some(text);
                        } else if error.is(ProblemCode::PasswordRequirementsNotMet) {
                            form.errors.new = Some(text);
                        } else {
                            form.errors.form = Some(text);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn begin_totp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        let (client, io) = (self.client.clone(), self.io.clone());
        cx.spawn_in(window, async move |panel, cx| {
            let started = reauth::with_reauth(
                &client,
                &io,
                || client.call(operations::begin_totp(&me())),
                cx,
            )
            .await;
            let _ = panel.update_in(cx, |panel, window, cx| {
                match started {
                    Ok(Some(enrollment)) => panel.show_totp(enrollment, window, cx),
                    Ok(None) => {}
                    Err(error) => panel.error = Some(failure_text(&error, client.base_url())),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_totp(
        &mut self,
        enrollment: TotpEnrollment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let code = cx.new(|cx| InputState::new(window, cx));
        code.update(cx, |code, cx| code.focus(window, cx));
        let events =
            cx.subscribe_in(
                &code,
                window,
                |panel, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => panel.confirm_totp(window, cx),
                    InputEvent::Change => {
                        if let Some(setup) = &mut panel.totp
                            && setup.error.take().is_some()
                        {
                            cx.notify();
                        }
                    }
                    InputEvent::Focus | InputEvent::Blur => {}
                },
            );
        let drawing = QrDrawing::new(&enrollment.uri).ok().map(Rc::new);
        self.totp = Some(TotpSetup {
            enrollment,
            drawing,
            code,
            error: None,
            pending: false,
            _code: events,
        });
    }

    fn confirm_totp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = &mut self.totp else {
            return;
        };
        let code = setup.code.read(cx).value().trim().to_owned();
        if setup.pending || code.is_empty() {
            return;
        }
        setup.pending = true;
        setup.error = None;
        cx.notify();
        let (client, io) = (self.client.clone(), self.io.clone());
        cx.spawn_in(window, async move |panel, cx| {
            let confirmation = TotpConfirmation { code };
            let added = reauth::with_reauth(
                &client,
                &io,
                || client.call(operations::confirm_totp(&me(), &confirmation)),
                cx,
            )
            .await;
            let _ = panel.update_in(cx, |panel, window, cx| {
                match added {
                    Ok(Some(added)) => {
                        panel.totp = None;
                        // Absent, from a deployment that left out a null, or null: none issued.
                        if let Some(issued) = added.recovery_codes.flatten() {
                            codes::show(&panel.client, &panel.io, issued, window, cx);
                        }
                        panel.reload(cx);
                    }
                    Ok(None) => {
                        if let Some(setup) = &mut panel.totp {
                            setup.pending = false;
                        }
                    }
                    Err(error) => {
                        if let Some(setup) = &mut panel.totp {
                            setup.pending = false;
                            setup.error = Some(failure_text(&error, client.base_url()));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn add_passkey(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(passkeys) = self.passkeys else {
            return;
        };
        let name = self.passkey_name.read(cx).value().trim().to_owned();
        self.passkey_name
            .update(cx, |input, cx| input.set_value("", window, cx));
        let (open, io) = (crate::handoff::browser(cx), self.io.clone());
        self.adding_passkey = true;
        self.change(
            move |client| {
                let (name, open, io) = (name.clone(), open.clone(), io.clone());
                async move {
                    let request = PasskeyRequest {
                        purpose: PasskeyPurpose::Register,
                        name: (!name.is_empty()).then_some(name),
                        ticket: None,
                    };
                    Ok(
                        match handoff::run_passkey(passkeys, &client, &io, request, open).await? {
                            Some(PasskeyOutcome::PasskeyAdded {
                                recovery_codes: Some(issued),
                                ..
                            }) => Changed::Codes(issued),
                            Some(
                                PasskeyOutcome::PasskeyAdded { .. }
                                | PasskeyOutcome::SignedIn
                                | PasskeyOutcome::Reauthenticated,
                            )
                            | None => Changed::Nothing,
                        },
                    )
                }
            },
            window,
            cx,
        );
    }

    fn rename_passkey(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((passkey, input)) = self.renaming.take() else {
            return;
        };
        let name = input.read(cx).value().trim().to_owned();
        self.change(
            move |client| {
                let (passkey, name) = (passkey, name.clone());
                async move {
                    let request = PasskeyUpdateRequest {
                        name: Some(Some(name.parse().map_err(|_| Error::Malformed {
                            operation: "renamePasskey",
                            cause: "the name is too long".into(),
                        })?)),
                    };
                    client
                        .call(operations::rename_passkey(&me(), &passkey, &request))
                        .await
                        .map(|_| Changed::Nothing)
                }
            },
            window,
            cx,
        );
    }

    fn start_renaming(&mut self, passkey: &Passkey, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx));
        let name = passkey.name.clone();
        input.update(cx, |input, cx| {
            input.set_value(name, window, cx);
            input.focus(window, cx);
        });
        let id = passkey.id;
        cx.subscribe_in(
            &input,
            window,
            move |panel, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event
                    && panel
                        .renaming
                        .as_ref()
                        .is_some_and(|(renamed, _)| *renamed == id)
                {
                    panel.rename_passkey(window, cx);
                }
            },
        )
        .detach();
        self.renaming = Some((passkey.id, input));
        cx.notify();
    }

    fn link(
        &mut self,
        provider: &OfferedIdentityProvider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.linking = Some(provider.id);
        let (open, io) = (crate::handoff::browser(cx), self.io.clone());
        let flow = handoff::ProviderFlow {
            provider: provider.id,
            provider_name: provider.name.clone(),
            purpose: IdentityProviderPurpose::Link,
        };
        let here = handoff::here(&io);
        self.change(
            move |client| {
                let (open, io, flow, here) = (open.clone(), io.clone(), flow.clone(), here.clone());
                async move {
                    Ok(
                        match handoff::run_provider(&client, &io, flow, here, open).await? {
                            Some(ProviderOutcome::Linked(identity)) => Changed::Said(
                                tr::identity_providers::linked(&identity.provider_name),
                            ),
                            Some(
                                ProviderOutcome::SignedIn
                                | ProviderOutcome::SecondFactorRequired { .. }
                                | ProviderOutcome::AccountRequired { .. }
                                | ProviderOutcome::Reauthenticated,
                            )
                            | None => Changed::Nothing,
                        },
                    )
                }
            },
            window,
            cx,
        );
    }

    fn end_other_sign_ins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ending = true;
        self.end_error = None;
        cx.notify();
        let (client, io) = (self.client.clone(), self.io.clone());
        cx.spawn_in(window, async move |panel, cx| {
            let ended = reauth::with_reauth(
                &client,
                &io,
                || client.call(operations::end_other_sign_ins(&me())),
                cx,
            )
            .await;
            let _ = panel.update(cx, |panel, cx| {
                panel.ending = false;
                match ended {
                    Ok(Some(())) => panel.ended = true,
                    Ok(None) => {}
                    Err(error) => panel.end_error = Some(failure_text(&error, client.base_url())),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn password_section(&self, settings: &SecuritySettings, cx: &mut Context<Self>) -> AnyElement {
        let has_password = has_password(settings);
        let body = match &self.password {
            None => h_flex()
                .gap_2()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .min_w_0()
                        .flex_1()
                        .child(match self.password_done {
                            Some(PasswordDone::Changed) => tr::security::password_changed(),
                            Some(PasswordDone::Set) => tr::security::password_set(),
                            None if has_password => tr::security::password_hint(),
                            None => tr::security::password_none(),
                        }),
                )
                .child(
                    Button::new("security-password-open")
                        .outline()
                        .label(if has_password {
                            tr::security::change_password()
                        } else {
                            tr::security::set_password()
                        })
                        .on_click(
                            cx.listener(|panel, _, window, cx| panel.open_password(window, cx)),
                        ),
                )
                .into_any_element(),
            Some(form) => {
                let limits = self.client.known_limits();
                v_flex()
                    .gap_3()
                    .when(has_password, |this| {
                        this.child(field(
                            "security-current-password",
                            tr::security::current_password(),
                            &form.current,
                            None,
                            form.errors.current.clone(),
                            cx,
                        ))
                    })
                    .child(field(
                        "security-new-password",
                        tr::security::new_password(),
                        &form.new,
                        limits.map(|limits| tr::password_hint(limits.password_min_bytes)),
                        form.errors.new.clone(),
                        cx,
                    ))
                    .child(field(
                        "security-confirm-password",
                        tr::security::confirm_new_password(),
                        &form.confirm,
                        None,
                        form.errors.confirm.clone(),
                        cx,
                    ))
                    .children(failed(
                        "security-password-error",
                        form.errors.form.clone(),
                        cx,
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("security-password-cancel")
                                    .outline()
                                    .beside_large()
                                    .label(tr::security::cancel())
                                    .on_click(cx.listener(|panel, _, _, cx| {
                                        panel.password = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("security-password-submit")
                                    .primary()
                                    .large()
                                    .label(match (form.pending, has_password) {
                                        (true, true) => tr::security::changing_password(),
                                        (true, false) => tr::security::setting_password(),
                                        (false, true) => tr::security::change_password(),
                                        (false, false) => tr::security::set_password(),
                                    })
                                    .disabled(form.pending)
                                    .on_click(cx.listener(|panel, _, window, cx| {
                                        panel.submit_password(window, cx)
                                    })),
                            ),
                    )
                    .into_any_element()
            }
        };
        section("security-password", tr::security::password_heading(), cx)
            .child(body)
            .into_any_element()
    }

    fn authenticator_section(
        &self,
        settings: &SecuritySettings,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = match &self.totp {
            None => h_flex()
                .gap_2()
                .justify_between()
                .child(div().text_sm().child(if settings.totp {
                    tr::security::authenticator_on()
                } else {
                    tr::security::authenticator_off()
                }))
                .child(if settings.totp {
                    Button::new("security-totp-remove")
                        .outline()
                        .danger()
                        .label(tr::security::remove())
                        .on_click(cx.listener(|panel, _, window, cx| {
                            panel.change(
                                |client| async move {
                                    client
                                        .call(operations::remove_totp(&me()))
                                        .await
                                        .map(|()| Changed::Nothing)
                                },
                                window,
                                cx,
                            )
                        }))
                } else {
                    Button::new("security-totp-set-up")
                        .outline()
                        .label(tr::security::set_up())
                        .on_click(cx.listener(|panel, _, window, cx| panel.begin_totp(window, cx)))
                })
                .into_any_element(),
            Some(setup) => {
                let tokens = cx.tokens();
                let secret = grouped(&setup.enrollment.secret);
                v_flex()
                    .gap_3()
                    .child(hint(tr::security::scan_prompt(), cx))
                    .child(
                        h_flex()
                            .gap_4()
                            .flex_wrap()
                            .items_center()
                            .children(setup.drawing.clone().map(|drawing| {
                                crate::qr::qr_code(
                                    "security-totp-qr",
                                    drawing,
                                    tr::security::qr_label().into(),
                                    px(TOTP_CODE_SIZE),
                                    window,
                                )
                            }))
                            .child(
                                v_flex()
                                    .gap_1()
                                    .min_w_0()
                                    .flex_1()
                                    .child(field_label(tr::security::secret_label()))
                                    .child(
                                        div()
                                            .id("security-totp-secret")
                                            .role(Role::Label)
                                            .aria_label(secret.clone())
                                            .code_font(cx)
                                            .text_sm()
                                            .rounded_md()
                                            .px_2()
                                            .py_1()
                                            .bg(tokens.surface)
                                            .child(secret)
                                            .test_support(),
                                    ),
                            ),
                    )
                    .child(labelled(
                        tr::security::confirm_code_label().into(),
                        Input::new(&setup.code)
                            .code_font(cx)
                            .tracking_widest()
                            .aria_label(tr::security::confirm_code_label()),
                    ))
                    .children(failed("security-totp-error", setup.error.clone(), cx))
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("security-totp-cancel")
                                    .outline()
                                    .beside_large()
                                    .label(tr::security::cancel())
                                    .on_click(cx.listener(|panel, _, _, cx| {
                                        panel.totp = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("security-totp-turn-on")
                                    .primary()
                                    .large()
                                    .label(if setup.pending {
                                        tr::two_factor::verifying()
                                    } else {
                                        tr::security::turn_on()
                                    })
                                    .disabled(setup.pending)
                                    .on_click(cx.listener(|panel, _, window, cx| {
                                        panel.confirm_totp(window, cx)
                                    })),
                            ),
                    )
                    .into_any_element()
            }
        };
        section(
            "security-authenticator",
            tr::security::authenticator_heading(),
            cx,
        )
        .child(body)
        .into_any_element()
    }

    fn passkeys_section(&self, settings: &SecuritySettings, cx: &mut Context<Self>) -> AnyElement {
        let available = self.passkeys;
        let pending = self.adding_passkey;
        section("security-passkeys", tr::security::passkeys_heading(), cx)
            .child(hint(tr::security::passkeys_hint(), cx))
            .map(|this| {
                if settings.passkeys.is_empty() {
                    this.child(div().text_sm().child(tr::security::no_passkeys()))
                } else {
                    this.child(
                        v_flex().gap_1().children(
                            settings
                                .passkeys
                                .iter()
                                .map(|passkey| self.passkey_row(passkey, cx)),
                        ),
                    )
                }
            })
            .child(if let Some(passkeys) = available {
                h_flex()
                    .gap_2()
                    .items_end()
                    .flex_wrap()
                    .child(
                        labelled(
                            tr::security::passkey_name_label().into(),
                            Input::new(&self.passkey_name)
                                .aria_label(tr::security::passkey_name_label()),
                        )
                        .flex_1()
                        .min_w(px(160.)),
                    )
                    .child(
                        Button::new("security-passkey-add")
                            .primary()
                            .large()
                            .icon(Icon::Key.sized(16.))
                            .label(if pending {
                                passkeys.waiting()
                            } else {
                                tr::security::add_passkey()
                            })
                            .disabled(pending)
                            .on_click(
                                cx.listener(|panel, _, window, cx| panel.add_passkey(window, cx)),
                            ),
                    )
                    .into_any_element()
            } else {
                hint(tr::security::passkeys_unavailable(), cx).into_any_element()
            })
            .into_any_element()
    }

    fn passkey_row(&self, passkey: &Passkey, cx: &mut Context<Self>) -> AnyElement {
        let id = passkey.id;
        if let Some((renamed, input)) = &self.renaming
            && *renamed == id
        {
            return h_flex()
                .id(SharedString::from(format!("security-passkey-{id}")))
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .child(Input::new(input).aria_label(tr::security::passkey_name_label())),
                )
                .child(
                    Button::new("security-passkey-save")
                        .outline()
                        .label(tr::security::save())
                        .on_click(
                            cx.listener(|panel, _, window, cx| panel.rename_passkey(window, cx)),
                        ),
                )
                .child(
                    Button::new("security-passkey-rename-cancel")
                        .outline()
                        .label(tr::security::cancel())
                        .on_click(cx.listener(|panel, _, _, cx| {
                            panel.renaming = None;
                            cx.notify();
                        })),
                )
                .into_any_element();
        }
        let detail = added_and_used(
            &self.io,
            passkey.created_at,
            passkey.last_used_at,
            tr::security::passkey_added,
            tr::security::passkey_last_used,
        );
        let rename = format!("{} {}", tr::security::rename(), passkey.name);
        let remove = format!("{} {}", tr::security::remove(), passkey.name);
        let passkey_for_rename = passkey.clone();
        row(
            SharedString::from(format!("security-passkey-{id}")),
            passkey.name.clone(),
            detail,
            cx,
        )
        .child(
            h_flex()
                .gap_1()
                .flex_none()
                .child(
                    Button::new(SharedString::from(format!("security-passkey-rename-{id}")))
                        .outline()
                        .icon(Icon::PencilSimple.sized(14.))
                        .accessibility_label(rename.clone())
                        .tooltip(rename)
                        .on_click(cx.listener(move |panel, _, window, cx| {
                            panel.start_renaming(&passkey_for_rename, window, cx)
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("security-passkey-remove-{id}")))
                        .outline()
                        .danger()
                        .icon(Icon::Trash.sized(14.))
                        .accessibility_label(remove.clone())
                        .tooltip(remove)
                        .on_click(cx.listener(move |panel, _, window, cx| {
                            panel.change(
                                move |client| async move {
                                    client
                                        .call(operations::remove_passkey(&me(), &id))
                                        .await
                                        .map(|()| Changed::Nothing)
                                },
                                window,
                                cx,
                            )
                        })),
                ),
        )
        .into_any_element()
    }

    fn identities_section(
        &self,
        settings: &SecuritySettings,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let linked = linked_identities(settings);
        let unlinked: Vec<&OfferedIdentityProvider> = self
            .offered
            .iter()
            .filter(|offered| {
                !linked
                    .iter()
                    .any(|identity| identity.provider == offered.id)
            })
            .collect();
        if linked.is_empty() && self.offered.is_empty() {
            return None;
        }
        let can_link = handoff::runs_providers(&self.io);
        Some(
            section(
                "security-identities",
                tr::security::identities_heading(),
                cx,
            )
            .child(hint(tr::security::identities_hint(), cx))
            .map(|this| {
                if linked.is_empty() {
                    this.child(div().text_sm().child(tr::security::no_identities()))
                } else {
                    this.child(
                        v_flex().gap_1().children(
                            linked
                                .iter()
                                .map(|identity| self.identity_row(identity, cx)),
                        ),
                    )
                }
            })
            .when(can_link && !unlinked.is_empty(), |this| {
                this.child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .children(unlinked.into_iter().map(|provider| {
                            let waiting = self.linking == Some(provider.id);
                            let offered = provider.clone();
                            Button::new(SharedString::from(format!(
                                "security-link-{}",
                                provider.id
                            )))
                            .outline()
                            .label(if waiting {
                                handoff::provider_waiting(&provider.name)
                            } else {
                                tr::security::link(&provider.name)
                            })
                            .disabled(self.linking.is_some())
                            .on_click(cx.listener(
                                move |panel, _, window, cx| panel.link(&offered, window, cx),
                            ))
                        })),
                )
            })
            .into_any_element(),
        )
    }

    fn identity_row(&self, identity: &LinkedIdentity, cx: &mut Context<Self>) -> AnyElement {
        let detail = added_and_used(
            &self.io,
            identity.created_at,
            identity.last_used_at,
            tr::security::identity_linked,
            tr::security::identity_last_used,
        );
        let unlink = tr::security::unlink_label(&identity.provider_name);
        let id = identity.id;
        row(
            SharedString::from(format!("security-identity-{id}")),
            identity.provider_name.clone(),
            detail,
            cx,
        )
        .child(
            Button::new(SharedString::from(format!("security-unlink-{id}")))
                .outline()
                .danger()
                .icon(Icon::LinkBreak.sized(14.))
                .accessibility_label(unlink.clone())
                .tooltip(unlink)
                .on_click(cx.listener(move |panel, _, window, cx| {
                    panel.change(
                        move |client| async move {
                            client
                                .call(operations::unlink_identity(&me(), &id))
                                .await
                                .map(|()| Changed::Nothing)
                        },
                        window,
                        cx,
                    )
                })),
        )
        .into_any_element()
    }

    fn recovery_section(&self, settings: &SecuritySettings, cx: &mut Context<Self>) -> AnyElement {
        section("security-recovery", tr::security::recovery_heading(), cx)
            .child(if settings.two_factor_enabled {
                h_flex()
                    .gap_2()
                    .justify_between()
                    .child(div().text_sm().child(tr::security::recovery_remaining(
                        settings.recovery_codes_remaining,
                    )))
                    .child(
                        Button::new("security-recovery-regenerate")
                            .outline()
                            .label(tr::security::regenerate())
                            .on_click(cx.listener(|panel, _, window, cx| {
                                panel.change(
                                    |client| async move {
                                        client
                                            .call(operations::regenerate_recovery_codes(&me()))
                                            .await
                                            .map(|codes| Changed::Codes(codes.codes))
                                    },
                                    window,
                                    cx,
                                )
                            })),
                    )
                    .into_any_element()
            } else {
                hint(tr::security::recovery_off(), cx).into_any_element()
            })
            .into_any_element()
    }

    fn devices_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let (client, io) = (self.client.clone(), self.io.clone());
        section("security-devices", tr::device_link::heading(), cx)
            .child(hint(tr::device_link::section_hint(), cx))
            .child(crate::device_link::other_device_buttons(&client, &io))
            .into_any_element()
    }

    fn sign_ins_section(&self, cx: &mut Context<Self>) -> AnyElement {
        section("security-sign-ins", tr::security::sign_ins_heading(), cx)
            .child(
                h_flex()
                    .gap_2()
                    .justify_between()
                    .child(div().text_sm().min_w_0().flex_1().child(if self.ended {
                        tr::security::signed_out_elsewhere()
                    } else {
                        tr::security::sign_ins_hint()
                    }))
                    .child(
                        Button::new("security-sign-out-everywhere")
                            .outline()
                            .danger()
                            .label(tr::security::sign_out_everywhere())
                            .disabled(self.ending)
                            .on_click(cx.listener(|panel, _, window, cx| {
                                panel.end_other_sign_ins(window, cx)
                            })),
                    ),
            )
            .children(failed(
                "security-sign-ins-error",
                self.end_error.clone(),
                cx,
            ))
            .into_any_element()
    }

    fn delete_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let (client, io, accounts) = (self.client.clone(), self.io.clone(), self.accounts.clone());
        section(
            "security-delete-account",
            tr::security::delete_account_heading(),
            cx,
        )
        .child(
            h_flex()
                .gap_2()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .min_w_0()
                        .flex_1()
                        .child(tr::security::delete_account_hint()),
                )
                .child(
                    Button::new("security-delete-account")
                        .outline()
                        .danger()
                        .label(tr::security::delete_account())
                        .on_click(move |_, window, cx| {
                            delete::confirm(&client, &io, accounts.as_ref(), false, window, cx)
                        }),
                ),
        )
        .into_any_element()
    }
}

pub(crate) mod delete;

impl Render for SecurityPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(settings) = self.settings.clone() else {
            return v_flex()
                .id("security")
                .gap_3()
                .child(if self.failed {
                    hint(tr::security::load_failed(), cx).into_any_element()
                } else {
                    // About as tall as the password's, second factors', and devices' sections.
                    let heights = [112., 80., 96.];
                    waiting::blocks("security-loading", tr::security::loading(), &heights)
                        .into_any_element()
                })
                .into_any_element();
        };
        let foreign = self.foreign();
        let enrolling = self
            .client
            .session()
            .is_some_and(|session| session.two_factor_enrollment_required);
        let status = format!(
            "{}{}",
            if settings.two_factor_enabled {
                tr::security::two_factor_on()
            } else {
                tr::security::two_factor_off()
            },
            if settings.two_factor_required {
                format!(" {}", tr::security::two_factor_required())
            } else {
                String::new()
            }
        );
        v_flex()
            .id("security")
            .gap_4()
            .child(div().text_sm().child(status))
            .children(failed("security-error", self.error.clone(), cx))
            .when(!foreign, |this| {
                let password = self.password_section(&settings, cx);
                this.child(anchor(Setting::UserSecurityPassword, password, cx))
            })
            .child(anchor(
                Setting::UserSecurityAuthenticator,
                self.authenticator_section(&settings, window, cx),
                cx,
            ))
            .child(anchor(
                Setting::UserSecurityPasskeys,
                self.passkeys_section(&settings, cx),
                cx,
            ))
            .when(!foreign, |this| {
                this.children(
                    self.identities_section(&settings, cx)
                        .map(|identities| anchor(Setting::UserSecurityIdentities, identities, cx)),
                )
            })
            .child(anchor(
                Setting::UserSecurityRecovery,
                self.recovery_section(&settings, cx),
                cx,
            ))
            .when(!foreign && !enrolling, |this| {
                let devices = self.devices_section(cx);
                let sign_ins = self.sign_ins_section(cx);
                this.child(anchor(Setting::UserSecurityDevices, devices, cx))
                    .child(anchor(Setting::UserSecuritySignIns, sign_ins, cx))
            })
            .when(!foreign, |this| {
                let delete = self.delete_section(cx);
                this.child(anchor(Setting::UserSecurityDeleteAccount, delete, cx))
            })
            .into_any_element()
    }
}

/// A section of the panel: a heading over what it holds.
pub(crate) fn section(id: &'static str, heading: String, cx: &App) -> Stateful<Div> {
    let tokens = cx.tokens();
    plane(cx)
        .id(id)
        .role(Role::Group)
        .aria_label(heading.clone())
        .child(
            crate::spoken::heading(SharedString::from(format!("{id}-heading")), 3, heading)
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tokens.ink_muted),
        )
}

/// A passkey or a linked identity: its name over when it was added and last used, with its
/// buttons beside.
fn row(id: SharedString, name: String, detail: String, cx: &App) -> Stateful<Div> {
    let tokens = cx.tokens();
    h_flex()
        .id(id)
        .gap_2()
        .items_center()
        .justify_between()
        .rounded_md()
        .px_3()
        .py_2()
        .bg(tokens.surface)
        .child(
            v_flex()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(name),
                )
                .child(div().text_xs().text_color(tokens.ink_muted).child(detail)),
        )
}

/// "Added {date}", and ", last used {date}" when it has been.
fn added_and_used(
    io: &Io,
    created_at: chrono::DateTime<chrono::Utc>,
    last_used_at: Option<chrono::DateTime<chrono::Utc>>,
    added: fn(String) -> String,
    used: fn(String) -> String,
) -> String {
    let date = |at: chrono::DateTime<chrono::Utc>| i18n::date(io.local_time(at.timestamp_millis()));
    let added = added(date(created_at));
    match last_used_at {
        Some(at) => format!("{added}, {}", used(date(at))),
        None => added,
    }
}

/// A key in groups of four, as an authenticator app asks for it to be typed.
fn grouped(secret: &str) -> String {
    secret
        .chars()
        .collect::<Vec<_>>()
        .chunks(4)
        .map(|group| group.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A field with its label, a hint or its error beneath.
pub(crate) fn field(
    id: &'static str,
    label: String,
    input: &Entity<InputState>,
    hint_text: Option<String>,
    error: Option<String>,
    cx: &App,
) -> Div {
    hinted(id, label, Input::new(input), hint_text, error, cx)
}

/// A [`field`] a code is typed in, in the code font, as the TypeScript client's are (`font-mono`).
pub(crate) fn code_field(
    id: &'static str,
    label: String,
    input: &Entity<InputState>,
    hint_text: Option<String>,
    error: Option<String>,
    cx: &App,
) -> Div {
    hinted(
        id,
        label,
        Input::new(input).code_font(cx),
        hint_text,
        error,
        cx,
    )
}

/// A [`code_field`] a one-time code is typed in, its characters spaced apart, as the TypeScript
/// client's are (`font-mono tracking-widest`).
pub(crate) fn one_time_code_field(
    id: &'static str,
    label: String,
    input: &Entity<InputState>,
    hint_text: Option<String>,
    error: Option<String>,
    cx: &App,
) -> Div {
    hinted(
        id,
        label,
        Input::new(input).code_font(cx).tracking_widest(),
        hint_text,
        error,
        cx,
    )
}

fn hinted(
    id: &'static str,
    label: String,
    input: Input,
    hint_text: Option<String>,
    error: Option<String>,
    cx: &App,
) -> Div {
    labelled(label.clone().into(), input.aria_label(label)).map(|this| match error {
        Some(error) => this.children(failed(id, Some(error), cx)),
        None => this.children(hint_text.map(|text| hint(text, cx))),
    })
}

/// Why `password` is refused before a round trip: shorter than the deployment allows, counted as
/// the server counts it, in bytes of UTF-8 (`shortPassword`); `None` when it is not, or the
/// limits are not known. The server remains the authority.
pub(crate) fn short_password(
    password: &str,
    limits: Option<aspen_wire::limits::Limits>,
) -> Option<String> {
    let limits = limits?;
    (password.len() < limits.password_min_bytes as usize)
        .then(|| tr::password_hint(limits.password_min_bytes))
}

/// Tells of a failure that has no form to show it in.
pub(crate) fn toast(text: String, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::new().message(text), cx);
}
