//! The deployment's own settings (`DeploymentProfile.tsx`, `DeploymentDocuments.tsx`,
//! `DeploymentSettings.tsx`), for holders of Manage deployment settings: how it presents itself
//! (the display name and icon its sign-in screen welcomes people with, which also name its system
//! account and what authenticators call it), its Privacy Policy and Terms of Use, and its
//! policies. Each section starts its fields from the deployment's answer of the moment, and from
//! what a save answers after it; a change reaches every server at once.

use super::parts::{field, read_failed, section, subheading, typed, typed_count};
use crate::edit_profile::{crop, pick_picture, within};
use crate::failure::failure_text;
use crate::fonts::CodeFont as _;
use crate::manage::failed;
use crate::manage::field_label;
use crate::media::{Fit, Media, Seen};
use crate::pages::{self, Page};
use crate::saved::LOOPBACK_PLAIN_TEXT;
use crate::settings_search::{Setting, anchor};
use crate::spoken;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::{
    DeploymentProfile, DeploymentProfileUpdateRequest, DeploymentSettings,
    DeploymentSettingsUpdateRequest, DocumentKind, Icon,
};
use aspen_client_core::admin::MAX_COUNT;
use aspen_client_core::i18n::tr;
use aspen_client_core::signed_out::media_url;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::IconId;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// The narrowest a count's field is, three to a row where there is room (`sm:grid-cols-3`).
const FIELD_MIN: f32 = 220.;

/// How large the deployment's icon is shown.
const ICON_SIDE: f32 = 96.;

/// The tab: the three sections, one under another.
pub struct Settings {
    profile: Entity<Profile>,
    documents: Entity<Documents>,
    policies: Entity<Policies>,
}

impl Settings {
    pub fn new(sync: Sync, io: Io, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Settings {
            profile: cx.new(|cx| Profile::new(sync.clone(), io, window, cx)),
            documents: cx.new(|cx| Documents::new(sync.clone(), window, cx)),
            policies: cx.new(|cx| Policies::new(sync, window, cx)),
        }
    }
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_4()
            .child(anchor(Setting::AdminProfile, self.profile.clone(), cx))
            .child(anchor(Setting::AdminDocuments, self.documents.clone(), cx))
            .child(anchor(Setting::AdminPolicies, self.policies.clone(), cx))
    }
}

/// A line saying a save went through, which a screen reader announces (`role="status"`).
fn saved_status(id: &str, text: String, cx: &App) -> AnyElement {
    div()
        .id(SharedString::from(id.to_owned()))
        .test_support()
        .role(Role::Status)
        .aria_label(text.clone())
        .text_sm()
        .text_color(cx.tokens().ink_muted)
        .child(text)
        .into_any_element()
}

/// Cuts what `input` holds to `max` characters, as a field's `maxLength` would.
fn hold_to(input: &Entity<InputState>, max: Option<u32>, window: &mut Window, cx: &mut App) {
    if let Some(cut) = within(&input.read(cx).value(), max) {
        input.update(cx, |input, cx| input.set_value(cut, window, cx));
    }
}

/// How the deployment presents itself: its icon, and its display name, which an empty field
/// saves as none.
pub struct Profile {
    sync: Sync,
    io: Io,
    profile: Option<DeploymentProfile>,
    read_error: Option<String>,
    name: Entity<InputState>,
    saving: bool,
    /// Whether the name was saved and has not been typed over since.
    done: bool,
    error: Option<String>,
    /// Whether a picture is being uploaded or named as the icon.
    picturing: bool,
    icon_error: Option<String>,
    _reading: Option<Task<()>>,
    _name: Subscription,
}

