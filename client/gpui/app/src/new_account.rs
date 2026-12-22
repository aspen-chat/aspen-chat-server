//! Making an account while signed out: registering with a password (`RegisterForm`), and the
//! account an identity provider's first sign-in offers (`ProviderAccountStep`). Both ask for an
//! email address where the deployment sends mail (required where it says so) and, once one is
//! typed and the deployment has a newsletter, whether to subscribe, unchecked until the person
//! checks it. The deployment's email policy is read each time a form opens. Server Problems are
//! shown at the field they concern, which clears its error as soon as it is edited.

use crate::failure::failure_text;
use crate::manage::{failed, hint};
use crate::security::{code_field, field, short_password};
use crate::sign_in::title;
use crate::signed_out::Go;
use crate::waiting;
use aspen_client_api::operations::{GetRegistrationInviteHeaders, GetRegistrationInviteQuery};
use aspen_client_api::{
    AccountOffer, EmailPolicy, ProblemCode, RegistrationInviteInclude, operations,
};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{Client, Error, NewAccount, PendingAccount};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// Which field a refusal is shown at.
#[derive(Clone, Copy, PartialEq)]
enum Field {
    Invite,
    Username,
    Password,
    Confirm,
    /// The form as a whole.
    Form,
}

/// The email address and newsletter choice both forms share.
struct Email {
    address: Entity<InputState>,
    /// `None` until the profile is read, and where the deployment sends no mail.
    policy: Option<EmailPolicy>,
    newsletter: bool,
}

impl Email {
    fn new(window: &mut Window, cx: &mut App) -> Email {
        Email {
            address: cx.new(|cx| InputState::new(window, cx).spell_check(false)),
            policy: None,
            newsletter: false,
        }
    }

    fn asked(&self) -> bool {
        self.policy.is_some_and(|policy| policy.available)
    }

    fn typed(&self, cx: &App) -> String {
        self.address.read(cx).value().trim().to_owned()
    }

    /// Whether the newsletter is offered: the deployment has one, and an address is typed or
    /// `given`.
    fn offers_newsletter(&self, given: bool, cx: &App) -> bool {
        self.policy.is_some_and(|policy| policy.newsletter) && (given || !self.typed(cx).is_empty())
    }

    fn field(&self, required: bool, cx: &App) -> Div {
        field(
            "new-account-email-error",
            tr::email::address_label(),
            &self.address,
            Some(if required {
                tr::email::register_required_hint()
            } else {
                tr::email::register_optional_hint()
            }),
            None,
            cx,
        )
    }

    fn newsletter<T: 'static>(&self, cx: &mut Context<T>, set: fn(&mut T) -> &mut Email) -> Div {
        v_flex()
            .gap_1()
            .child(
                Checkbox::new("new-account-newsletter")
                    .label(tr::email::newsletter_subscribe())
                    .checked(self.newsletter)
                    .on_click(cx.listener(move |form, checked: &bool, _, cx| {
                        set(form).newsletter = *checked;
                        cx.notify();
                    })),
            )
            .child(hint(tr::email::newsletter_subscribe_hint(), cx).pl(px(24.)))
    }
}

/// Where each refusal goes, and what is said at it.
#[derive(Default)]
struct Refusals(Vec<(Field, String)>);

impl Refusals {
    fn of(&self, field: Field) -> Option<String> {
        self.0
            .iter()
            .find(|(at, _)| *at == field)
            .map(|(_, said)| said.clone())
    }

    fn set(&mut self, field: Field, said: String) {
        self.clear(field);
        self.0.push((field, said));
    }

    fn clear(&mut self, field: Field) -> bool {
        let before = self.0.len();
        self.0.retain(|(at, _)| *at != field);
        self.0.len() != before
    }
}

/// Clears `field`'s refusal as soon as `input` is edited, and submits on Enter.
fn watch<T: Submits>(
    input: &Entity<InputState>,
    field: Field,
    window: &mut Window,
    cx: &mut Context<T>,
) -> Subscription {
    cx.subscribe_in(input, window, move |form, _, event: &InputEvent, _, cx| {
        match event {
            InputEvent::PressEnter { .. } => form.submit(cx),
            InputEvent::Change => {
                // The address decides whether the newsletter is offered.
                if form.refusals().clear(field) || field == Field::Form {
                    cx.notify();
                }
            }
            InputEvent::Focus | InputEvent::Blur => {}
        }
    })
}

trait Submits: Sized + 'static {
    fn submit(&mut self, cx: &mut Context<Self>);
    fn refusals(&mut self) -> &mut Refusals;
}

