//! The account's email address and what it receives there (`EmailPanel.tsx`): the address,
//! which can be added, changed, or removed (each a security change, so it may ask the person to
//! confirm it's them first, `security::reauth`), its verification by the code mailed to it, and,
//! outside the verification gate, whether the profile shows it, the newsletter, and the daily
//! digest with its time zone and hour. Settings opens it as a dialog (`EmailDialog.tsx`) where
//! the deployment sends email and the account is a person of it ([`offered`]); the gate a
//! session owing a verified address sees (`security::gates`) shows only what verifies it.
//!
//! The account is read as it opens and again on each `emailAccountChanged` (`Topic::Email`),
//! so another device's changes show; the deployment's policy (whether an address is required,
//! whether it has a newsletter) is read as it opens, since its administrators may change it.

use crate::dialogs::{Enter, PlanesDialog as _, PlanesFrame};
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::layout::BesideLarge as _;
use crate::manage::{failed, hint, labelled};
use crate::named_menu::{NamedDropdownMenu as _, dropdown};
use crate::security::reauth::with_reauth;
use crate::security::{field, one_time_code_field, section};
use crate::settings::choice;
use crate::settings_search::{Reveal, Setting, Surface, anchor};
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::{
    EmailAccount, EmailAccountUpdateRequest, EmailAddressRequest, EmailPolicy,
    EmailVerificationRequest, operations,
};
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::net::{Client, me};
use aspen_client_core::store::Topic;
use aspen_client_core::sync::{ChangeSubscription, Sync};
use aspen_client_io::Io;
use aspen_wire::message_enum::User;
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeSet;
use std::rc::Rc;

/// The time zone a digest is sent by until one is chosen, which the server starts every
/// account with.
const UTC: &str = "UTC";

/// How tall the lists of hours and time zones grow before they scroll (`max-h-72`).
const LIST_HEIGHT: f32 = 288.;

/// Whether Settings offers Email: the deployment sends email, and `me` is a person of it, since
/// a bot, or a user of another deployment, has no address here.
pub fn offered(policy: Option<&EmailPolicy>, me: Option<&User>) -> bool {
    policy.is_some_and(|policy| policy.available)
        && me.is_some_and(|me| !me.bot && me.home_domain.is_none())
}

