//! Reporting to the deployment's moderators (`ReportDialog.tsx`): a message, someone's profile,
//! or a member's nickname in a community. The reporter picks a category from those the
//! deployment offers, each with what it covers; for a profile, which of its aspects are wrong;
//! and adds anything they would say, which Other needs. Sent, it says so in a toast and closes.

use super::{failed, hint, labelled};
use crate::composer::describe::keep_within;
use crate::failure::failure_text;
use crate::icons::Icon;
use aspen_client_api::{
    MessageReportRequestExplanation, NicknameReportRequestExplanation,
    ProfileReportRequestExplanation,
};
use aspen_client_core::i18n::{self, ListPart, tr};
use aspen_client_core::report::{ReportDraft, explanation_required};
use aspen_client_core::sync::Sync;
use aspen_wire::message_enum::ReportCategory;
use aspen_wire::report::ProfileAspect;
use aspen_wire::{CommunityId, MessageId, ReportCategoryId, UserId};
use futures::FutureExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Icon as KitIcon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::*;
use strum::VariantArray as _;

/// What is being reported.
#[derive(Clone)]
pub enum ReportTarget {
    Message(MessageId),
    /// Someone's profile, `name` as the reporter sees them called.
    #[expect(
        dead_code,
        reason = "offered by the profile card, which is not drawn yet"
    )]
    Profile {
        user: UserId,
        name: String,
    },
    /// The nickname `user` chose in `community`, as it stood when the reporter saw it.
    #[expect(
        dead_code,
        reason = "offered by the profile card, which is not drawn yet"
    )]
    Nickname {
        community: CommunityId,
        user: UserId,
        nickname: String,
    },
}

fn aspect_name(aspect: ProfileAspect) -> String {
    match aspect {
        ProfileAspect::DisplayName => tr::reports::aspects::display_name(),
        ProfileAspect::Username => tr::reports::aspects::username(),
        ProfileAspect::Picture => tr::reports::aspects::picture(),
        ProfileAspect::Status => tr::reports::aspects::status(),
        ProfileAspect::Bio => tr::reports::aspects::bio(),
        ProfileAspect::Pronouns => tr::reports::aspects::pronouns(),
        // `aspect_list` names only the aspects this build knows.
        ProfileAspect::Unrecognized => String::new(),
    }
}

/// The aspects named, in their usual order, as the reader's language lists things.
pub fn aspect_list(aspects: &[ProfileAspect]) -> String {
    let named: Vec<String> = ProfileAspect::VARIANTS
        .iter()
        .filter(|aspect| aspects.contains(aspect))
        .map(|&aspect| aspect_name(aspect))
        .collect();
    i18n::list_parts(named.len())
        .into_iter()
        .map(|part| match part {
            ListPart::Item(at) => named[at].clone(),
            ListPart::Words(words) => words,
        })
        .collect()
}

/// The report form. Its categories are read when it opens; until then the field says it is
/// loading, and a failed read is said where a failed send is.
pub struct ReportForm {
    sync: Sync,
    target: ReportTarget,
    categories: Option<Vec<ReportCategory>>,
    category: Option<ReportCategoryId>,
    /// The aspects of a profile named, in the order they are listed.
    aspects: Vec<ProfileAspect>,
    explanation: Entity<TextareaState>,
    /// The most characters an explanation may have, once the deployment's limits are known.
    max: Option<usize>,
    pending: bool,
    error: Option<String>,
    _categories: Task<()>,
    _explanation: Subscription,
}