/// Places a refusal of a new account at its field: `validation` names the username's rules or
/// the address's, and only the server's text says which, so with an address asked for it shows
/// for the whole form.
fn place(error: &Error, email_asked: bool, base_url: &str) -> (Field, String) {
    let said = failure_text(error, base_url);
    let field = if error.is(ProblemCode::UsernameTaken) {
        Field::Username
    } else if error.is(ProblemCode::RegistrationInviteRequired)
        || error.is(ProblemCode::RegistrationInviteInvalid)
    {
        Field::Invite
    } else if error.is(ProblemCode::PasswordRequirementsNotMet) {
        Field::Password
    } else if error.is(ProblemCode::Validation) {
        if email_asked {
            Field::Form
        } else {
            Field::Username
        }
    } else {
        Field::Form
    };
    (field, said)
}

/// The community a dual invite's account joins as it is made.
enum Joins {
    /// The form came with no invite, or one that joins none.
    None,
    Reading,
    Community(String),
}

/// Creating an account, then signing in with the same credentials so the person lands in the
/// app without typing them twice. A registration invite is asked for where the deployment
/// requires one, or where a link brought one, filled in; a dual invite's community is named.
pub struct Register {
    client: Client,
    invite: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    confirm: Entity<InputState>,
    email: Email,
    invite_required: bool,
    /// Whether a link brought an invite.
    invited: bool,
    joins: Joins,
    refusals: Refusals,
    pending: bool,
    task: Option<Task<()>>,
    _reading: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Go> for Register {}

impl Submits for Register {
    fn submit(&mut self, cx: &mut Context<Self>) {
        Register::submit(self, cx)
    }

    fn refusals(&mut self) -> &mut Refusals {
        &mut self.refusals
    }
}

impl Register {
    pub fn new(
        client: Client,
        invite: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let invited = invite.is_some();
        let invite_input = cx.new(|cx| InputState::new(window, cx).spell_check(false));
        if let Some(code) = &invite {
            invite_input.update(cx, |input, cx| input.set_value(code.clone(), window, cx));
        }
        let username = cx.new(|cx| InputState::new(window, cx));
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let confirm = cx.new(|cx| InputState::new(window, cx).masked(true));
        let email = Email::new(window, cx);
        let _subscriptions = vec![
            watch(&invite_input, Field::Invite, window, cx),
            watch(&username, Field::Username, window, cx),
            watch(&password, Field::Password, window, cx),
            watch(&confirm, Field::Confirm, window, cx),
            watch(&email.address, Field::Form, window, cx),
        ];
        username.update(cx, |username, cx| username.focus(window, cx));
        let reading = client.clone();
        let _reading = cx.spawn(async move |this, cx| {
            let (profile, methods, joins) = futures::join!(
                reading.deployment_profile(),
                reading.auth_methods(),
                dual_invite_community(&reading, invite.as_deref()),
            );
            let _ = this.update(cx, |this, cx| {
                this.email.policy = profile.ok().and_then(|profile| profile.email);
                this.invite_required =
                    methods.is_ok_and(|methods| methods.registration_invite_required);
                this.joins = joins.map_or(Joins::None, Joins::Community);
                cx.notify();
            });
        });
        Register {
            client,
            invite: invite_input,
            username,
            password,
            confirm,
            email,
            invite_required: false,
            invited,
            joins: if invited { Joins::Reading } else { Joins::None },
            refusals: Refusals::default(),
            pending: false,
            task: None,
            _reading,
            _subscriptions,
        }
    }

    fn asks_invite(&self) -> bool {
        self.invite_required || self.invited
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let username = self.username.read(cx).value().to_string();
        let password = self.password.read(cx).value().to_string();
        let confirm = self.confirm.read(cx).value().to_string();
        let invite = self
            .asks_invite()
            .then(|| self.invite.read(cx).value().trim().to_owned())
            .filter(|code| !code.is_empty());
        let address = self
            .email
            .asked()
            .then(|| self.email.typed(cx))
            .filter(|address| !address.is_empty());
        self.refusals = Refusals::default();
        if let Some(short) = short_password(&password, self.client.known_limits()) {
            self.refusals.set(Field::Password, short);
            return cx.notify();
        }
        if password != confirm {
            self.refusals
                .set(Field::Confirm, tr::passwords_do_not_match());
            return cx.notify();
        }
        let newsletter = address
            .is_some()
            .then(|| self.email.offers_newsletter(false, cx) && self.email.newsletter);
        let account = NewAccount {
            invite_code: invite,
            email: address,
            newsletter,
        };
        let email_asked = self.email.asked();
        let client = self.client.clone();
        self.pending = true;
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let made = async {
                client.register(&username, &password, account).await?;
                client.login(&username, &password).await
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                // Signed in, the client holds the session and the signed-out screen moves on.
                if let Err(error) = made {
                    let (field, said) = place(&error, email_asked, client.base_url());
                    this.refusals.set(field, said);
                }
                cx.notify();
            });
        }));
    }
}