impl Profile {
    fn new(sync: Sync, io: Io, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let max = sync
            .client()
            .known_limits()
            .map(|limits| limits.deployment_display_name_chars);
        let watch = cx.subscribe_in(&name, window, move |profile, input, event, window, cx| {
            if let InputEvent::Change = event {
                hold_to(input, max, window, cx);
                profile.done = false;
                cx.notify();
            }
        });
        let mut profile = Profile {
            sync,
            io,
            profile: None,
            read_error: None,
            name,
            saving: false,
            done: false,
            error: None,
            picturing: false,
            icon_error: None,
            _reading: None,
            _name: watch,
        };
        profile.reload(window, cx);
        profile
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        self._reading = Some(cx.spawn_in(window, async move |view, cx| {
            let read = sync.client().deployment_profile().await;
            let _ = view.update_in(cx, |view, window, cx| {
                match read {
                    Ok(profile) => view.landed(profile, window, cx),
                    Err(error) => {
                        view.read_error = Some(failure_text(&error, view.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Starts the name's field from what the deployment has.
    fn landed(&mut self, profile: DeploymentProfile, window: &mut Window, cx: &mut Context<Self>) {
        let name = profile.display_name.clone().unwrap_or_default();
        self.name
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.profile = Some(profile);
        self.read_error = None;
    }

    /// The name as the deployment has it, empty for none.
    fn saved_name(&self) -> &str {
        self.profile
            .as_ref()
            .and_then(|profile| profile.display_name.as_deref())
            .unwrap_or("")
    }

    /// The change to the name that saving would send: `Some(None)` clears it. `None` while the
    /// field holds what the deployment has, or a name it would refuse.
    fn name_change(&self, cx: &App) -> Option<DeploymentProfileUpdateRequest> {
        let typed = typed(&self.name, cx);
        if typed == self.saved_name() {
            return None;
        }
        let display_name = if typed.is_empty() {
            None
        } else {
            Some(typed.parse().ok()?)
        };
        Some(DeploymentProfileUpdateRequest {
            display_name: Some(display_name),
            ..Default::default()
        })
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        let Some(patch) = self.name_change(cx) else {
            return;
        };
        self.saving = true;
        self.done = false;
        self.error = None;
        self.update(
            patch,
            |view, saved| {
                view.saving = false;
                match saved {
                    Ok(()) => view.done = true,
                    Err(error) => view.error = Some(error),
                }
            },
            cx,
        );
    }

    /// Sends `patch`, keeps the profile it answers, and tells `then` how it went.
    fn update(
        &mut self,
        patch: DeploymentProfileUpdateRequest,
        then: impl FnOnce(&mut Profile, Result<(), String>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let sync = self.sync.clone();
        cx.spawn(async move |view, cx| {
            let answer = sync.update_deployment_profile(&patch).await;
            let _ = view.update(cx, |view, cx| {
                let told = match answer {
                    Ok(profile) => {
                        view.profile = Some(profile);
                        Ok(())
                    }
                    Err(error) => Err(failure_text(&error, view.sync.client().base_url())),
                };
                then(view, told);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Asks for a picture, then for the part of it to use, uploads that, and names it as the
    /// icon (`IconPicker`).
    fn choose_icon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = pick_picture(&self.io, window, cx);
        let view = cx.entity().downgrade();
        let sync = self.sync.clone();
        self.icon_error = None;
        cx.spawn_in(window, async move |_, cx| {
            let Some(bytes) = chosen.await else {
                return;
            };
            let _ = cx.update(|window, cx| {
                crop::open(
                    &sync,
                    bytes,
                    Rc::new(move |cropped, _, cx| {
                        let _ = view.update(cx, |view: &mut Profile, cx| view.cropped(cropped, cx));
                    }),
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    fn cropped(&mut self, cropped: crop::Cropped, cx: &mut Context<Self>) {
        match cropped {
            crop::Cropped::Uploading => {
                self.picturing = true;
                self.icon_error = None;
            }
            crop::Cropped::Icon(icon) => self.set_icon(Some(icon), cx),
            crop::Cropped::Failed(error) => {
                self.picturing = false;
                self.icon_error = Some(error);
            }
        }
        cx.notify();
    }

    /// Names `icon` as the deployment's, or none.
    fn set_icon(&mut self, icon: Option<IconId>, cx: &mut Context<Self>) {
        self.picturing = true;
        self.icon_error = None;
        let patch = DeploymentProfileUpdateRequest {
            icon: Some(icon),
            ..Default::default()
        };
        self.update(
            patch,
            |view, saved| {
                view.picturing = false;
                view.icon_error = saved.err();
            },
            cx,
        );
    }

    fn icon_picture(icon: &Icon, cx: &App) -> Option<AnyElement> {
        let side = px(ICON_SIDE);
        let address = media_url(&icon.download_url, LOOPBACK_PLAIN_TEXT)?;
        match Media::global(cx).picture(&address, Fit::square(side), cx) {
            Seen::Reading => Some(
                waiting::skeleton()
                    .size(side)
                    .rounded_full()
                    .into_any_element(),
            ),
            Seen::Ready(image) => Some(
                img(image)
                    .size(side)
                    .flex_none()
                    .rounded_full()
                    .object_fit(ObjectFit::Cover)
                    .into_any_element(),
            ),
            Seen::Failed => None,
        }
    }
}

impl Render for Profile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut shown = section(
            "deployment-profile",
            tr::admin::profile_title(),
            Some(tr::admin::profile_hint()),
            cx,
        );
        if let Some(error) = self.read_error.clone() {
            let view = cx.entity().downgrade();
            shown = shown.child(read_failed(
                "deployment-profile",
                error,
                move |window, cx| {
                    let _ = view.update(cx, |view, cx| view.reload(window, cx));
                },
                cx,
            ));
        }
        let Some(profile) = &self.profile else {
            return shown;
        };
        let icon = profile.icon.as_ref();
        let limits = self.sync.client().known_limits();
        let icon_part = v_flex()
            .gap_2()
            .child(subheading(
                "deployment-icon-heading",
                tr::admin::deployment_icon(),
                cx,
            ))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.tokens().ink_muted)
                    .child(tr::admin::deployment_icon_hint()),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .children(icon.and_then(|icon| Self::icon_picture(icon, cx)))
                    .child(
                        Button::new("deployment-icon-choose")
                            .outline()
                            .label(if icon.is_none() {
                                tr::admin::add_deployment_icon()
                            } else {
                                tr::admin::change_deployment_icon()
                            })
                            .disabled(self.picturing)
                            .on_click(
                                cx.listener(|view, _, window, cx| view.choose_icon(window, cx)),
                            ),
                    )
                    .children(icon.is_some().then(|| {
                        Button::new("deployment-icon-remove")
                            .outline()
                            .label(tr::admin::remove_deployment_icon())
                            .disabled(self.picturing)
                            .on_click(cx.listener(|view, _, _, cx| view.set_icon(None, cx)))
                    })),
            )
            .children(failed(
                "deployment-icon-failed",
                self.icon_error.clone(),
                cx,
            ));
        let name_part = v_flex()
            .id("deployment-name-form")
            .gap_3()
            .child(anchor(
                Setting::AdminProfileDisplayName,
                field(
                    "deployment-name",
                    tr::admin::display_name(),
                    limits.map(|limits| {
                        tr::admin::display_name_hint(limits.deployment_display_name_chars)
                    }),
                    &self.name,
                    cx,
                ),
                cx,
            ))
            .children(failed("deployment-name-failed", self.error.clone(), cx))
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new("deployment-name-save")
                            .primary()
                            .large()
                            .label(if self.saving {
                                tr::admin::saving_display_name()
                            } else {
                                tr::admin::save_display_name()
                            })
                            .disabled(self.saving || self.name_change(cx).is_none())
                            .on_click(cx.listener(|view, _, _, cx| view.save_name(cx))),
                    )
                    .children(self.done.then(|| {
                        saved_status("deployment-name-saved", tr::admin::display_name_saved(), cx)
                    })),
            );
        shown
            .child(anchor(Setting::AdminProfileIcon, icon_part, cx))
            .child(name_part)
    }
}

/// One document's editor (`DocumentEditor`), starting from what the deployment has published.
struct Editor {
    kind: DocumentKind,
    /// The document as published, `None` for none; `None` outside while it is read.
    saved: Option<Option<String>>,
    read_error: Option<String>,
    body: Entity<TextareaState>,
    busy: bool,
    /// What the last publish or withdrawal did, until the body is typed over.
    status: Option<String>,
    error: Option<String>,
    _reading: Option<Task<()>>,
    _body: Subscription,
}

impl Editor {
    fn id(&self) -> &'static str {
        match self.kind {
            DocumentKind::PrivacyPolicy => "document-privacy",
            DocumentKind::TermsOfUse => "document-terms",
            DocumentKind::Unrecognized => "document-other",
        }
    }

    /// Whether publishing would change anything: the body is not blank and differs from what is
    /// published.
    fn publishable(&self, cx: &App) -> bool {
        let body = self.body.read(cx).value();
        let published = self.saved.as_ref().and_then(|saved| saved.as_deref());
        !body.trim().is_empty() && published != Some(body.as_ref())
    }
}

/// The deployment's Privacy Policy and Terms of Use: each written in Markdown, published for
/// anyone to read, which the sign-in screen links to, or withdrawn. Aspen gives no default for
/// either.
pub struct Documents {
    sync: Sync,
    editors: Vec<Editor>,
}

impl Documents {
    fn new(sync: Sync, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let max = sync
            .client()
            .known_limits()
            .map(|limits| limits.deployment_document_chars);
        let editors = [DocumentKind::PrivacyPolicy, DocumentKind::TermsOfUse]
            .into_iter()
            .enumerate()
            .map(|(at, kind)| {
                let body = cx.new(|cx| TextareaState::new(window, cx).auto_grow(10, 24));
                let watch =
                    cx.subscribe_in(&body, window, move |view, input, event, window, cx| {
                        if let InputEvent::Change = event {
                            if let Some(max) = max
                                && let Some(cut) = within(&input.read(cx).value(), Some(max))
                            {
                                input.update(cx, |input, cx| input.set_value(cut, window, cx));
                            }
                            view.editors[at].status = None;
                            cx.notify();
                        }
                    });
                Editor {
                    kind,
                    saved: None,
                    read_error: None,
                    body,
                    busy: false,
                    status: None,
                    error: None,
                    _reading: None,
                    _body: watch,
                }
            })
            .collect();
        let mut documents = Documents { sync, editors };
        for at in 0..documents.editors.len() {
            documents.reload(at, window, cx);
        }
        documents
    }

    fn reload(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        let kind = self.editors[at].kind;
        self.editors[at]._reading = Some(cx.spawn_in(window, async move |view, cx| {
            let read = sync.deployment_document(kind).await;
            let _ = view.update_in(cx, |view, window, cx| {
                let base = view.sync.client().base_url().to_owned();
                let editor = &mut view.editors[at];
                match read {
                    Ok(document) => {
                        let body = document.body.clone().unwrap_or_default();
                        editor
                            .body
                            .update(cx, |input, cx| input.set_value(body, window, cx));
                        editor.saved = Some(document.body);
                        editor.read_error = None;
                    }
                    Err(error) => editor.read_error = Some(failure_text(&error, &base)),
                }
                cx.notify();
            });
        }));
    }

    fn publish(&mut self, at: usize, cx: &mut Context<Self>) {
        let editor = &mut self.editors[at];
        if !editor.publishable(cx) {
            return;
        }
        let body = editor.body.read(cx).value().to_string();
        let (sync, kind) = (self.sync.clone(), editor.kind);
        self.run(
            at,
            async move { sync.publish_document(kind, body).await.map(|doc| doc.body) },
            tr::admin::document_published(),
            cx,
        );
    }

    fn withdraw(&mut self, at: usize, cx: &mut Context<Self>) {
        let (sync, kind) = (self.sync.clone(), self.editors[at].kind);
        self.run(
            at,
            async move { sync.withdraw_document(kind).await.map(|()| None) },
            tr::admin::document_withdrawn(),
            cx,
        );
    }

    /// Does `work`, which answers what is then published, and says `done` once it has.
    fn run(
        &mut self,
        at: usize,
        work: impl std::future::Future<Output = Result<Option<String>, aspen_client_core::net::Error>>
        + 'static,
        done: String,
        cx: &mut Context<Self>,
    ) {
        let editor = &mut self.editors[at];
        editor.busy = true;
        editor.status = None;
        editor.error = None;
        cx.spawn(async move |view, cx| {
            let answer = work.await;
            let _ = view.update(cx, |view, cx| {
                let base = view.sync.client().base_url().to_owned();
                let editor = &mut view.editors[at];
                editor.busy = false;
                match answer {
                    Ok(published) => {
                        editor.saved = Some(published);
                        editor.status = Some(done);
                    }
                    Err(error) => editor.error = Some(failure_text(&error, &base)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for Documents {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let editors: Vec<AnyElement> =
            self.editors
                .iter()
                .enumerate()
                .filter_map(|(at, editor)| {
                    let id = editor.id();
                    if let Some(error) = editor.read_error.clone() {
                        let view = view.clone();
                        return Some(read_failed(
                            id,
                            error,
                            move |window, cx| {
                                let _ = view.update(cx, |view, cx| view.reload(at, window, cx));
                            },
                            cx,
                        ));
                    }
                    let saved = editor.saved.as_ref()?;
                    let title = crate::documents::title(&editor.kind);
                    let kind = editor.kind;
                    let client = self.sync.client().clone();
                    Some(
                        v_flex()
                            .id(SharedString::from(format!("{id}-form")))
                            .gap_2()
                            .child(field_label(title.clone()))
                            // Markdown, in the code font a size down, as the TypeScript
                            // client's is (`font-mono text-sm`).
                            .child(
                                Textarea::new(&editor.body)
                                    .code_font(cx)
                                    .text_sm()
                                    .aria_label(title),
                            )
                            .child(div().text_xs().text_color(cx.tokens().ink_muted).child(
                                if saved.is_none() {
                                    tr::admin::document_unpublished()
                                } else {
                                    tr::admin::document_markdown_hint()
                                },
                            ))
                            .children(failed(
                                SharedString::from(format!("{id}-failed")),
                                editor.error.clone(),
                                cx,
                            ))
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        Button::new(SharedString::from(format!("{id}-publish")))
                                            .primary()
                                            .large()
                                            .label(tr::admin::publish_document())
                                            .disabled(editor.busy || !editor.publishable(cx))
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.publish(at, cx)
                                            })),
                                    )
                                    .children(saved.is_some().then(|| {
                                        Button::new(SharedString::from(format!("{id}-withdraw")))
                                            .outline()
                                            .label(tr::admin::withdraw_document())
                                            .disabled(editor.busy)
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.withdraw(at, cx)
                                            }))
                                    }))
                                    .child(
                                        Button::new(SharedString::from(format!("{id}-view")))
                                            .link()
                                            .small()
                                            .label(tr::admin::view_document())
                                            .on_click(move |_, window, cx| {
                                                pages::open(
                                                    Page::Document {
                                                        kind,
                                                        client: client.clone(),
                                                    },
                                                    window,
                                                    cx,
                                                )
                                            }),
                                    )
                                    .children(editor.status.clone().map(|status| {
                                        saved_status(&format!("{id}-status"), status, cx)
                                    })),
                            )
                            .into_any_element(),
                    )
                })
                .collect();
        section(
            "deployment-documents",
            tr::admin::documents_title(),
            Some(tr::admin::documents_hint()),
            cx,
        )
        .children(editors)
    }
}

/// A policy that is on or off.
#[derive(Clone, Copy, PartialEq, Eq, strum::VariantArray)]
enum Toggle {
    RegistrationInviteRequired,
    RequireTwoFactor,
    BotsEnabled,
    FileTransfers,
    EmailRequired,
    EmailVerificationRequired,
    NewsletterEnabled,
}

impl Toggle {
    /// Those that need the server to send mail, under Email.
    const EMAIL: [Toggle; 3] = [
        Toggle::EmailRequired,
        Toggle::EmailVerificationRequired,
        Toggle::NewsletterEnabled,
    ];
    const GENERAL: [Toggle; 4] = [
        Toggle::RegistrationInviteRequired,
        Toggle::RequireTwoFactor,
        Toggle::BotsEnabled,
        Toggle::FileTransfers,
    ];

    fn id(self) -> &'static str {
        match self {
            Toggle::RegistrationInviteRequired => "policy-registration-invite-required",
            Toggle::RequireTwoFactor => "policy-require-two-factor",
            Toggle::BotsEnabled => "policy-bots-enabled",
            Toggle::FileTransfers => "policy-file-transfers",
            Toggle::EmailRequired => "policy-email-required",
            Toggle::EmailVerificationRequired => "policy-email-verification-required",
            Toggle::NewsletterEnabled => "policy-newsletter-enabled",
        }
    }

    /// What the settings search names it.
    fn setting(self) -> Setting {
        match self {
            Toggle::RegistrationInviteRequired => Setting::AdminPoliciesRegistrationInviteRequired,
            Toggle::RequireTwoFactor => Setting::AdminPoliciesRequireTwoFactor,
            Toggle::BotsEnabled => Setting::AdminPoliciesBotsEnabled,
            Toggle::FileTransfers => Setting::AdminPoliciesFileTransfers,
            Toggle::EmailRequired => Setting::AdminPoliciesEmailRequired,
            Toggle::EmailVerificationRequired => Setting::AdminPoliciesEmailVerificationRequired,
            Toggle::NewsletterEnabled => Setting::AdminPoliciesNewsletterEnabled,
        }
    }

    fn label(self) -> (String, String) {
        match self {
            Toggle::RegistrationInviteRequired => (
                tr::admin::registration_invite_required(),
                tr::admin::registration_invite_required_hint(),
            ),
            Toggle::RequireTwoFactor => (
                tr::admin::require_two_factor(),
                tr::admin::require_two_factor_hint(),
            ),
            Toggle::BotsEnabled => (tr::admin::bots_enabled(), tr::admin::bots_enabled_hint()),
            Toggle::FileTransfers => (
                tr::admin::file_transfers_allowed(),
                tr::admin::file_transfers_allowed_hint(),
            ),
            Toggle::EmailRequired => (
                tr::admin::email_required(),
                tr::admin::email_required_hint(),
            ),
            Toggle::EmailVerificationRequired => (
                tr::admin::email_verification_required(),
                tr::admin::email_verification_required_hint(),
            ),
            Toggle::NewsletterEnabled => (
                tr::admin::newsletter_enabled(),
                tr::admin::newsletter_enabled_hint(),
            ),
        }
    }

    fn on(self, settings: &DeploymentSettings) -> bool {
        match self {
            Toggle::RegistrationInviteRequired => settings.registration_invite_required,
            Toggle::RequireTwoFactor => settings.require_two_factor,
            Toggle::BotsEnabled => settings.bots_enabled,
            Toggle::FileTransfers => settings.file_transfers,
            Toggle::EmailRequired => settings.email_required,
            Toggle::EmailVerificationRequired => settings.email_verification_required,
            Toggle::NewsletterEnabled => settings.newsletter_enabled,
        }
    }

    fn of(self, settings: &mut DeploymentSettings) -> &mut bool {
        match self {
            Toggle::RegistrationInviteRequired => &mut settings.registration_invite_required,
            Toggle::RequireTwoFactor => &mut settings.require_two_factor,
            Toggle::BotsEnabled => &mut settings.bots_enabled,
            Toggle::FileTransfers => &mut settings.file_transfers,
            Toggle::EmailRequired => &mut settings.email_required,
            Toggle::EmailVerificationRequired => &mut settings.email_verification_required,
            Toggle::NewsletterEnabled => &mut settings.newsletter_enabled,
        }
    }

    fn in_patch(self, patch: &mut DeploymentSettingsUpdateRequest) -> &mut Option<bool> {
        match self {
            Toggle::RegistrationInviteRequired => &mut patch.registration_invite_required,
            Toggle::RequireTwoFactor => &mut patch.require_two_factor,
            Toggle::BotsEnabled => &mut patch.bots_enabled,
            Toggle::FileTransfers => &mut patch.file_transfers,
            Toggle::EmailRequired => &mut patch.email_required,
            Toggle::EmailVerificationRequired => &mut patch.email_verification_required,
            Toggle::NewsletterEnabled => &mut patch.newsletter_enabled,
        }
    }
}

/// A policy that is a count.
#[derive(Clone, Copy, PartialEq, Eq, strum::VariantArray)]
enum Count {
    BotsMaxPerUser,
    LargeCommunityMembers,
    CustomEmojiLimit,
    UploadQuotaGib,
    EvidenceRetentionDays,
    ManaMaxRecharge,
    ManaMax,
    ManaAttachmentCost,
}

impl Count {
    const MANA: [Count; 3] = [
        Count::ManaMaxRecharge,
        Count::ManaMax,
        Count::ManaAttachmentCost,
    ];
    const GENERAL: [Count; 5] = [
        Count::BotsMaxPerUser,
        Count::LargeCommunityMembers,
        Count::CustomEmojiLimit,
        Count::UploadQuotaGib,
        Count::EvidenceRetentionDays,
    ];

    fn id(self) -> &'static str {
        match self {
            Count::BotsMaxPerUser => "policy-bots-max-per-user",
            Count::LargeCommunityMembers => "policy-large-community-members",
            Count::CustomEmojiLimit => "policy-custom-emoji-limit",
            Count::UploadQuotaGib => "policy-upload-quota-gib",
            Count::EvidenceRetentionDays => "policy-evidence-retention-days",
            Count::ManaMaxRecharge => "policy-mana-max-recharge",
            Count::ManaMax => "policy-mana-max",
            Count::ManaAttachmentCost => "policy-mana-attachment-cost",
        }
    }

    /// What the settings search names it.
    fn setting(self) -> Setting {
        match self {
            Count::BotsMaxPerUser => Setting::AdminPoliciesBotsMaxPerUser,
            Count::LargeCommunityMembers => Setting::AdminPoliciesLargeCommunityMembers,
            Count::CustomEmojiLimit => Setting::AdminPoliciesCustomEmojiLimit,
            Count::UploadQuotaGib => Setting::AdminPoliciesUploadQuotaGib,
            Count::EvidenceRetentionDays => Setting::AdminPoliciesEvidenceRetentionDays,
            Count::ManaMaxRecharge => Setting::AdminPoliciesManaMaxRecharge,
            Count::ManaMax => Setting::AdminPoliciesManaMax,
            Count::ManaAttachmentCost => Setting::AdminPoliciesManaAttachmentCost,
        }
    }

    fn label(self) -> (String, Option<String>) {
        match self {
            Count::BotsMaxPerUser => (tr::admin::bots_max_per_user(), None),
            Count::LargeCommunityMembers => (
                tr::admin::large_community_members(),
                Some(tr::admin::large_community_members_hint()),
            ),
            Count::CustomEmojiLimit => (tr::admin::custom_emoji_limit(), None),
            Count::UploadQuotaGib => (
                tr::admin::upload_quota_gib(),
                Some(tr::admin::upload_quota_gib_hint()),
            ),
            Count::EvidenceRetentionDays => (
                tr::admin::evidence_retention_days(),
                Some(tr::admin::evidence_retention_days_hint()),
            ),
            Count::ManaMaxRecharge => (
                tr::admin::mana_max_recharge(),
                Some(tr::admin::mana_max_recharge_hint()),
            ),
            Count::ManaMax => (tr::admin::mana_max(), Some(tr::admin::mana_max_hint())),
            Count::ManaAttachmentCost => (
                tr::admin::mana_attachment_cost(),
                Some(tr::admin::mana_attachment_cost_hint()),
            ),
        }
    }

    /// The least the deployment takes: a channel's mana is at least 1.
    fn least(self) -> i64 {
        match self {
            Count::ManaMaxRecharge | Count::ManaMax => 1,
            Count::BotsMaxPerUser
            | Count::LargeCommunityMembers
            | Count::CustomEmojiLimit
            | Count::UploadQuotaGib
            | Count::EvidenceRetentionDays
            | Count::ManaAttachmentCost => 0,
        }
    }

    fn of(self, settings: &DeploymentSettings) -> i32 {
        match self {
            Count::BotsMaxPerUser => settings.bots_max_per_user,
            Count::LargeCommunityMembers => settings.large_community_members,
            Count::CustomEmojiLimit => settings.custom_emoji_limit,
            Count::UploadQuotaGib => settings.upload_quota_gib,
            Count::EvidenceRetentionDays => settings.evidence_retention_days,
            Count::ManaMaxRecharge => settings.mana_max_recharge,
            Count::ManaMax => settings.mana_max,
            Count::ManaAttachmentCost => settings.mana_attachment_cost,
        }
    }

    fn in_patch(self, patch: &mut DeploymentSettingsUpdateRequest) -> &mut Option<i32> {
        match self {
            Count::BotsMaxPerUser => &mut patch.bots_max_per_user,
            Count::LargeCommunityMembers => &mut patch.large_community_members,
            Count::CustomEmojiLimit => &mut patch.custom_emoji_limit,
            Count::UploadQuotaGib => &mut patch.upload_quota_gib,
            Count::EvidenceRetentionDays => &mut patch.evidence_retention_days,
            Count::ManaMaxRecharge => &mut patch.mana_max_recharge,
            Count::ManaMax => &mut patch.mana_max,
            Count::ManaAttachmentCost => &mut patch.mana_attachment_cost,
        }
    }
}

/// How much of NATS's memory a stream takes, in MiB; empty is automatic, which the deployment
/// keeps as `null`. A deployment that predates the sizes gives none, and would refuse them, so
/// it is offered neither.
#[derive(Clone, Copy, PartialEq, Eq, strum::VariantArray)]
enum Stream {
    Events,
    VoiceReports,
}

impl Stream {
    fn id(self) -> &'static str {
        match self {
            Stream::Events => "policy-event-stream-mib",
            Stream::VoiceReports => "policy-voice-report-stream-mib",
        }
    }

    /// What the settings search names it.
    fn setting(self) -> Setting {
        match self {
            Stream::Events => Setting::AdminPoliciesEventStreamMib,
            Stream::VoiceReports => Setting::AdminPoliciesVoiceReportStreamMib,
        }
    }

    fn label(self) -> String {
        match self {
            Stream::Events => tr::admin::event_stream_mib(),
            Stream::VoiceReports => tr::admin::voice_report_stream_mib(),
        }
    }

    /// The size held, `Some(None)` automatic; `None` from a deployment that predates the sizes.
    fn of(self, settings: &DeploymentSettings) -> Option<Option<i32>> {
        match self {
            Stream::Events => settings.event_stream_mib,
            Stream::VoiceReports => settings.voice_report_stream_mib,
        }
    }

    fn in_patch(self, patch: &mut DeploymentSettingsUpdateRequest) -> &mut Option<Option<i32>> {
        match self {
            Stream::Events => &mut patch.event_stream_mib,
            Stream::VoiceReports => &mut patch.voice_report_stream_mib,
        }
    }
}

/// The deployment's policies (`PoliciesForm`): saving sends only what changed, and the
/// deployment's answer is what the fields then start from.
pub struct Policies {
    sync: Sync,
    /// The policies as the deployment last answered them.
    saved: Option<DeploymentSettings>,
    /// The toggles as chosen; its counts are unused, the fields holding those.
    draft: Option<DeploymentSettings>,
    read_error: Option<String>,
    counts: Vec<(Count, Entity<InputState>)>,
    streams: Vec<(Stream, Entity<InputState>)>,
    saving: bool,
    done: bool,
    error: Option<String>,
    _reading: Option<Task<()>>,
    _fields: Vec<Subscription>,
}

impl Policies {
    fn new(sync: Sync, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut fields = Vec::new();
        let mut input = |placeholder: Option<String>,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            let input = cx.new(|cx| {
                let input = InputState::new(window, cx);
                match placeholder {
                    Some(placeholder) => input.placeholder(placeholder),
                    None => input,
                }
            });
            fields.push(
                cx.subscribe_in(&input, window, |view: &mut Policies, _, event, _, cx| {
                    if let InputEvent::Change = event {
                        view.done = false;
                        cx.notify();
                    }
                }),
            );
            input
        };
        let counts = <Count as strum::VariantArray>::VARIANTS
            .iter()
            .map(|count| (*count, input(None, window, cx)))
            .collect();
        let streams = <Stream as strum::VariantArray>::VARIANTS
            .iter()
            .map(|stream| {
                (
                    *stream,
                    input(Some(tr::admin::stream_size_automatic()), window, cx),
                )
            })
            .collect();
        let mut policies = Policies {
            sync,
            saved: None,
            draft: None,
            read_error: None,
            counts,
            streams,
            saving: false,
            done: false,
            error: None,
            _reading: None,
            _fields: fields,
        };
        policies.reload(window, cx);
        policies
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        self._reading = Some(cx.spawn_in(window, async move |view, cx| {
            let read = sync.deployment_settings().await;
            let _ = view.update_in(cx, |view, window, cx| {
                match read {
                    Ok(settings) => view.landed(settings, window, cx),
                    Err(error) => {
                        view.read_error = Some(failure_text(&error, view.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Starts every field from `settings`.
    fn landed(
        &mut self,
        settings: DeploymentSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (count, input) in &self.counts {
            let value = count.of(&settings).to_string();
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        for (stream, input) in &self.streams {
            let value = stream
                .of(&settings)
                .flatten()
                .map(|mib| mib.to_string())
                .unwrap_or_default();
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.draft = Some(settings);
        self.saved = Some(settings);
        self.read_error = None;
    }

    /// What saving would send, empty when nothing changed; `None` while a field holds what the
    /// deployment would refuse.
    fn change(&self, cx: &App) -> Option<DeploymentSettingsUpdateRequest> {
        let (saved, draft) = (self.saved.as_ref()?, self.draft.as_ref()?);
        let mut patch = DeploymentSettingsUpdateRequest::default();
        for toggle in <Toggle as strum::VariantArray>::VARIANTS {
            let chosen = toggle.on(draft);
            if chosen != toggle.on(saved) {
                *toggle.in_patch(&mut patch) = Some(chosen);
            }
        }
        for (count, input) in &self.counts {
            let typed = i32::try_from(typed_count(input, count.least(), MAX_COUNT, cx)?).ok()?;
            if typed != count.of(saved) {
                *count.in_patch(&mut patch) = Some(typed);
            }
        }
        let least = self
            .sync
            .client()
            .known_limits()
            .map_or(0, |limits| i64::from(limits.nats_stream_min_mib));
        for (stream, input) in &self.streams {
            let Some(held) = stream.of(saved) else {
                continue;
            };
            let size = if typed(input, cx).is_empty() {
                None
            } else {
                Some(i32::try_from(typed_count(input, least, MAX_COUNT, cx)?).ok()?)
            };
            if size != held {
                *stream.in_patch(&mut patch) = Some(size);
            }
        }
        Some(patch)
    }

    fn set(&mut self, toggle: Toggle, on: bool, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.draft {
            *toggle.of(draft) = on;
            self.done = false;
            cx.notify();
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(patch) = self.change(cx) else {
            return;
        };
        if patch == DeploymentSettingsUpdateRequest::default() {
            return;
        }
        self.saving = true;
        self.done = false;
        self.error = None;
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |view, cx| {
            let answer = sync.update_deployment_settings(&patch).await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.saving = false;
                match answer {
                    Ok(settings) => {
                        view.landed(settings, window, cx);
                        view.done = true;
                    }
                    Err(error) => {
                        view.error = Some(failure_text(&error, view.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn toggle(
        &self,
        toggle: Toggle,
        draft: &DeploymentSettings,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (label, hint) = toggle.label();
        let control = super::parts::choice_checkbox(
            toggle.id(),
            label,
            Some(hint),
            toggle.on(draft),
            disabled,
            {
                let view = cx.entity().downgrade();
                move |on, _, cx| {
                    let _ = view.update(cx, |view, cx| view.set(toggle, on, cx));
                }
            },
            cx,
        );
        anchor(toggle.setting(), control, cx)
    }

    fn count(&self, count: Count, cx: &App) -> AnyElement {
        let input = &self
            .counts
            .iter()
            .find(|(each, _)| *each == count)
            .expect("every count has a field")
            .1;
        let (label, hint) = count.label();
        div()
            .flex_1()
            .flex_basis(px(0.))
            .min_w(px(FIELD_MIN))
            .child(anchor(
                count.setting(),
                field(count.id(), label, hint, input, cx),
                cx,
            ))
            .into_any_element()
    }

    fn group(id: &str, heading: String, hint: Option<String>, cx: &App) -> Stateful<Div> {
        v_flex()
            .id(SharedString::from(id.to_owned()))
            .role(Role::Group)
            .aria_label(heading.clone())
            .gap_2()
            .child(subheading(&format!("{id}-heading"), heading, cx))
            .children(hint.map(|hint| {
                spoken::said(SharedString::from(format!("{id}-hint")), hint)
                    .text_sm()
                    .text_color(cx.tokens().ink_muted)
                    .test_support()
            }))
    }
}

impl Render for Policies {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut shown = section(
            "deployment-policies",
            tr::admin::policies_title(),
            Some(tr::admin::policies_hint()),
            cx,
        );
        if let Some(error) = self.read_error.clone() {
            let view = cx.entity().downgrade();
            shown = shown.child(read_failed(
                "deployment-policies",
                error,
                move |window, cx| {
                    let _ = view.update(cx, |view, cx| view.reload(window, cx));
                },
                cx,
            ));
        }
        let Some(draft) = self.draft else {
            if self.read_error.is_none() {
                shown = shown.child(
                    waiting::loading("admin-settings-loading")
                        .child(waiting::skeleton().h(px(160.)).rounded_md()),
                );
            }
            return shown;
        };
        let general: Vec<AnyElement> = Toggle::GENERAL
            .iter()
            .map(|toggle| self.toggle(*toggle, &draft, false, cx))
            .collect();
        // Without mail, what needs it cannot be turned on; one already on can still be turned off.
        let no_mail = !draft.email_available;
        let email: Vec<AnyElement> = Toggle::EMAIL
            .iter()
            .map(|toggle| self.toggle(*toggle, &draft, no_mail && !toggle.on(&draft), cx))
            .collect();
        let counts: Vec<AnyElement> = Count::GENERAL
            .iter()
            .map(|count| self.count(*count, cx))
            .collect();
        let mana: Vec<AnyElement> = Count::MANA
            .iter()
            .map(|count| self.count(*count, cx))
            .collect();
        let sizes_known = <Stream as strum::VariantArray>::VARIANTS
            .iter()
            .all(|stream| stream.of(&draft).is_some());
        let streams: Vec<AnyElement> = self
            .streams
            .iter()
            .map(|(stream, input)| {
                div()
                    .flex_1()
                    .flex_basis(px(0.))
                    .min_w(px(FIELD_MIN))
                    .child(anchor(
                        stream.setting(),
                        field(stream.id(), stream.label(), None, input, cx),
                        cx,
                    ))
                    .into_any_element()
            })
            .collect();
        let change = self.change(cx);
        let changed = change
            .as_ref()
            .is_some_and(|patch| *patch != DeploymentSettingsUpdateRequest::default());
        let form = v_flex()
            .id("policies-form")
            .role(Role::Form)
            .aria_label(tr::admin::policies_title())
            .gap_4()
            .child(v_flex().gap_2().children(general))
            .child(
                Self::group("policies-email", tr::admin::email_heading(), None, cx)
                    .children(no_mail.then(|| {
                        spoken::said("policies-email-unavailable", tr::admin::email_unavailable())
                            .text_sm()
                            .text_color(cx.tokens().ink_muted)
                            .test_support()
                    }))
                    .children(email),
            )
            .child(h_flex().flex_wrap().items_start().gap_3().children(counts))
            .child(anchor(
                Setting::AdminPoliciesMana,
                Self::group(
                    "policies-mana",
                    tr::admin::mana_heading(),
                    Some(tr::admin::mana_hint()),
                    cx,
                )
                .child(h_flex().flex_wrap().items_start().gap_3().children(mana)),
                cx,
            ))
            .when(sizes_known, |form| {
                form.child(anchor(
                    Setting::AdminPoliciesStreams,
                    Self::group(
                        "policies-streams",
                        tr::admin::streams_heading(),
                        Some(tr::admin::streams_hint()),
                        cx,
                    )
                    .child(h_flex().flex_wrap().items_start().gap_3().children(streams)),
                    cx,
                ))
            })
            .children(failed("policies-failed", self.error.clone(), cx))
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new("policies-save")
                            .primary()
                            .large()
                            .label(if self.saving {
                                tr::admin::saving_settings()
                            } else {
                                tr::admin::save_settings()
                            })
                            .disabled(self.saving || !changed)
                            .on_click(cx.listener(|view, _, window, cx| view.save(window, cx))),
                    )
                    .children(
                        self.done.then(|| {
                            saved_status("policies-saved", tr::admin::settings_saved(), cx)
                        }),
                    ),
            );
        shown.child(form)
    }
}
