//! The deployment's OpenID Connect identity providers (`IdentityProviders.tsx`), for holders of
//! Manage identity providers: the providers with how many accounts are linked to each, adding,
//! changing, and removing them, and the two addresses to register at each. Adding one waits
//! while the deployment reads the provider's discovery document, and says what went wrong when it
//! cannot. A provider's issuer and client id are fixed once it is added, so an edit shows them
//! without letting them change. The client secret is write-only: an edit may replace it, never
//! show it.

use super::parts::{choice_checkbox, code_field, field, read_failed, section, subheading};
use crate::failure::failure_text;
use crate::fonts::CodeFont;
use crate::layout::BesideLarge as _;
use crate::manage::{Send, failed, field_label, open_confirm_then};
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::{IdentityProvider, IdentityProviderList};
use aspen_client_core::deployment_admin::{LINKED_COUNTED, ProviderDraft};
use aspen_client_core::i18n::{figures, tr};
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use futures::FutureExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;
use std::time::Duration;

const ID: &str = "admin-identity-providers";

/// How long a copy button says it copied.
const COPIED: Duration = Duration::from_millis(1500);

/// A choice a provider's form offers.
#[derive(Clone, Copy)]
enum Choice {
    Enabled,
    SkipInvite,
    EnforcesTwoFactor,
    TrustEmail,
}

impl Choice {
    const ALL: [Choice; 4] = [
        Choice::Enabled,
        Choice::SkipInvite,
        Choice::EnforcesTwoFactor,
        Choice::TrustEmail,
    ];

    fn key(self) -> &'static str {
        match self {
            Choice::Enabled => "enabled",
            Choice::SkipInvite => "skip-invite",
            Choice::EnforcesTwoFactor => "enforces-two-factor",
            Choice::TrustEmail => "trust-email",
        }
    }

    fn label(self) -> (String, String) {
        use tr::identity_providers::admin as a;
        match self {
            Choice::Enabled => (a::enabled(), a::enabled_hint()),
            Choice::SkipInvite => (a::skip_invite(), a::skip_invite_hint()),
            Choice::EnforcesTwoFactor => (a::enforces_two_factor(), a::enforces_two_factor_hint()),
            Choice::TrustEmail => (a::trust_email(), a::trust_email_hint()),
        }
    }

    fn of(self, draft: &mut ProviderDraft) -> &mut bool {
        match self {
            Choice::Enabled => &mut draft.enabled,
            Choice::SkipInvite => &mut draft.skip_invite,
            Choice::EnforcesTwoFactor => &mut draft.enforces_two_factor,
            Choice::TrustEmail => &mut draft.trust_email,
        }
    }
}

/// A provider's fields (`ProviderForm`). Adding one takes its secret; editing one offers to
/// replace the secret, which is otherwise kept as it is.
struct Form {
    /// The provider it edits; `None` while it adds one.
    editing: Option<IdentityProvider>,
    name: Entity<InputState>,
    issuer: Entity<InputState>,
    client_id: Entity<InputState>,
    secret: Entity<InputState>,
    /// The choices as chosen; its texts are unused, the fields holding those.
    choices: ProviderDraft,
    replace_secret: bool,
    pending: bool,
    error: Option<String>,
    _fields: Vec<Subscription>,
}