/// Opens Email over what is open, for the account `sync` signs in, and goes to `setting`, one
/// of its parts the settings search picked, once it is drawn.
pub fn open(sync: &Sync, io: &Io, setting: Option<Setting>, window: &mut Window, cx: &mut App) {
    let panel = cx.new(|cx| {
        EmailPanel::new(
            sync.client().clone(),
            io.clone(),
            Some(sync.clone()),
            false,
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
    // Each of its forms (the address, the code, the time zone) acts on Enter in its field.
    crate::unsaved::open(&panel, Enter::InFields, window, cx, {
        let panel = panel.clone();
        move |dialog, window, cx| {
            // Held by the dialog, so a jump into it is given up once it closes.
            let _open = &surface;
            let room = (window.viewport_size().height - px(200.)).max(px(240.));
            dialog
                .w(PlanesFrame::Narrow.width(window))
                .holds_planes(cx)
                .title(tr::email::title())
                .child(
                    div()
                        .id("email-scroll")
                        .role(Role::ScrollView)
                        .max_h(room)
                        .overflow_y_scroll()
                        .track_scroll(&tracked)
                        .child(panel.clone())
                        .test_support(),
                )
        }
    });
}

/// The time zone this device keeps, which a digest is first sent by.
fn device_time_zone() -> String {
    jiff::tz::TimeZone::system()
        .iana_name()
        .unwrap_or(UTC)
        .to_owned()
}

/// Every time zone this device knows, in order, with UTC and `current`, so a zone chosen on
/// another device is always among them.
fn time_zones(current: &str) -> Vec<String> {
    let mut known: BTreeSet<String> = jiff::tz::db()
        .available()
        .map(|name| name.as_str().to_owned())
        .collect();
    known.insert(UTC.to_owned());
    known.insert(current.to_owned());
    known.into_iter().collect()
}

/// The address being added or changed.
struct Editing {
    address: Entity<InputState>,
    error: Option<String>,
    pending: bool,
    _address: Subscription,
}

/// Whether a new code was asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Resent {
    Idle,
    Sending,
    Sent,
}

/// The digest's time zone, found by typing part of its name (`ZonePicker`).
struct ZonePicker {
    /// The zone the account has, which the field shows until something else is typed.
    zone: String,
    zones: Vec<String>,
    field: Entity<InputState>,
    _field: Subscription,
}

pub struct EmailPanel {
    client: Client,
    io: Io,
    /// The verification gate's panel, which offers only what verifies the address.
    gate: bool,
    account: Option<EmailAccount>,
    policy: Option<EmailPolicy>,
    policy_failed: bool,
    /// The last read of the account failed.
    failed: bool,
    editing: Option<Editing>,
    /// The address is being removed.
    removing: bool,
    address_error: Option<String>,
    code: Entity<InputState>,
    code_error: Option<String>,
    verifying: bool,
    resent: Resent,
    resend_error: Option<String>,
    /// A preference is being changed.
    changing: bool,
    preferences_error: Option<String>,
    zone: Option<ZonePicker>,
    /// The read in flight; a newer one replaces it, so an older answer never lands after it.
    reading: Option<Task<()>>,
    _code: Subscription,
    _changes: Option<(ChangeSubscription, Task<()>)>,
}

impl crate::unsaved::Unsaved for EmailPanel {
    /// An address typed into the form, which opens empty (`EmailPanel.tsx`).
    fn unsaved(&self, cx: &App) -> bool {
        self.editing
            .as_ref()
            .is_some_and(|editing| !editing.address.read(cx).value().trim().is_empty())
    }
}

impl EmailPanel {
    /// The panel for the account `client` signs in, following `sync`'s `emailAccountChanged`
    /// where there is one (the gate's session has no stream).
    pub fn new(
        client: Client,
        io: Io,
        sync: Option<Sync>,
        gate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let code = cx.new(|cx| InputState::new(window, cx));
        let events =
            cx.subscribe_in(
                &code,
                window,
                |panel, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => panel.verify(window, cx),
                    InputEvent::Change => {
                        if panel.code_error.take().is_some() {
                            cx.notify();
                        }
                    }
                    InputEvent::Focus | InputEvent::Blur => {}
                },
            );
        let changes = sync.map(|sync| {
            let (told, mut heard) = mpsc::unbounded();
            let subscription = sync.on_change(Rc::new(move |topics: &[Topic]| {
                if topics.contains(&Topic::Email) {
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
        let reading = client.clone();
        cx.spawn(async move |panel, cx| {
            let profile = reading.deployment_profile().await;
            let _ = panel.update(cx, |panel, cx| {
                match profile {
                    // A deployment that predates email sends none.
                    Ok(profile) => {
                        panel.policy = Some(profile.email.unwrap_or(EmailPolicy {
                            available: false,
                            required: false,
                            verification_required: false,
                            newsletter: false,
                        }))
                    }
                    // Unread, whether the address may be removed is unknown, so nothing is shown.
                    Err(_) => panel.policy_failed = true,
                }
                cx.notify();
            });
        })
        .detach();
        let mut panel = EmailPanel {
            client,
            io,
            gate,
            account: None,
            policy: None,
            policy_failed: false,
            failed: false,
            editing: None,
            removing: false,
            address_error: None,
            code,
            code_error: None,
            verifying: false,
            resent: Resent::Idle,
            resend_error: None,
            changing: false,
            preferences_error: None,
            zone: None,
            reading: None,
            _code: events,
            _changes: changes,
        };
        panel.reload(cx);
        panel
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.reading = Some(cx.spawn(async move |panel, cx| {
            let read = client.call(operations::get_email(&me())).await;
            let _ = panel.update(cx, |panel, cx| {
                match read {
                    Ok(account) => {
                        panel.failed = false;
                        panel.adopt(account, cx);
                    }
                    Err(_) => panel.failed = true,
                }
                cx.notify();
            });
        }));
    }

    /// Shows `account`; verified, or with no address left to verify, the account no longer owes
    /// the gate.
    fn adopt(&mut self, account: EmailAccount, cx: &mut Context<Self>) {
        if account.verified || account.address.is_none() {
            self.client.mark_email_verified();
        }
        // Chosen anew, the zone's field starts from the zone the server now has.
        if self
            .zone
            .as_ref()
            .is_some_and(|picker| picker.zone != account.digest_time_zone)
        {
            self.zone = None;
        }
        self.account = Some(account);
        cx.notify();
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = cx.new(|cx| InputState::new(window, cx).spell_check(false));
        address.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(
            &address,
            window,
            |panel, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => panel.save(window, cx),
                InputEvent::Change => {
                    if let Some(editing) = &mut panel.editing
                        && editing.error.take().is_some()
                    {
                        cx.notify();
                    }
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        self.editing = Some(Editing {
            address,
            error: None,
            pending: false,
            _address: events,
        });
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = &mut self.editing else {
            return;
        };
        let address = editing.address.read(cx).value().trim().to_owned();
        if editing.pending || address.is_empty() {
            return;
        }
        editing.pending = true;
        editing.error = None;
        self.address_error = None;
        cx.notify();
        let (client, io) = (self.client.clone(), self.io.clone());
        cx.spawn_in(window, async move |panel, cx| {
            let request = EmailAddressRequest { address };
            let changed = with_reauth(
                &client,
                &io,
                || client.call(operations::set_email_address(&me(), &request)),
                cx,
            )
            .await;
            let _ = panel.update(cx, |panel, cx| {
                match changed {
                    Ok(Some(account)) => {
                        panel.editing = None;
                        panel.resent = Resent::Idle;
                        panel.adopt(account, cx);
                    }
                    Ok(None) => {
                        if let Some(editing) = &mut panel.editing {
                            editing.pending = false;
                        }
                    }
                    Err(error) => {
                        if let Some(editing) = &mut panel.editing {
                            editing.pending = false;
                            editing.error = Some(failure_text(&error, client.base_url()));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.removing {
            return;
        }
        self.removing = true;
        self.address_error = None;
        cx.notify();
        let (client, io) = (self.client.clone(), self.io.clone());
        cx.spawn_in(window, async move |panel, cx| {
            let removed = with_reauth(
                &client,
                &io,
                || client.call(operations::remove_email_address(&me())),
                cx,
            )
            .await;
            let _ = panel.update(cx, |panel, cx| {
                panel.removing = false;
                match removed {
                    Ok(Some(())) => panel.reload(cx),
                    Ok(None) => {}
                    Err(error) => {
                        panel.address_error = Some(failure_text(&error, client.base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn verify(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let code = self.code.read(cx).value().trim().to_owned();
        if self.verifying || code.is_empty() {
            return;
        }
        self.verifying = true;
        self.code_error = None;
        cx.notify();
        let client = self.client.clone();
        cx.spawn_in(window, async move |panel, cx| {
            let verified = client
                .call(operations::verify_email(
                    &me(),
                    &EmailVerificationRequest { code },
                ))
                .await;
            let _ = panel.update(cx, |panel, cx| {
                panel.verifying = false;
                match verified {
                    Ok(account) => panel.adopt(account, cx),
                    Err(error) => panel.code_error = Some(failure_text(&error, client.base_url())),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn resend(&mut self, cx: &mut Context<Self>) {
        self.resent = Resent::Sending;
        self.resend_error = None;
        cx.notify();
        let client = self.client.clone();
        cx.spawn(async move |panel, cx| {
            let sent = client
                .call(operations::resend_email_verification(&me()))
                .await;
            let _ = panel.update(cx, |panel, cx| {
                match sent {
                    Ok(()) => panel.resent = Resent::Sent,
                    Err(error) => {
                        panel.resent = Resent::Idle;
                        panel.resend_error = Some(failure_text(&error, client.base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Changes what the address receives, as `update` says.
    fn change(&mut self, update: EmailAccountUpdateRequest, cx: &mut Context<Self>) {
        if self.changing {
            return;
        }
        self.changing = true;
        self.preferences_error = None;
        cx.notify();
        let client = self.client.clone();
        cx.spawn(async move |panel, cx| {
            let changed = client.call(operations::update_email(&me(), &update)).await;
            let _ = panel.update(cx, |panel, cx| {
                panel.changing = false;
                match changed {
                    Ok(account) => panel.adopt(account, cx),
                    Err(error) => {
                        panel.preferences_error = Some(failure_text(&error, client.base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Turns the digest on or off. One first turned on is sent by this device's clock, unless a
    /// zone was chosen.
    fn set_digest(&mut self, digest: bool, cx: &mut Context<Self>) {
        let Some(account) = &self.account else {
            return;
        };
        let device = device_time_zone();
        let digest_time_zone =
            (digest && account.digest_time_zone == UTC && device != UTC).then_some(device);
        self.change(
            EmailAccountUpdateRequest {
                digest: Some(digest),
                digest_time_zone,
                ..Default::default()
            },
            cx,
        );
    }

    /// The zone picker for `zone`, made as the digest's fields are first drawn.
    fn zone_picker(&mut self, zone: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.zone.as_ref().is_some_and(|picker| picker.zone == zone) {
            return;
        }
        let field = cx.new(|cx| InputState::new(window, cx).default_value(zone.to_owned()));
        let events =
            cx.subscribe_in(
                &field,
                window,
                |panel, _, event: &InputEvent, _, cx| match event {
                    InputEvent::PressEnter { .. } => {
                        if let Some(first) = panel.zone_matches(cx).into_iter().next() {
                            panel.pick_zone(first, cx);
                        }
                    }
                    InputEvent::Change => cx.notify(),
                    InputEvent::Focus | InputEvent::Blur => {}
                },
            );
        self.zone = Some(ZonePicker {
            zone: zone.to_owned(),
            zones: time_zones(zone),
            field,
            _field: events,
        });
    }

    /// The zones whose names hold what the zone's field holds, ignoring case; none while it
    /// shows the zone the account has, which narrows nothing.
    fn zone_matches(&self, cx: &App) -> Vec<String> {
        let Some(picker) = &self.zone else {
            return Vec::new();
        };
        let typed = picker.field.read(cx).value().trim().to_lowercase();
        if typed == picker.zone.to_lowercase() {
            return Vec::new();
        }
        picker
            .zones
            .iter()
            .filter(|zone| zone.to_lowercase().contains(&typed))
            .cloned()
            .collect()
    }

    fn pick_zone(&mut self, zone: String, cx: &mut Context<Self>) {
        if self
            .account
            .as_ref()
            .is_some_and(|account| account.digest_time_zone == zone)
        {
            return;
        }
        self.change(
            EmailAccountUpdateRequest {
                digest_time_zone: Some(zone),
                ..Default::default()
            },
            cx,
        );
    }

    fn address_section(&self, account: &EmailAccount, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let address = account.address.clone();
        let required = self.policy.as_ref().is_some_and(|policy| policy.required);
        let removable = address.is_some() && !self.gate && !required;
        let section = section("email-address", tr::email::address_heading(), cx)
            .child(match &address {
                None => hint(tr::email::no_address(), cx).into_any_element(),
                Some(address) => h_flex()
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .text_sm()
                    .child(Icon::EnvelopeSimple.sized(16.).text_color(tokens.ink_muted))
                    .child(
                        div()
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM)
                            .child(address.clone()),
                    )
                    .child(
                        div()
                            .text_color(if account.verified {
                                tokens.ink_muted
                            } else {
                                tokens.danger
                            })
                            .child(if account.verified {
                                tr::email::verified()
                            } else {
                                tr::email::unverified()
                            }),
                    )
                    .into_any_element(),
            })
            .when(address.is_some() && !self.gate, |section| {
                section.child(hint(tr::email::address_hint(), cx))
            })
            .children(failed("email-remove-error", self.address_error.clone(), cx))
            .child(match &self.editing {
                None => h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("email-edit")
                            .outline()
                            .label(if address.is_none() {
                                tr::email::add_address()
                            } else {
                                tr::email::change_address()
                            })
                            .on_click(cx.listener(|panel, _, window, cx| panel.edit(window, cx))),
                    )
                    .when(removable, |row| {
                        row.child(
                            Button::new("email-remove")
                                .outline()
                                .danger()
                                .label(tr::email::remove_address())
                                .disabled(self.removing)
                                .on_click(
                                    cx.listener(|panel, _, window, cx| panel.remove(window, cx)),
                                ),
                        )
                    })
                    .into_any_element(),
                Some(editing) => v_flex()
                    .gap_3()
                    .child(field(
                        "email-address-error",
                        if address.is_none() {
                            tr::email::address_label()
                        } else {
                            tr::email::new_address_label()
                        },
                        &editing.address,
                        Some(tr::email::code_will_be_sent()),
                        editing.error.clone(),
                        cx,
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("email-save")
                                    .primary()
                                    .large()
                                    .label(if editing.pending {
                                        tr::email::saving()
                                    } else {
                                        tr::email::save_address()
                                    })
                                    .disabled(editing.pending)
                                    .on_click(
                                        cx.listener(|panel, _, window, cx| panel.save(window, cx)),
                                    ),
                            )
                            .child(
                                Button::new("email-cancel")
                                    .outline()
                                    .beside_large()
                                    .label(tr::email::cancel())
                                    .on_click(cx.listener(|panel, _, _, cx| {
                                        panel.editing = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element(),
            });
        anchor(Setting::UserEmailAddress, section, cx)
    }

    fn verify_section(&self, address: String, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        section("email-verify", tr::email::verify_heading(), cx)
            .child(hint(tr::email::verify_prompt(&address), cx))
            .child(one_time_code_field(
                "email-code-error",
                tr::email::code_label(),
                &self.code,
                None,
                self.code_error.clone(),
                cx,
            ))
            .child(
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .items_center()
                    .child(
                        Button::new("email-verify")
                            .primary()
                            .large()
                            .label(if self.verifying {
                                tr::email::verifying()
                            } else {
                                tr::email::verify()
                            })
                            .disabled(self.verifying)
                            .on_click(cx.listener(|panel, _, window, cx| panel.verify(window, cx))),
                    )
                    .child(
                        Button::new("email-resend")
                            .link()
                            .label(tr::email::resend())
                            .disabled(self.resent == Resent::Sending)
                            .on_click(cx.listener(|panel, _, _, cx| panel.resend(cx))),
                    )
                    .when(self.resent == Resent::Sent, |this| {
                        this.child(
                            crate::spoken::said("email-resent", tr::email::resent())
                                .text_sm()
                                .text_color(tokens.ink_muted),
                        )
                    }),
            )
            .children(failed("email-resend-error", self.resend_error.clone(), cx))
            .into_any_element()
    }

    fn preferences_section(
        &mut self,
        account: &EmailAccount,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let newsletter = self.policy.as_ref().is_some_and(|policy| policy.newsletter);
        let pending = self.changing;
        let view = cx.entity().downgrade();
        let changing = move |update: fn(bool) -> EmailAccountUpdateRequest| {
            let view = view.clone();
            move |checked: bool, _: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |panel, cx| panel.change(update(checked), cx));
            }
        };
        let view = cx.entity().downgrade();
        let digest_view = view.clone();
        let shown = choice(
            "email-shown",
            tr::email::show_on_profile(),
            tr::email::show_on_profile_hint(),
            account.shown,
            pending,
            changing(|shown| EmailAccountUpdateRequest {
                shown: Some(shown),
                ..Default::default()
            }),
            cx,
        );
        let subscribed = (newsletter || account.newsletter).then(|| {
            choice(
                "email-newsletter",
                tr::email::newsletter(),
                tr::email::newsletter_hint(),
                account.newsletter,
                pending,
                changing(|newsletter| EmailAccountUpdateRequest {
                    newsletter: Some(newsletter),
                    ..Default::default()
                }),
                cx,
            )
        });
        let digest = choice(
            "email-digest",
            tr::email::digest(),
            tr::email::digest_hint(),
            account.digest,
            pending,
            move |digest, _, cx| {
                let _ = digest_view.update(cx, |panel, cx| panel.set_digest(digest, cx));
            },
            cx,
        );
        let when = account
            .digest
            .then(|| self.digest_fields(account, window, cx));
        section("email-preferences", tr::email::preferences_heading(), cx)
            .when(!account.verified, |section| {
                section.child(hint(tr::email::preferences_unverified(), cx))
            })
            .child(anchor(Setting::UserEmailShowOnProfile, shown, cx))
            .children(subscribed)
            .child(anchor(Setting::UserEmailDigest, digest, cx))
            .children(when)
            .children(failed(
                "email-preferences-error",
                self.preferences_error.clone(),
                cx,
            ))
            .into_any_element()
    }

    /// The digest's time zone and the hour it is sent at.
    fn digest_fields(
        &mut self,
        account: &EmailAccount,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.zone_picker(&account.digest_time_zone, window, cx);
        let matches = self.zone_matches(cx);
        let picker = self.zone.as_ref().expect("made above");
        let view = cx.entity().downgrade();
        let zone_label = tr::email::time_zone();
        let zone = v_flex()
            .gap_1()
            .flex_1()
            .min_w(px(180.))
            .child(field(
                "email-zone-error",
                zone_label.clone(),
                &picker.field,
                None,
                None,
                cx,
            ))
            .when(!matches.is_empty(), |zone| {
                zone.child(
                    v_flex()
                        .id("email-zones")
                        .role(Role::ListBox)
                        .aria_label(zone_label)
                        .max_h(px(LIST_HEIGHT))
                        .overflow_y_scroll()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.tokens().line)
                        .p_1()
                        .children(matches.into_iter().enumerate().map(|(at, zone)| {
                            let view = view.clone();
                            let chosen = zone == account.digest_time_zone;
                            // Each name starts at the list's edge, as the TypeScript client's
                            // options do (`optionClass`), so a column of them reads down.
                            Button::new(("email-zone", at))
                                .ghost()
                                .small()
                                .role(Role::ListBoxOption)
                                .aria_selected(chosen)
                                .accessibility_label(zone.clone())
                                .disabled(self.changing)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .when(chosen, |name| {
                                            name.font_weight(FontWeight::MEDIUM)
                                                .text_color(cx.tokens().accent)
                                        })
                                        .child(zone.clone()),
                                )
                                .on_click(move |_, _, cx| {
                                    let _ = view
                                        .update(cx, |panel, cx| panel.pick_zone(zone.clone(), cx));
                                })
                        })),
                )
            });
        let current = account.digest_hour;
        let hour_label = tr::email::digest_hour();
        let hour_name = |hour: i32| u8::try_from(hour).map(i18n::hour).unwrap_or_default();
        let hour = labelled(
            hour_label.clone().into(),
            dropdown("email-digest-hour", hour_label.clone(), hour_name(current))
                .disabled(self.changing)
                .named_menu(hour_label, move |menu, _, _| {
                    (0..24).fold(
                        menu.scrollable(true).max_h(px(LIST_HEIGHT)),
                        |menu, hour| {
                            let view = view.clone();
                            menu.item(
                                PopupMenuItem::new(hour_name(hour))
                                    .checked(hour == current)
                                    .on_click(move |_, _, cx| {
                                        let _ = view.update(cx, |panel, cx| {
                                            panel.change(
                                                EmailAccountUpdateRequest {
                                                    digest_hour: Some(hour),
                                                    ..Default::default()
                                                },
                                                cx,
                                            )
                                        });
                                    }),
                            )
                        },
                    )
                }),
        )
        .flex_1()
        .min_w(px(140.));
        h_flex()
            .gap_3()
            .flex_wrap()
            .items_start()
            .child(zone)
            .child(hour)
    }
}

impl Render for EmailPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (Some(account), Some(_)) = (self.account.clone(), self.policy.as_ref()) else {
            return if self.failed || self.policy_failed {
                hint(tr::email::load_failed(), cx).into_any_element()
            } else {
                waiting::blocks("email-loading", tr::email::loading(), &[96.]).into_any_element()
            };
        };
        let address = self.address_section(&account, cx);
        let verify = account
            .address
            .clone()
            .filter(|_| !account.verified)
            .map(|address| self.verify_section(address, cx));
        let preferences = (!self.gate && account.address.is_some())
            .then(|| self.preferences_section(&account, window, cx));
        v_flex()
            .id("email-panel")
            .gap_4()
            .child(address)
            .children(verify)
            .children(preferences)
            .into_any_element()
    }
}