/// The name of the community a dual invite's account joins as it is made; `None` for no invite,
/// a plain one, or one that no longer works.
async fn dual_invite_community(client: &Client, code: Option<&str>) -> Option<String> {
    let read = client
        .call(operations::get_registration_invite(
            &code?.to_owned(),
            &GetRegistrationInviteQuery {
                include: Some(vec![RegistrationInviteInclude::Community]),
            },
            &GetRegistrationInviteHeaders::default(),
        ))
        .await
        .ok()?;
    read.data.community_invite.as_ref()?;
    read.included
        .communities
        .and_then(|communities| communities.into_iter().next())
        .map(|community| community.name)
}

impl Render for Register {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let limits = self.client.known_limits();
        let required = self.email.policy.is_some_and(|policy| policy.required);
        v_flex()
            .w_full()
            .max_w(rems(24.))
            .gap_4()
            .child(title("register-heading", tr::register_heading()))
            .children(match &self.joins {
                Joins::None => None,
                Joins::Reading => Some(
                    waiting::loading("register-joins-loading")
                        .child(waiting::skeleton().h(px(20.)).w(relative(0.75)))
                        .into_any_element(),
                ),
                Joins::Community(community) => {
                    let said = tr::qr::register_joins(community.clone());
                    Some(hint(said, cx).into_any_element())
                }
            })
            .when(self.asks_invite(), |form| {
                form.child(code_field(
                    "register-invite-error",
                    tr::invite_code_label(),
                    &self.invite,
                    Some(if self.invite_required {
                        tr::invite_code_required_hint()
                    } else {
                        tr::invite_code_hint()
                    }),
                    self.refusals.of(Field::Invite),
                    cx,
                ))
            })
            .child(field(
                "register-username-error",
                tr::username_label(),
                &self.username,
                None,
                self.refusals.of(Field::Username),
                cx,
            ))
            .when(self.email.asked(), |form| {
                form.child(self.email.field(required, cx))
            })
            .when(self.email.offers_newsletter(false, cx), |form| {
                form.child(self.email.newsletter(cx, |register| &mut register.email))
            })
            .child(field(
                "register-password-error",
                tr::password_label(),
                &self.password,
                limits.map(|limits| tr::password_hint(limits.password_min_bytes)),
                self.refusals.of(Field::Password),
                cx,
            ))
            .child(field(
                "register-confirm-error",
                tr::confirm_password_label(),
                &self.confirm,
                None,
                self.refusals.of(Field::Confirm),
                cx,
            ))
            .children(failed("register-error", self.refusals.of(Field::Form), cx))
            .child(
                Button::new("register")
                    .primary()
                    .large()
                    .label(if self.pending {
                        tr::registering()
                    } else {
                        tr::register()
                    })
                    .disabled(self.pending)
                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
            )
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .text_sm()
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(tr::have_account()),
                    )
                    .child(
                        Button::new("sign-in-instead")
                            .link()
                            .label(tr::sign_in_instead())
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(Go::SignIn {
                                    notice: None,
                                    error: None,
                                })
                            })),
                    ),
            )
    }
}

/// The account an identity provider's first sign-in offers to make: a username, prefilled with
/// the provider's when an account could take it, and a registration invite and an email address
/// only where the offer asks for them. A name someone holds leaves the offer standing for
/// another; the session the account comes with is stored, and the signed-in app takes over.
pub struct ProviderAccount {
    client: Client,
    offer: AccountOffer,
    account: PendingAccount,
    invite: Entity<InputState>,
    username: Entity<InputState>,
    email: Email,
    refusals: Refusals,
    pending: bool,
    task: Option<Task<()>>,
    _reading: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Go> for ProviderAccount {}

impl Submits for ProviderAccount {
    fn submit(&mut self, cx: &mut Context<Self>) {
        ProviderAccount::submit(self, cx)
    }