impl Form {
    fn new(
        editing: Option<IdentityProvider>,
        window: &mut Window,
        cx: &mut Context<IdentityProviders>,
    ) -> Form {
        let draft = editing
            .as_ref()
            .map_or_else(ProviderDraft::new_provider, ProviderDraft::of);
        let fixed = editing.is_some();
        let mut fields = Vec::new();
        let mut input = |value: &str,
                         disabled: bool,
                         masked: bool,
                         checked: bool,
                         window: &mut Window,
                         cx: &mut Context<_>| {
            let value = value.to_owned();
            let input = cx.new(|cx| {
                let mut input = InputState::new(window, cx)
                    .masked(masked)
                    .spell_check(checked);
                input.set_value(value, window, cx);
                input.set_disabled(disabled, cx);
                input
            });
            fields.push(cx.subscribe_in(
                &input,
                window,
                |_: &mut IdentityProviders, _, event, _, cx| {
                    if let InputEvent::Change = event {
                        cx.notify();
                    }
                },
            ));
            input
        };
        let name = input(&draft.name, false, false, true, window, cx);
        let issuer = input(&draft.issuer, fixed, false, false, window, cx);
        let client_id = input(&draft.client_id, fixed, false, false, window, cx);
        let secret = input("", false, true, false, window, cx);
        Form {
            editing,
            name,
            issuer,
            client_id,
            secret,
            choices: draft,
            replace_secret: !fixed,
            pending: false,
            error: None,
            _fields: fields,
        }
    }

    fn id(&self) -> String {
        match &self.editing {
            Some(provider) => format!("idp-edit-{}", provider.id.0),
            None => "idp-add".to_owned(),
        }
    }

    fn draft(&self, cx: &App) -> ProviderDraft {
        ProviderDraft {
            name: self.name.read(cx).value().to_string(),
            issuer: self.issuer.read(cx).value().to_string(),
            client_id: self.client_id.read(cx).value().to_string(),
            client_secret: self.secret.read(cx).value().to_string(),
            ..self.choices.clone()
        }
    }

    /// Whether every field the form requires holds something.
    fn filled(&self, cx: &App) -> bool {
        let draft = self.draft(cx);
        !draft.name.trim().is_empty()
            && !draft.issuer.trim().is_empty()
            && !draft.client_id.trim().is_empty()
            && (!self.replace_secret || !draft.client_secret.is_empty())
    }
}

pub struct IdentityProviders {
    sync: Sync,
    io: Io,
    list: Option<IdentityProviderList>,
    read_error: Option<String>,
    /// The form adding a provider, under the list.
    adding: Form,
    /// The form changing one, in its row's place.
    editing: Option<Form>,
    /// What was copied a moment ago, which its button says.
    copied: Option<(String, Task<()>)>,
    _reading: Option<Task<()>>,
}