impl ReportForm {
    fn new(sync: Sync, target: ReportTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let max = sync
            .client()
            .known_limits()
            .map(|limits| limits.report_explanation_chars as usize);
        let explanation = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 8));
        let watch = cx.subscribe_in(&explanation, window, |form, input, event, window, cx| {
            if let InputEvent::Change = event {
                keep_within(input, form.max, window, cx);
                cx.notify();
            }
        });
        let reader = sync.clone();
        let categories = cx.spawn(async move |form, cx| {
            let read = reader.report_categories().await;
            let _ = form.update(cx, |form, cx| {
                match read {
                    Ok(found) => form.categories = Some(found),
                    Err(error) => {
                        form.error = Some(failure_text(&error, form.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        });
        ReportForm {
            sync,
            target,
            categories: None,
            category: None,
            aspects: Vec::new(),
            explanation,
            max,
            pending: false,
            error: None,
            _categories: categories,
            _explanation: watch,
        }
    }

    fn chosen(&self) -> Option<&ReportCategory> {
        let category = self.category?;
        self.categories
            .as_ref()?
            .iter()
            .find(|offered| offered.id == category)
    }

    fn draft<'a>(&'a self, explanation: &'a str) -> ReportDraft<'a> {
        ReportDraft {
            category: self.chosen(),
            names_aspects: matches!(self.target, ReportTarget::Profile { .. }),
            aspects: &self.aspects,
            explanation,
        }
    }

    /// Whether the report may be sent, `explanation` as written.
    fn ready(&self, explanation: &str) -> bool {
        let draft = self.draft(explanation);
        match self.target {
            ReportTarget::Message(_) => draft.words::<MessageReportRequestExplanation>().is_some(),
            ReportTarget::Profile { .. } => {
                draft.words::<ProfileReportRequestExplanation>().is_some()
            }
            ReportTarget::Nickname { .. } => {
                draft.words::<NicknameReportRequestExplanation>().is_some()
            }
        }
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let Some(category) = self.category else {
            return;
        };
        let explanation = self.explanation.read(cx).value().to_string();
        let draft = self.draft(&explanation);
        let sync = self.sync.clone();
        let sending = match &self.target {
            ReportTarget::Message(message) => {
                let Some(words) = draft.words::<MessageReportRequestExplanation>() else {
                    return;
                };
                let message = *message;
                async move {
                    sync.report_message(message, category, words.explanation)
                        .await
                }
                .boxed_local()
            }
            ReportTarget::Profile { user, .. } => {
                let Some(words) = draft.words::<ProfileReportRequestExplanation>() else {
                    return;
                };
                let (user, aspects) = (*user, self.aspects.clone());
                async move {
                    sync.report_profile(user, category, words.explanation, aspects)
                        .await
                }
                .boxed_local()
            }
            ReportTarget::Nickname {
                community, user, ..
            } => {
                let Some(words) = draft.words::<NicknameReportRequestExplanation>() else {
                    return;
                };
                let (community, user) = (*community, *user);
                async move {
                    sync.report_nickname(community, user, category, words.explanation)
                        .await
                }
                .boxed_local()
            }
        };
        self.pending = true;
        self.error = None;
        cx.spawn_in(window, async move |form, cx| {
            let sent = sending.await;
            let _ = form.update_in(cx, |form, window, cx| match sent {
                Ok(()) => {
                    window.close_dialog(cx);
                    window.push_notification(Notification::new().message(tr::reports::sent()), cx);
                }
                Err(error) => {
                    form.pending = false;
                    form.error = Some(failure_text(&error, form.sync.client().base_url()));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn aspects(&self, cx: &mut Context<Self>) -> Option<Div> {
        let ReportTarget::Profile { .. } = self.target else {
            return None;
        };
        let boxes = ProfileAspect::VARIANTS.iter().map(|&aspect| {
            Checkbox::new(("report-aspect", aspect as usize))
                .label(aspect_name(aspect))
                .checked(self.aspects.contains(&aspect))
                .on_click(cx.listener(move |form, picked: &bool, _, cx| {
                    form.aspects.retain(|named| *named != aspect);
                    if *picked {
                        form.aspects.push(aspect);
                        form.aspects.sort_by_key(|named| {
                            ProfileAspect::VARIANTS.iter().position(|a| a == named)
                        });
                    }
                    cx.notify();
                }))
        });
        Some(labelled(
            tr::reports::aspects_label().into(),
            div()
                .id("report-aspects")
                .grid()
                .grid_cols(2)
                .gap_2()
                .role(Role::Group)
                .aria_label(tr::reports::aspects_label())
                .children(boxes),
        ))
    }

    fn category(&self, cx: &mut Context<Self>) -> Div {
        let label = tr::reports::category_label();
        let Some(categories) = self.categories.clone() else {
            return labelled(
                label.into(),
                div()
                    .id("report-categories-loading")
                    .h_9()
                    .w_full()
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .role(Role::ProgressIndicator)
                    .aria_label(tr::reports::categories_loading()),
            );
        };
        let chosen = self.chosen();
        let shown = chosen.map_or_else(tr::reports::category_placeholder, |category| {
            category.name.clone()
        });
        let description = chosen.and_then(|category| category.description.clone());
        let (current, form) = (self.category, cx.entity().downgrade());
        let button = Button::new("report-category")
            .outline()
            .label(shown)
            .icon(KitIcon::new(Icon::CaretDown).small())
            .accessibility_label(label.clone())
            .dropdown_menu(move |menu, _, _| {
                categories.iter().fold(menu, |menu, category| {
                    let (form, id) = (form.clone(), category.id);
                    let (name, description) = (category.name.clone(), category.description.clone());
                    menu.item(
                        PopupMenuItem::element(move |_, cx| {
                            v_flex()
                                .child(name.clone())
                                .children(description.clone().map(|description| {
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(description)
                                }))
                        })
                        .accessibility_label(category.name.clone())
                        .checked(current == Some(id))
                        .on_click(move |_, _, cx| {
                            let _ = form.update(cx, |form, cx| {
                                form.category = Some(id);
                                cx.notify();
                            });
                        }),
                    )
                })
            });
        labelled(label.into(), button).children(description.map(|text| hint(text, cx)))
    }

    fn explanation(&self, cx: &App) -> Div {
        let required = self.chosen().is_some_and(explanation_required);
        let label = if required {
            tr::reports::explanation_required_label()
        } else {
            tr::reports::explanation_label()
        };
        labelled(
            label.clone().into(),
            Textarea::new(&self.explanation).aria_label(label),
        )
        .children(
            self.max
                .map(|max| hint(tr::reports::explanation_hint(max), cx)),
        )
    }
}

impl Render for ReportForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let about = match &self.target {
            ReportTarget::Message(_) => tr::reports::report_message_hint(),
            ReportTarget::Profile { name, .. } => tr::reports::report_profile_hint(name),
            ReportTarget::Nickname { .. } => tr::reports::report_nickname_hint(),
        };
        let explanation = self.explanation.read(cx).value().to_string();
        let ready = !self.pending && self.ready(&explanation);
        let label = if self.pending {
            tr::reports::sending()
        } else {
            tr::reports::send()
        };
        v_flex()
            .gap_4()
            .child(hint(about, cx))
            .children(self.aspects(cx))
            .child(self.category(cx))
            .child(self.explanation(cx))
            .children(failed("report-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("report-send")
                        .primary()
                        .label(label)
                        .disabled(!ready)
                        .on_click(cx.listener(|form, _, window, cx| form.send(window, cx))),
                ),
            )
    }
}

/// Opens the report of `target`.
pub fn open_report(sync: &Sync, target: ReportTarget, window: &mut Window, cx: &mut App) {
    let title = match &target {
        ReportTarget::Message(_) => tr::reports::report_message_heading(),
        ReportTarget::Profile { name, .. } => tr::reports::report_profile_heading(name),
        ReportTarget::Nickname { nickname, .. } => tr::reports::report_nickname_heading(nickname),
    };
    let sync = sync.clone();
    let form = cx.new(|cx| ReportForm::new(sync, target, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(520.)).child(form.clone())
    });
}