    fn refusals(&mut self) -> &mut Refusals {
        &mut self.refusals
    }
}

impl ProviderAccount {
    pub fn new(
        client: Client,
        offer: AccountOffer,
        account: PendingAccount,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let invite = cx.new(|cx| InputState::new(window, cx).spell_check(false));
        let username = cx.new(|cx| InputState::new(window, cx).spell_check(false));
        if let Some(suggested) = offer.suggested_name.clone() {
            username.update(cx, |input, cx| input.set_value(suggested, window, cx));
        }
        let email = Email::new(window, cx);
        let _subscriptions = vec![
            watch(&invite, Field::Invite, window, cx),
            watch(&username, Field::Username, window, cx),
            watch(&email.address, Field::Form, window, cx),
        ];
        username.update(cx, |username, cx| username.focus(window, cx));
        let reading = client.clone();
        let _reading = cx.spawn(async move |this, cx| {
            let profile = reading.deployment_profile().await;
            let _ = this.update(cx, |this, cx| {
                this.email.policy = profile.ok().and_then(|profile| profile.email);
                cx.notify();
            });
        });
        ProviderAccount {
            client,
            offer,
            account,
            invite,
            username,
            email,
            refusals: Refusals::default(),
            pending: false,
            task: None,
            _reading,
            _subscriptions,
        }
    }

    /// Whether an address is asked for: the provider gave none, and the offer requires one or
    /// the deployment sends mail.
    fn asks_email(&self) -> bool {
        self.offer.email.is_none() && (self.offer.email_required || self.email.asked())
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let name = self.username.read(cx).value().trim().to_owned();
        let invite = self
            .offer
            .invite_required
            .then(|| self.invite.read(cx).value().trim().to_owned())
            .filter(|code| !code.is_empty());
        let asks_email = self.asks_email();
        let address = asks_email
            .then(|| self.email.typed(cx))
            .filter(|address| !address.is_empty());
        let newsletter = self
            .email
            .offers_newsletter(self.offer.email.is_some(), cx)
            .then_some(self.email.newsletter);
        let account = NewAccount {
            invite_code: invite,
            email: address,
            newsletter,
        };
        let (client, pending) = (self.client.clone(), self.account.clone());
        self.refusals = Refusals::default();
        self.pending = true;
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let made = client
                .create_provider_account(&pending, &name, account)
                .await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                if let Err(error) = made {
                    let (field, said) = place(&error, asks_email, client.base_url());
                    this.refusals.set(field, said);
                }
                cx.notify();
            });
        }));
    }
}

impl Render for ProviderAccount {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let offer = &self.offer;
        let asks_email = self.asks_email();
        v_flex()
            .w_full()
            .max_w(rems(24.))
            .gap_4()
            .child(title(
                "provider-account-heading",
                tr::identity_providers::account_heading(),
            ))
            .child(hint(
                tr::identity_providers::account_hint(&offer.provider_name),
                cx,
            ))
            .children(offer.display_name.as_ref().map(|name| {
                div()
                    .text_sm()
                    .child(tr::identity_providers::display_name_note(name))
            }))
            .when(offer.invite_required, |form| {
                form.child(code_field(
                    "provider-account-invite-error",
                    tr::invite_code_label(),
                    &self.invite,
                    Some(tr::invite_code_required_hint()),
                    self.refusals.of(Field::Invite),
                    cx,
                ))
            })
            .child(field(
                "provider-account-username-error",
                tr::username_label(),
                &self.username,
                None,
                self.refusals.of(Field::Username),
                cx,
            ))
            .children(offer.email.as_ref().map(|email| {
                div().text_sm().child(tr::identity_providers::email_note(
                    email,
                    &offer.provider_name,
                ))
            }))
            .when(asks_email, |form| {
                form.child(self.email.field(offer.email_required, cx))
            })
            .when(
                self.email.offers_newsletter(offer.email.is_some(), cx),
                |form| form.child(self.email.newsletter(cx, |account| &mut account.email)),
            )
            .children(failed(
                "provider-account-error",
                self.refusals.of(Field::Form),
                cx,
            ))
            .child(
                Button::new("provider-account-register")
                    .primary()
                    .large()
                    .label(if self.pending {
                        tr::registering()
                    } else {
                        tr::register()
                    })
                    .disabled(self.pending)
                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
            )
            .child(
                h_flex().child(
                    Button::new("provider-account-another-way")
                        .link()
                        .label(tr::identity_providers::sign_in_another_way())
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(Go::SignIn {
                                notice: None,
                                error: None,
                            })
                        })),
                ),
            )
    }
}