impl IdentityProviders {
    pub fn new(sync: Sync, io: Io, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let adding = Form::new(None, window, cx);
        let mut view = IdentityProviders {
            sync,
            io,
            list: None,
            read_error: None,
            adding,
            editing: None,
            copied: None,
            _reading: None,
        };
        view.reload(cx);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        self._reading = Some(cx.spawn(async move |view, cx| {
            let read = sync.identity_providers().await;
            let _ = view.update(cx, |view, cx| {
                match read {
                    Ok(list) => {
                        view.list = Some(list);
                        view.read_error = None;
                    }
                    Err(error) => {
                        view.read_error = Some(failure_text(&error, view.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn form(&mut self, editing: bool) -> Option<&mut Form> {
        if editing {
            self.editing.as_mut()
        } else {
            Some(&mut self.adding)
        }
    }

    fn submit(&mut self, editing: bool, window: &mut Window, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        let Some(form) = self.form(editing) else {
            return;
        };
        if form.pending || !form.filled(cx) {
            return;
        }
        let draft = form.draft(cx);
        let work = match &form.editing {
            Some(provider) => {
                let patch = draft.patch(provider, form.replace_secret);
                let id = provider.id;
                async move {
                    if let Some(patch) = patch {
                        sync.update_identity_provider(id, &patch).await?;
                    }
                    Ok(())
                }
                .boxed_local()
            }
            None => {
                let request = draft.create_request();
                async move { sync.add_identity_provider(&request).await.map(|_| ()) }.boxed_local()
            }
        };
        form.pending = true;
        form.error = None;
        cx.spawn_in(window, async move |view, cx| {
            let done = work.await;
            let _ = view.update_in(cx, |view, window, cx| {
                let base = view.sync.client().base_url().to_owned();
                match done {
                    Ok(()) => {
                        if editing {
                            view.editing = None;
                        } else {
                            view.adding = Form::new(None, window, cx);
                        }
                        view.reload(cx);
                    }
                    Err(error) => {
                        if let Some(form) = view.form(editing) {
                            form.pending = false;
                            form.error = Some(failure_text(&error, &base));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remove(&self, provider: &IdentityProvider, window: &mut Window, cx: &mut Context<Self>) {
        use tr::identity_providers::admin as a;
        let id = provider.id;
        let work: Send<()> = Rc::new(move |sync, ()| {
            async move { sync.remove_identity_provider(id).await }.boxed_local()
        });
        let explanation = if provider.linked_accounts > LINKED_COUNTED {
            a::remove_linked_many(LINKED_COUNTED)
        } else {
            a::remove_linked(provider.linked_accounts)
        };
        let view = cx.entity().downgrade();
        open_confirm_then(
            &self.sync,
            a::remove_heading(&provider.name).into(),
            explanation.into(),
            a::remove().into(),
            None,
            work,
            Rc::new(move |_, cx| {
                let _ = view.update(cx, |view, cx| view.reload(cx));
            }),
            window,
            cx,
        );
    }

    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        let reset = cx.spawn(async move |view, cx| {
            cx.background_executor().timer(COPIED).await;
            let _ = view.update(cx, |view, cx| {
                view.copied = None;
                cx.notify();
            });
        });
        self.copied = Some((text, reset));
        cx.notify();
    }

    fn draw_form(&self, form: &Form, cx: &mut Context<Self>) -> AnyElement {
        use tr::identity_providers::admin as a;
        let editing = form.editing.is_some();
        let id = form.id();
        let tokens = cx.tokens();
        let fixed_hint = |hint: Option<String>| if editing { Some(a::fixed_hint()) } else { hint };
        let secret = if form.replace_secret {
            div()
                .flex_1()
                .min_w(px(240.))
                .child(code_field(
                    SharedString::from(format!("{id}-secret")),
                    if editing {
                        a::new_secret()
                    } else {
                        a::client_secret()
                    },
                    Some(a::client_secret_hint()),
                    &form.secret,
                    cx,
                ))
                .into_any_element()
        } else {
            v_flex()
                .flex_1()
                .min_w(px(240.))
                .items_start()
                .gap_1()
                .child(field_label(a::client_secret()))
                .child(
                    Button::new(SharedString::from(format!("{id}-replace-secret")))
                        .outline()
                        .label(a::replace_secret())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(form) = view.form(editing) {
                                form.replace_secret = true;
                            }
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(tokens.ink_muted)
                        .child(a::client_secret_hint()),
                )
                .into_any_element()
        };
        // `make` is `field`, or `code_field` for what is copied from the provider's own settings,
        // in the code font, as the TypeScript client's fields are (`font-mono`).
        let text_field = |make: fn(_, _, _, _, &App) -> AnyElement,
                          key: &str,
                          label: String,
                          hint: Option<String>,
                          input| {
            div().flex_1().min_w(px(240.)).child(make(
                SharedString::from(format!("{id}-{key}")),
                label,
                hint,
                input,
                cx,
            ))
        };
        let choices: Vec<AnyElement> = Choice::ALL
            .iter()
            .map(|choice| {
                let choice = *choice;
                let (label, hint) = choice.label();
                let mut chosen = form.choices.clone();
                let view = cx.entity().downgrade();
                div()
                    .flex_1()
                    .min_w(px(240.))
                    .child(choice_checkbox(
                        SharedString::from(format!("{id}-{}", choice.key())),
                        label,
                        Some(hint),
                        *choice.of(&mut chosen),
                        false,
                        move |on, _, cx| {
                            let _ = view.update(cx, |view, cx| {
                                if let Some(form) = view.form(editing) {
                                    *choice.of(&mut form.choices) = on;
                                }
                                cx.notify();
                            });
                        },
                        cx,
                    ))
                    .into_any_element()
            })
            .collect();
        let label = match &form.editing {
            Some(provider) => a::edit_label(&provider.name),
            None => a::add_heading(),
        };
        v_flex()
            .id(SharedString::from(format!("{id}-form")))
            .role(Role::Form)
            .aria_label(label)
            .gap_3()
            .when(editing, |form| form.p_3())
            .child(
                h_flex()
                    .flex_wrap()
                    .items_start()
                    .gap_3()
                    .child(text_field(
                        field,
                        "name",
                        a::name(),
                        Some(a::name_hint()),
                        &form.name,
                    ))
                    .child(text_field(
                        code_field,
                        "issuer",
                        a::issuer(),
                        fixed_hint(Some(a::issuer_hint())),
                        &form.issuer,
                    ))
                    .child(text_field(
                        code_field,
                        "client-id",
                        a::client_id(),
                        fixed_hint(None),
                        &form.client_id,
                    ))
                    .child(secret),
            )
            .children((editing && form.replace_secret).then(|| {
                h_flex().child(
                    Button::new(SharedString::from(format!("{id}-keep-secret")))
                        .outline()
                        .label(a::keep_secret())
                        .on_click(cx.listener(|view, _, window, cx| {
                            if let Some(form) = &mut view.editing {
                                form.replace_secret = false;
                                form.secret
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                            }
                            cx.notify();
                        })),
                )
            }))
            .child(h_flex().flex_wrap().items_start().gap_3().children(choices))
            .children(failed(
                SharedString::from(format!("{id}-failed")),
                form.error.clone(),
                cx,
            ))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .children(editing.then(|| {
                        Button::new(SharedString::from(format!("{id}-cancel")))
                            .outline()
                            .beside_large()
                            .label(tr::cancel())
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.editing = None;
                                cx.notify();
                            }))
                    }))
                    .child(
                        Button::new(SharedString::from(format!("{id}-submit")))
                            .primary()
                            .large()
                            .label(match (form.pending, editing) {
                                (true, true) => a::saving(),
                                (true, false) => a::adding(),
                                (false, true) => a::save(),
                                (false, false) => a::add(),
                            })
                            .disabled(form.pending || !form.filled(cx))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.submit(editing, window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    fn row(&self, provider: &IdentityProvider, cx: &mut Context<Self>) -> AnyElement {
        use tr::identity_providers::admin as a;
        if let Some(form) = &self.editing
            && form
                .editing
                .as_ref()
                .is_some_and(|editing| editing.id == provider.id)
        {
            return self.draw_form(form, cx);
        }
        let tokens = cx.tokens();
        let id = provider.id;
        let linked = if provider.linked_accounts > LINKED_COUNTED {
            a::linked_accounts_many(LINKED_COUNTED)
        } else {
            a::linked_accounts(provider.linked_accounts)
        };
        let added = a::added_on(figures::day(
            self.io.local_time(provider.created_at.timestamp_millis()),
        ));
        let (edit, remove) = (provider.clone(), provider.clone());
        h_flex()
            .id(SharedString::from(format!("idp-{}", id.0)))
            .test_support()
            .role(Role::ListItem)
            .aria_label(provider.name.clone())
            .flex_wrap()
            .items_center()
            .gap_3()
            .p_3()
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(provider.name.clone()),
                            )
                            .children((!provider.enabled).then(|| {
                                div()
                                    .px_1p5()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(tokens.line)
                                    .text_xs()
                                    .text_color(tokens.ink_muted)
                                    .child(a::off())
                            })),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(tokens.ink_muted)
                            .child(provider.issuer.clone()),
                    )
                    .child(
                        crate::spoken::said(
                            SharedString::from(format!("idp-{}-linked", id.0)),
                            format!("{linked} · {added}"),
                        )
                        .text_xs()
                        .text_color(tokens.ink_muted)
                        .test_support(),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new(SharedString::from(format!("idp-{}-edit", id.0)))
                            .outline()
                            .label(a::edit())
                            .accessibility_label(a::edit_label(&provider.name))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.editing = Some(Form::new(Some(edit.clone()), window, cx));
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("idp-{}-remove", id.0)))
                            .outline()
                            .label(a::remove())
                            .accessibility_label(a::remove_label(&provider.name))
                            .danger()
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.remove(&remove, window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    /// An address to register at a provider, with a button that copies it.
    fn address(
        &self,
        key: &str,
        label: String,
        hint: String,
        value: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use tr::identity_providers::admin as a;
        let tokens = cx.tokens();
        let copied = self.copied.as_ref().is_some_and(|(held, _)| *held == value);
        let copy = value.clone();
        v_flex()
            .gap_1()
            .child(field_label(label.clone()))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id(SharedString::from(format!("idp-{key}")))
                            .test_support()
                            .role(Role::Label)
                            .aria_label(value.clone())
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(tokens.surface)
                            .code_font(cx)
                            .text_sm()
                            .child(value),
                    )
                    .child(
                        Button::new(SharedString::from(format!("idp-{key}-copy")))
                            .outline()
                            .label(if copied { a::copied() } else { a::copy() })
                            .accessibility_label(a::copy_label(&label))
                            .on_click(
                                cx.listener(move |view, _, _, cx| view.copy(copy.clone(), cx)),
                            ),
                    ),
            )
            .child(div().text_xs().text_color(tokens.ink_muted).child(hint))
            .into_any_element()
    }
}

impl Render for IdentityProviders {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use tr::identity_providers::admin as a;
        let mut providers = section(ID, a::title(), Some(a::hint()), cx);
        if let Some(error) = self.read_error.clone() {
            let view = cx.entity().downgrade();
            providers = providers.child(read_failed(
                ID,
                error,
                move |_, cx| {
                    let _ = view.update(cx, |view, cx| view.reload(cx));
                },
                cx,
            ));
        }
        let Some(list) = self.list.clone() else {
            if self.read_error.is_none() {
                providers = providers.child(
                    waiting::loading(SharedString::from(format!("{ID}-loading")))
                        .gap_4()
                        .child(waiting::skeleton().h(px(56.)).w_full())
                        .child(waiting::skeleton().h(px(56.)).w_full()),
                );
            }
            return v_flex().gap_4().child(providers);
        };
        let tokens = cx.tokens();
        providers = if list.providers.is_empty() {
            providers.child(super::parts::note(format!("{ID}-none"), a::none(), cx))
        } else {
            let rows: Vec<AnyElement> = list
                .providers
                .iter()
                .map(|provider| self.row(provider, cx))
                .collect();
            providers.child(
                v_flex()
                    .id(SharedString::from(format!("{ID}-list")))
                    .role(Role::List)
                    .aria_label(a::title())
                    .rounded_md()
                    .border_1()
                    .border_color(tokens.line)
                    .children(rows),
            )
        };
        providers = if list.providers.len() as i64 >= list.max_providers {
            providers.child(super::parts::note(
                format!("{ID}-at-most"),
                a::at_most(list.max_providers),
                cx,
            ))
        } else {
            providers
                .child(subheading(
                    &format!("{ID}-add-heading"),
                    a::add_heading(),
                    cx,
                ))
                .child(self.draw_form(&self.adding, cx))
        };
        let addresses = section(
            "admin-identity-provider-addresses",
            a::register_title(),
            Some(a::register_hint()),
            cx,
        )
        .child(self.address(
            "redirect-uri",
            a::redirect_uri(),
            a::redirect_uri_hint(),
            list.redirect_uri.clone(),
            cx,
        ))
        .child(self.address(
            "logout-uri",
            a::logout_uri(),
            a::logout_uri_hint(),
            list.back_channel_logout_uri.clone(),
            cx,
        ));
        v_flex().gap_4().child(providers).child(addresses)
    }
}
