//! The reports people made (`Reports.tsx`), for holders of Review reports: open cases to act on
//! or dismiss, resolved ones with what was done, and dismissed ones to restore. Each case shows
//! what was reported (the message, deleted or not, with the conversation around it a press
//! away; the profile as reported beside how it is now; or the nickname, as reported and as it is
//! now) and every report of it. The list reads itself again whenever what awaits review changes
//! (`reportsChanged`, [`Reports::changed`]), a page more each time Show more is pressed.

use super::held;
use super::parts::{note, read_failed, section};
use crate::avatar::{AvatarSize, avatar};
use crate::composer::describe::keep_within;
use crate::dialogs::{self, Enter, LargeDialog as _};
use crate::failure::failure_text;
use crate::manage::bans::BanFields;
use crate::manage::report::aspect_list;
use crate::manage::warning::snapshot;
use crate::manage::{failed, hint};
use crate::markdown::{self, Clicked, Drawing, OnClick, SpoilerKey};
use crate::message_text::MessageText;
use crate::navigate::{self, Navigate};
use crate::person_chip::person_chip;
use crate::profile_card::Place;
use crate::spoken;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::{
    ReportCase, ReportCaseList, ReportContext, ReportCounts, ReportKind, ReportResolutionRequest,
    ReportStatus, ReviewedMessage, UserBanRequest, UserBanRequestReason,
};
use aspen_client_core::admin::case_count_text;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::identity::shown_name;
use aspen_client_core::store::Topic;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_client_markup::KnownHosts;
use aspen_wire::deployment::DeploymentPermission;
use aspen_wire::message_enum::{Channel, User};
use aspen_wire::report::{ProfileAspect, ProfileSnapshot};
use aspen_wire::{ChannelId, CommunityId, MessageId, ReportCaseId, UserId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use strum::VariantArray as _;

const ID: &str = "admin-reports";

/// The states a case can be listed in, in the order their buttons stand.
const STATUSES: [ReportStatus; 3] = [
    ReportStatus::Open,
    ReportStatus::Resolved,
    ReportStatus::Dismissed,
];

/// What a reported message's conversation shows while it is open.
#[derive(Default)]
struct Around {
    messages: Option<Vec<ReviewedMessage>>,
    more_before: bool,
    more_after: bool,
    /// The community the conversation is in; `None` for a DM's.
    community: Option<CommunityId>,
    pending: bool,
    error: Option<String>,
    _read: Option<Task<()>>,
}

/// What one case's card holds beside the list.
#[derive(Default)]
struct CaseState {
    around: Option<Around>,
    pending: bool,
    error: Option<String>,
    /// Whether the nickname case's member was asked for.
    member_asked: bool,
    /// Whether they are a member still, once read; what their nickname is now is said only then.
    member: Option<bool>,
}

pub struct Reports {
    sync: Sync,
    io: Io,
    navigate: Navigate,
    status: ReportStatus,
    /// How many pages are shown; reading again reads each.
    pages: usize,
    list: Option<ReportCaseList>,
    counts: Option<ReportCounts>,
    error: Option<String>,
    cases: HashMap<ReportCaseId, CaseState>,
    hosts: KnownHosts,
    revealed: HashSet<SpoilerKey>,
    on_click: OnClick,
    _read: Option<Task<()>>,
}

impl Reports {
    pub fn new(sync: Sync, io: Io, navigate: Navigate, cx: &mut Context<Self>) -> Self {
        let weak = cx.entity().downgrade();
        let on_click: OnClick = Rc::new(move |clicked, window, cx| {
            let _ = weak.update(cx, |reports, cx| reports.clicked(clicked, window, cx));
        });
        let hosts = sync.known_hosts();
        let mut reports = Reports {
            sync,
            io,
            navigate,
            status: ReportStatus::Open,
            pages: 1,
            list: None,
            counts: None,
            error: None,
            cases: HashMap::new(),
            hosts,
            revealed: HashSet::new(),
            on_click,
            _read: None,
        };
        reports.reload(cx);
        reports
    }

    /// What the sync told: a change to what awaits review reads the list again.
    pub fn changed(&mut self, topics: &[Topic], cx: &mut Context<Self>) {
        if topics.contains(&Topic::Reports) {
            let committed = self.sync.committed();
            self.reload_after(committed, cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.reload_after(std::future::ready(()), cx);
    }

    /// Reads the list and its counts once `ready` ends.
    fn reload_after(&mut self, ready: impl Future<Output = ()> + 'static, cx: &mut Context<Self>) {
        let (sync, status, pages) = (self.sync.clone(), self.status, self.pages);
        self._read = Some(cx.spawn(async move |reports, cx| {
            ready.await;
            let counts = sync.report_counts();
            let list = sync.report_cases(status, pages).await;
            let counts = counts.await;
            let _ = reports.update(cx, |reports, cx| {
                match list {
                    Ok(list) => {
                        reports
                            .cases
                            .retain(|id, _| list.cases.iter().any(|c| c.id == *id));
                        reports.list = Some(list);
                        reports.error = None;
                    }
                    Err(error) => {
                        reports.error = Some(failure_text(&error, reports.sync.client().base_url()))
                    }
                }
                // Without the count the Open button reads without it.
                if let Ok(counts) = counts {
                    reports.counts = Some(counts);
                }
                cx.notify();
            });
        }));
    }

    fn choose(&mut self, status: ReportStatus, cx: &mut Context<Self>) {
        if self.status == status {
            return;
        }
        self.status = status;
        self.pages = 1;
        self.list = None;
        self.cases.clear();
        self.reload(cx);
    }

    fn clicked(&mut self, clicked: Clicked, window: &mut Window, cx: &mut Context<Self>) {
        match clicked {
            Clicked::Reveal(key) => {
                self.revealed.insert(key);
                cx.notify();
            }
            Clicked::Open { target, href } => {
                let homes = self.sync.home_names();
                let navigate = self.navigate.clone();
                window.defer(cx, move |window, cx| {
                    navigate::follow(target, &href, &homes, &navigate, window, cx)
                });
            }
        }
    }

    fn set_dismissed(
        &mut self,
        case: ReportCaseId,
        dismissed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.cases.entry(case).or_default();
        if state.pending {
            return;
        }
        state.pending = true;
        state.error = None;
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |reports, cx| {
            let done = sync.set_report_case_dismissed(case, dismissed).await;
            let _ = reports.update_in(cx, |reports, window, cx| {
                let state = reports.cases.entry(case).or_default();
                state.pending = false;
                match done {
                    Ok(()) => {
                        let said = if dismissed {
                            tr::reports::dismissed_toast()
                        } else {
                            tr::reports::restored_toast()
                        };
                        window.push_notification(Notification::new().message(said), cx);
                        reports.reload(cx);
                    }
                    Err(error) => {
                        state.error = Some(failure_text(&error, reports.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Opens or closes the conversation around a case's reported message, read as it opens.
    fn toggle_around(&mut self, case: ReportCaseId, cx: &mut Context<Self>) {
        let state = self.cases.entry(case).or_default();
        if state.around.take().is_some() {
            cx.notify();
            return;
        }
        state.around = Some(Around::default());
        self.read_around(case, None, None, cx);
    }

    /// Reads the conversation around a case's message, or the page before or after one of
    /// those shown, and lays it where it belongs.
    fn read_around(
        &mut self,
        case: ReportCaseId,
        before: Option<MessageId>,
        after: Option<MessageId>,
        cx: &mut Context<Self>,
    ) {
        let sync = self.sync.clone();
        let task = cx.spawn(async move |reports, cx| {
            let read = sync.report_context(case, before, after).await;
            let _ = reports.update(cx, |reports, cx| {
                let base = reports.sync.client().base_url().to_owned();
                let Some(around) = reports
                    .cases
                    .get_mut(&case)
                    .and_then(|state| state.around.as_mut())
                else {
                    return;
                };
                around.pending = false;
                match read {
                    Ok(context) => take_context(around, context, before, after),
                    Err(error) => around.error = Some(failure_text(&error, &base)),
                }
                cx.notify();
            });
        });
        if let Some(around) = self
            .cases
            .get_mut(&case)
            .and_then(|state| state.around.as_mut())
        {
            around.pending = true;
            around._read = Some(task);
        }
        cx.notify();
    }

    /// Reads whether a nickname case's member is still one, so the card can say what their
    /// nickname is now; only a reviewer who may read the community's members learns it.
    fn read_member(&mut self, case: &ReportCase, cx: &mut Context<Self>) {
        let (Some(community), ReportStatus::Open) = (case.community, case.status) else {
            return;
        };
        let state = self.cases.entry(case.id).or_default();
        if state.member_asked {
            return;
        }
        state.member_asked = true;
        let (sync, user, id) = (self.sync.clone(), case.subject, case.id);
        cx.spawn(async move |reports, cx| {
            // A refusal leaves nothing said of what it is now.
            if let Ok(found) = sync.load_member(community, user).await {
                let _ = reports.update(cx, |reports, cx| {
                    reports.cases.entry(id).or_default().member = Some(found);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn open_resolve(&mut self, case: &ReportCase, window: &mut Window, cx: &mut Context<Self>) {
        let subject = self.sync.store().user(case.subject).cloned();
        let name = subject
            .as_ref()
            .map(|user| shown_name(user).to_owned())
            .unwrap_or_else(tr::unknown_user);
        let title = tr::reports::resolve_heading(&name);
        let aspects = case_aspects(case);
        let (sync, kind, id) = (self.sync.clone(), case.kind, case.id);
        let reports = cx.entity().downgrade();
        let dialog =
            cx.new(|cx| Resolve::new(sync, id, kind, subject, aspects, reports, window, cx));
        dialogs::open(window, cx, Enter::Nothing, move |dialog_box, _, _| {
            dialog_box
                .large()
                .title(title.clone())
                .w(px(560.))
                .child(dialog.clone())
        });
    }
}

/// `context` laid into `around`: the first read whole, a page before ahead of what is shown, a
/// page after behind it.
fn take_context(
    around: &mut Around,
    context: ReportContext,
    before: Option<MessageId>,
    after: Option<MessageId>,
) {
    around.community = context
        .channels
        .iter()
        .find(|channel| channel.id == context.channel)
        .and_then(|channel| channel.community);
    let shown = around.messages.take().unwrap_or_default();
    around.messages = Some(match (before, after) {
        (Some(_), _) => {
            around.more_before = context.more_before;
            context.messages.into_iter().chain(shown).collect()
        }
        (None, Some(_)) => {
            around.more_after = context.more_after;
            shown.into_iter().chain(context.messages).collect()
        }
        (None, None) => {
            around.more_before = context.more_before;
            around.more_after = context.more_after;
            context.messages
        }
    });
    around.error = None;
}

/// The aspects any report of a case named, each once, in the order first named.
fn case_aspects(case: &ReportCase) -> Vec<ProfileAspect> {
    let mut aspects = Vec::new();
    for aspect in case.reports.iter().flat_map(|report| &report.aspects) {
        if !aspects.contains(aspect) {
            aspects.push(*aspect);
        }
    }
    aspects
}

fn status_label(status: ReportStatus, counts: Option<&ReportCounts>) -> String {
    match status {
        ReportStatus::Open => match counts {
            Some(counts) => tr::reports::open_count(case_count_text(counts.open)),
            None => tr::reports::open(),
        },
        ReportStatus::Resolved => tr::reports::resolved(),
        // A status this build does not know is never asked for; it reads as dismissed.
        ReportStatus::Dismissed | ReportStatus::Unrecognized => tr::reports::dismissed(),
    }
}

fn none_label(status: ReportStatus) -> String {
    match status {
        ReportStatus::Open => tr::reports::none_open(),
        ReportStatus::Resolved => tr::reports::none_resolved(),
        ReportStatus::Dismissed | ReportStatus::Unrecognized => tr::reports::none_dismissed(),
    }
}

fn kind_label(kind: ReportKind) -> String {
    match kind {
        ReportKind::Message => tr::reports::kind_message(),
        ReportKind::Nickname => tr::reports::kind_nickname(),
        // A kind this build does not know is shown as the profile it most resembles.
        ReportKind::Profile | ReportKind::Unrecognized => tr::reports::kind_profile(),
    }
}

/// A small framed word, as a case's kind and its subject's ban are marked.
fn tag(text: String, color: impl Into<Hsla>) -> Div {
    let color = color.into();
    div()
        .px_1p5()
        .rounded_sm()
        .border_1()
        .border_color(color.opacity(0.5))
        .text_xs()
        .text_color(color)
        .child(text)
}

/// What a page of cases names, by id.
struct Named<'a> {
    list: &'a ReportCaseList,
}

impl Named<'_> {
    fn user(&self, id: UserId) -> Option<&User> {
        self.list.users.iter().find(|user| user.id == id)
    }

    fn channel(&self, id: ChannelId) -> Option<&Channel> {
        self.list.channels.iter().find(|channel| channel.id == id)
    }

    fn message(&self, id: MessageId) -> Option<&ReviewedMessage> {
        self.list.messages.iter().find(|kept| kept.message.id == id)
    }

    fn community_name(&self, id: CommunityId) -> Option<&str> {
        self.list
            .communities
            .iter()
            .find(|community| community.id == id)
            .map(|community| community.name.as_str())
    }

    fn category(&self, id: aspen_wire::ReportCategoryId) -> String {
        self.list
            .categories
            .iter()
            .find(|category| category.id == id)
            .map(|category| category.name.clone())
            .unwrap_or_default()
    }

    fn name_of(&self, id: UserId) -> String {
        self.user(id)
            .map(|user| shown_name(user).to_owned())
            .unwrap_or_else(tr::unknown_user)
    }

    /// Where a reported message was posted: its community's channel, or a DM and its people
    /// (`Where`).
    fn place(&self, kept: &ReviewedMessage) -> Option<String> {
        let channel = self.channel(kept.message.channel_id)?;
        let parent = channel
            .parent_channel
            .and_then(|parent| self.channel(parent));
        let place = match channel.community {
            None => {
                let dm = parent.unwrap_or(channel);
                let names: Vec<String> = dm
                    .recipients
                    .iter()
                    .filter_map(|id| self.user(*id))
                    .map(|user| shown_name(user).to_owned())
                    .collect();
                if names.is_empty() {
                    tr::reports::in_dm()
                } else {
                    tr::reports::in_dm_with(names.join(", "))
                }
            }
            Some(community) => {
                let channel_name = |channel: &Channel| -> Option<String> {
                    (!channel.name.is_empty()).then(|| format!("#{}", channel.name))
                };
                [
                    self.community_name(community).map(str::to_owned),
                    parent.and_then(channel_name),
                    channel_name(channel),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" › ")
            }
        };
        Some(tr::reports::r#where(place))
    }
}

impl Reports {
    /// Someone a case names: their picture and name, which open their card, or a placeholder
    /// for an account now gone.
    fn person(&self, id: impl Into<ElementId>, user: UserId, named: &Named, cx: &App) -> Div {
        if named.user(user).is_some() || self.sync.store().user(user).is_some() {
            div().flex().child(person_chip(
                id,
                user,
                Place {
                    community: None,
                    channel: None,
                },
                &self.sync,
                cx,
            ))
        } else {
            div()
                .font_weight(FontWeight::MEDIUM)
                .child(tr::unknown_user())
        }
    }

    fn when(&self, at: chrono::DateTime<chrono::Utc>) -> String {
        i18n::date_time(self.io.local_time(at.timestamp_millis()))
    }

    /// A message kept for review, drawn as `EmbeddedMessage` draws it: who wrote it and when,
    /// marked deleted when it was, then its text and the names of its files; `outlined` marks
    /// the one reported among those around it.
    fn reviewed(
        &self,
        kept: &ReviewedMessage,
        community: Option<CommunityId>,
        outlined: bool,
        cx: &App,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let store = self.sync.store();
        let message = &kept.message;
        let author = store.user(message.author);
        let name = author
            .map(|author| shown_name(author).to_owned())
            .unwrap_or_else(tr::unknown_user);
        let picture = avatar(
            &name,
            author.and_then(|author| author.icon),
            AvatarSize::Sm,
            &self.sync,
            cx,
        );
        let deleted = kept.deleted_at.is_some().then(|| {
            div()
                .px_1()
                .rounded_sm()
                .bg(tokens.danger_soft)
                .text_xs()
                .text_color(tokens.danger)
                .child(tr::reports::deleted_tag())
        });
        let drawing = Drawing {
            message: message.id,
            store: &store,
            community,
            hosts: &self.hosts,
            revealed: &self.revealed,
            on_click: self.on_click.clone(),
            sync: Some(&self.sync),
            loopback: self.sync.client().loopback_plain_text(),
            text: MessageText::plain(cx),
            mentions: &message.mentions,
            channel: Some(message.channel_id),
            pointed: None,
            selectable: true,
            links: markdown::vouched(&store, message.author),
        };
        let body = (!message.content.trim().is_empty()).then(|| {
            markdown::body(
                &aspen_client_markup::parse(&message.content),
                &message.content,
                &drawing,
                cx,
            )
        });
        let files: Vec<AnyElement> = message
            .attachments
            .iter()
            .filter_map(|id| store.attachment(*id))
            .map(|attachment| {
                div()
                    .text_sm()
                    .text_color(tokens.ink_muted)
                    .child(attachment.file_name.clone())
                    .into_any_element()
            })
            .collect();
        v_flex()
            .id(SharedString::from(format!("reviewed-{}", message.id)))
            .gap_1()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(tokens.line)
            .bg(tokens.surface)
            .max_w(rems(32.))
            .when(outlined, |frame| {
                frame.border_2().border_color(tokens.danger)
            })
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(picture)
                    .child(div().font_weight(FontWeight::MEDIUM).child(name))
                    .child(
                        div()
                            .text_xs()
                            .text_color(tokens.ink_faint)
                            .child(self.when(message.timestamp)),
                    )
                    .children(deleted),
            )
            .children(body)
            .children(files)
            .into_any_element()
    }

    fn removed_attachments(&self, kept: &ReviewedMessage, cx: &App) -> Option<AnyElement> {
        if kept.removed().is_empty() {
            return None;
        }
        let store = self.sync.store();
        let names: Vec<String> = kept
            .removed()
            .iter()
            .map(|id| {
                store
                    .attachment(*id)
                    .map(|attachment| attachment.file_name.clone())
                    .unwrap_or_else(|| id.to_string())
            })
            .collect();
        Some(
            v_flex()
                .gap_1()
                .text_sm()
                .child(hint(tr::reports::removed_attachments(), cx).text_xs())
                .children(names.into_iter().map(|name| div().child(name)))
                .into_any_element(),
        )
    }

    /// The conversation around a reported message, deleted messages marked, the reported one
    /// outlined, with earlier and later messages a page at a time (`ContextView`).
    fn around(
        &self,
        case: ReportCaseId,
        reported: MessageId,
        dm: bool,
        around: &Around,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let page_button = |id: &str, label: String, before: bool, cx: &mut Context<Self>| {
            let edge = around.messages.as_ref().and_then(|messages| {
                if before {
                    messages.first()
                } else {
                    messages.last()
                }
                .map(|kept| kept.message.id)
            });
            Button::new(SharedString::from(format!("{id}-{case}")))
                .outline()
                .xsmall()
                .px_3()
                .label(label)
                .disabled(around.pending)
                .on_click(cx.listener(move |reports, _, _, cx| {
                    if let Some(edge) = edge {
                        let (before, after) = if before {
                            (Some(edge), None)
                        } else {
                            (None, Some(edge))
                        };
                        reports.read_around(case, before, after, cx);
                    }
                }))
        };
        let earlier = around
            .more_before
            .then(|| page_button("report-earlier", tr::reports::earlier(), true, cx));
        let later = around
            .more_after
            .then(|| page_button("report-later", tr::reports::later(), false, cx));
        let messages: Vec<AnyElement> = around
            .messages
            .iter()
            .flatten()
            .map(|kept| self.reviewed(kept, around.community, kept.message.id == reported, cx))
            .collect();
        let loading = (around.messages.is_none() && around.error.is_none()).then(|| {
            waiting::blocks(
                SharedString::from(format!("report-context-loading-{case}")),
                tr::reports::embed_loading(),
                &[48., 48.],
            )
        });
        v_flex()
            .id(SharedString::from(format!("report-context-{case}")))
            .role(Role::Region)
            .aria_label(tr::reports::context_label())
            .test_support()
            .gap_1()
            .p_2()
            .max_h(rems(32.))
            .overflow_y_scroll()
            .rounded_md()
            .border_1()
            .border_color(tokens.line)
            .bg(tokens.surface_sunken)
            .when(dm, |frame| {
                frame.child(hint(tr::reports::context_dm_note(), cx).text_xs())
            })
            .children(failed(
                SharedString::from(format!("report-context-failed-{case}")),
                around.error.clone(),
                cx,
            ))
            .children(loading)
            .children(earlier.map(|button| h_flex().justify_center().child(button)))
            .children(messages)
            .children(later.map(|button| h_flex().justify_center().child(button)))
            .into_any_element()
    }

    /// What a nickname case is about: whose nickname, in which community, as the latest report
    /// found it, and what it is now where the reviewer may read it.
    fn nickname_case(&self, case: &ReportCase, named: &Named, cx: &App) -> AnyElement {
        let tokens = cx.tokens();
        let community_name = case
            .community
            .and_then(|community| named.community_name(community))
            .map(str::to_owned)
            .unwrap_or_else(tr::reports::community_gone);
        let reported = case
            .reports
            .iter()
            .rev()
            .find_map(|report| report.nickname.clone());
        let member = self.cases.get(&case.id).and_then(|state| state.member);
        let now = match (case.status, member, case.community) {
            (ReportStatus::Open, Some(false), _) => Some(tr::reports::nickname_gone()),
            (ReportStatus::Open, Some(true), Some(community)) => {
                let store = self.sync.store();
                match store.nickname(community, case.subject) {
                    None => Some(tr::reports::nickname_gone()),
                    Some(now) if Some(now) != reported.as_deref() => {
                        Some(tr::reports::nickname_now(now))
                    }
                    Some(_) => None,
                }
            }
            _ => None,
        };
        v_flex()
            .gap_1()
            .text_sm()
            .child(hint(
                tr::reports::nickname_heading(named.name_of(case.subject), community_name),
                cx,
            ))
            .children(reported.map(|nickname| {
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(tokens.line)
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr::reports::nickname_reported(nickname))
            }))
            .children(now.map(|now| hint(now, cx).text_xs()))
            .into_any_element()
    }

    /// A profile case: the profile as the latest report found it, the aspects named marked,
    /// beside how it is now.
    fn profile_case(&self, case: &ReportCase, named: &Named, cx: &App) -> AnyElement {
        let aspects = case_aspects(case);
        let then = case
            .reports
            .iter()
            .rev()
            .find_map(|report| report.profile.clone());
        let now = named.user(case.subject).map(|user| ProfileSnapshot {
            name: aspen_client_core::identity::username(user).to_owned(),
            display_name: user.display_name.clone(),
            icon: user.icon,
            status: user.status.clone(),
            bio: user.bio.clone(),
            pronouns: user.pronouns.clone(),
        });
        let column = |label: String, profile: ProfileSnapshot, aspects: &[ProfileAspect]| {
            v_flex()
                .flex_1()
                .min_w(px(200.))
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.tokens().ink_faint)
                        .child(label),
                )
                .child(snapshot(&profile, aspects, &self.sync, cx))
        };
        h_flex()
            .flex_wrap()
            .items_start()
            .gap_2()
            .children(then.map(|then| column(tr::reports::profile_then(), then, &aspects)))
            .children(now.map(|now| column(tr::reports::profile_now(), now, &[])))
            .into_any_element()
    }

    /// What a resolved case's resolution did, a line for each.
    fn resolution(&self, case: &ReportCase, closer: String, cx: &App) -> Div {
        let at = case.closed_at.map(|at| self.when(at)).unwrap_or_default();
        let mut lines = vec![tr::reports::resolved_by(closer, at)];
        if let Some(done) = &case.resolution {
            lines.extend(done.warning.as_ref().map(tr::reports::did_warn));
            lines.extend(done.ban.as_ref().map(|ban| match &ban.reason {
                Some(reason) => tr::reports::did_ban_reason(reason),
                None => tr::reports::did_ban(),
            }));
            if done.deleted_message == Some(true) {
                lines.push(tr::reports::did_delete());
            }
            if done.cleared_nickname == Some(true) {
                lines.push(tr::reports::did_clear_nickname());
            }
            if let Some(reset) = done.reset.as_ref().filter(|reset| !reset.is_empty()) {
                lines.push(tr::reports::did_reset(aspect_list(reset)));
            }
        }
        let muted = cx.tokens().ink_muted;
        v_flex()
            .gap_0p5()
            .text_sm()
            .children(lines.into_iter().enumerate().map(|(at, line)| {
                spoken::said(
                    SharedString::from(format!("case-done-{}-{at}", case.id)),
                    line,
                )
                .when(at == 0, |line| line.text_color(muted))
                .test_support()
            }))
    }

    /// One case: what was reported, its reports, and what can be done about it, or was.
    fn case_card(
        &mut self,
        case: &ReportCase,
        named: &Named,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if case.kind == ReportKind::Nickname {
            self.read_member(case, cx);
        }
        let tokens = cx.tokens();
        let id = case.id;
        let subject_name = named.name_of(case.subject);
        let kind = kind_label(case.kind);
        let state = self.cases.get(&id);
        let pending = state.is_some_and(|state| state.pending);
        let error = state.and_then(|state| state.error.clone());
        let header = h_flex()
            .flex_wrap()
            .items_center()
            .gap_x_3()
            .gap_y_1()
            .child(tag(kind.clone(), tokens.ink_muted))
            .child(self.person(
                SharedString::from(format!("case-subject-{id}")),
                case.subject,
                named,
                cx,
            ))
            .when(case.subject_banned, |header| {
                header.child(tag(tr::reports::banned_tag(), tokens.danger))
            })
            .child(div().flex_1())
            .child(
                div()
                    .min_w_0()
                    .text_xs()
                    .text_color(tokens.ink_muted)
                    .child(format!(
                        "{} · {}",
                        tr::reports::report_count(case.report_count),
                        tr::reports::last_reported(self.when(case.last_reported_at))
                    )),
            );
        let body = match case.kind {
            ReportKind::Message => match case.message.and_then(|message| named.message(message)) {
                None => div()
                    .text_sm()
                    .italic()
                    .text_color(tokens.ink_faint)
                    .child(tr::reports::embed_deleted())
                    .into_any_element(),
                Some(kept) => {
                    let channel = named.channel(kept.message.channel_id);
                    let community = channel.and_then(|channel| channel.community);
                    let dm = channel.is_some_and(|channel| channel.community.is_none());
                    let shown = state.is_some_and(|state| state.around.is_some());
                    let around = state
                        .and_then(|state| state.around.as_ref())
                        .map(|around| self.around(id, kept.message.id, dm, around, cx));
                    v_flex()
                        .gap_1()
                        .children(named.place(kept).map(|place| hint(place, cx).text_xs()))
                        .child(self.reviewed(kept, community, false, cx))
                        .children(self.removed_attachments(kept, cx))
                        .child(
                            h_flex().child(
                                Button::new(SharedString::from(format!("case-context-{id}")))
                                    .link()
                                    .small()
                                    .label(if shown {
                                        tr::reports::hide_context()
                                    } else {
                                        tr::reports::show_context()
                                    })
                                    .on_click(cx.listener(move |reports, _, _, cx| {
                                        reports.toggle_around(id, cx)
                                    })),
                            ),
                        )
                        .children(around)
                        .into_any_element()
                }
            },
            ReportKind::Nickname => self.nickname_case(case, named, cx),
            ReportKind::Profile | ReportKind::Unrecognized => self.profile_case(case, named, cx),
        };
        let reports: Vec<AnyElement> = case
            .reports
            .iter()
            .map(|report| {
                let category = named.category(report.category);
                v_flex()
                    .gap_0p5()
                    .text_sm()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x_2()
                            .child(self.person(
                                SharedString::from(format!("reporter-{}", report.id)),
                                report.reporter,
                                named,
                                cx,
                            ))
                            .child(
                                div()
                                    .px_1p5()
                                    .rounded_sm()
                                    .bg(tokens.surface_sunken)
                                    .text_xs()
                                    .child(category),
                            )
                            .when(!report.aspects.is_empty(), |line| {
                                line.child(
                                    div()
                                        .text_xs()
                                        .text_color(tokens.danger)
                                        .child(aspect_list(&report.aspects)),
                                )
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(tokens.ink_faint)
                                    .child(self.when(report.created_at)),
                            ),
                    )
                    .children(report.explanation.clone().map(|explanation| {
                        div()
                            .whitespace_normal()
                            .text_color(tokens.ink_muted)
                            .child(explanation)
                    }))
                    .into_any_element()
            })
            .collect();
        let earlier = (case.report_count as usize > case.reports.len()).then(|| {
            hint(
                tr::reports::earlier_reports(case.report_count as usize - case.reports.len()),
                cx,
            )
            .text_xs()
        });
        let closer = case
            .closed_by
            .map(|closer| named.name_of(closer))
            .unwrap_or_else(tr::unknown_user);
        let closed_at = case.closed_at.map(|at| self.when(at)).unwrap_or_default();
        let footer = h_flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(tokens.line)
            .when(case.status == ReportStatus::Resolved, |footer| {
                footer.child(self.resolution(case, closer.clone(), cx))
            })
            .when(case.status == ReportStatus::Dismissed, |footer| {
                footer.child(hint(tr::reports::dismissed_by(&closer, &closed_at), cx))
            })
            .when(
                case.status != ReportStatus::Resolved && !case.may_act,
                |footer| footer.child(hint(tr::reports::not_yours(), cx)),
            )
            .when(
                case.status == ReportStatus::Open && case.may_act,
                |footer| {
                    let shown = case.clone();
                    footer
                        .child(
                            Button::new(SharedString::from(format!("case-act-{id}")))
                                .primary()
                                .label(tr::reports::take_action())
                                .on_click(cx.listener(move |reports, _, window, cx| {
                                    reports.open_resolve(&shown, window, cx)
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("case-dismiss-{id}")))
                                .outline()
                                .label(tr::reports::dismiss())
                                .disabled(pending)
                                .on_click(cx.listener(move |reports, _, window, cx| {
                                    reports.set_dismissed(id, true, window, cx)
                                })),
                        )
                },
            )
            .when(
                case.status == ReportStatus::Dismissed && case.may_act,
                |footer| {
                    footer.child(div().flex_1()).child(
                        Button::new(SharedString::from(format!("case-restore-{id}")))
                            .outline()
                            .label(tr::reports::restore())
                            .disabled(pending)
                            .on_click(cx.listener(move |reports, _, window, cx| {
                                reports.set_dismissed(id, false, window, cx)
                            })),
                    )
                },
            )
            .children(failed(
                SharedString::from(format!("case-failed-{id}")),
                error,
                cx,
            ));
        v_flex()
            .id(SharedString::from(format!("case-{id}")))
            .role(Role::Article)
            .aria_label(tr::reports::case_heading(&kind, &subject_name))
            .test_support()
            .gap_3()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(tokens.line)
            .bg(tokens.surface)
            .child(header)
            .child(body)
            .child(
                v_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(tokens.line)
                    .children(reports)
                    .children(earlier),
            )
            .child(footer)
            .into_any_element()
    }
}

impl Render for Reports {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let statuses = h_flex()
            .id("admin-reports-statuses")
            .role(Role::Group)
            .aria_label(tr::reports::tabs())
            .flex_wrap()
            .gap_1()
            .children(STATUSES.iter().map(|status| {
                let status = *status;
                Button::new(SharedString::from(format!("admin-reports-{status:?}")))
                    .outline()
                    .small()
                    .px_3()
                    .when(self.status != status, |button| {
                        button.text_color(cx.tokens().ink_muted)
                    })
                    .label(status_label(status, self.counts.as_ref()))
                    .toggled(self.status == status)
                    .on_click(cx.listener(move |reports, _, _, cx| reports.choose(status, cx)))
            }));
        let failure = self.error.clone().map(|error| {
            let reports = cx.entity().downgrade();
            read_failed(
                ID,
                error,
                move |_, cx| {
                    let _ = reports.update(cx, |reports, cx| reports.reload(cx));
                },
                cx,
            )
        });
        let list = self.list.take();
        let cases: Vec<AnyElement> = match &list {
            None if self.error.is_none() => vec![
                waiting::blocks("admin-reports-loading", tr::loading(), &[128., 128.])
                    .into_any_element(),
            ],
            None => Vec::new(),
            Some(list) if list.cases.is_empty() => {
                vec![note("admin-reports-none", none_label(self.status), cx)]
            }
            Some(list) => {
                let named = Named { list };
                list.cases
                    .iter()
                    .map(|case| self.case_card(case, &named, cx))
                    .collect()
            }
        };
        let more = list.as_ref().is_some_and(|list| list.next_cursor.is_some());
        self.list = list;
        section(ID, tr::reports::title(), Some(tr::reports::hint()), cx)
            .child(statuses)
            .children(failure)
            .child(v_flex().gap_3().children(cases))
            .when(more, |section| {
                section.child(
                    h_flex().child(
                        Button::new("admin-reports-more")
                            .outline()
                            .label(tr::reports::show_more())
                            .on_click(cx.listener(|reports, _, _, cx| {
                                reports.pages += 1;
                                reports.reload(cx);
                            })),
                    ),
                )
            })
    }
}

/// What a reviewer does about an open case (`ResolveDialog.tsx`), any of: a warning in their own
/// words, sent from them; for a holder of Remove content, deleting the reported message,
/// clearing the reported nickname, or resetting the reported aspects of a profile of this
/// deployment's; and for a holder of Ban users, a ban from the deployment. Each is offered only
/// to those who may take it. Done, the case is resolved for good.
pub struct Resolve {
    sync: Sync,
    case: ReportCaseId,
    kind: ReportKind,
    subject: Option<User>,
    warn: bool,
    warning: Entity<TextareaState>,
    remove: bool,
    clear_nickname: bool,
    reset: bool,
    resetting: Vec<ProfileAspect>,
    ban: bool,
    with_owner: bool,
    fields: Entity<BanFields>,
    pending: bool,
    error: Option<String>,
    reports: WeakEntity<Reports>,
    _warning: Subscription,
}

impl Resolve {
    #[allow(clippy::too_many_arguments)]
    fn new(
        sync: Sync,
        case: ReportCaseId,
        kind: ReportKind,
        subject: Option<User>,
        aspects: Vec<ProfileAspect>,
        reports: WeakEntity<Reports>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let max = sync
            .client()
            .known_limits()
            .map(|limits| limits.report_warning_chars as usize);
        let warning = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 8));
        let watch = cx.subscribe_in(&warning, window, move |_, input, event, window, cx| {
            if let InputEvent::Change = event {
                keep_within(input, max, window, cx);
                cx.notify();
            }
        });
        let removing = held(&sync).contains(&DeploymentPermission::RemoveContent);
        let fields = cx.new(|cx| {
            BanFields::new(&sync, Default::default(), removing, window, cx).for_deployment()
        });
        Resolve {
            sync,
            case,
            kind,
            subject,
            warn: false,
            warning,
            remove: false,
            clear_nickname: false,
            reset: false,
            resetting: aspects,
            ban: false,
            with_owner: false,
            fields,
            pending: false,
            error: None,
            reports,
            _warning: watch,
        }
    }

    fn may(&self, permission: DeploymentPermission) -> bool {
        held(&self.sync).contains(&permission)
    }

    fn warning_text(&self, cx: &App) -> String {
        self.warning.read(cx).value().trim().to_owned()
    }

    /// Whether anything is chosen that resolving would do.
    fn chosen(&self, cx: &App) -> bool {
        (self.warn && !self.warning_text(cx).is_empty())
            || self.ban
            || self.remove
            || self.clear_nickname
            || (self.reset && !self.resetting.is_empty())
    }

    fn resolve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.chosen(cx) || self.pending {
            return;
        }
        let removing = self.may(DeploymentPermission::RemoveContent);
        let ban = if self.ban {
            let Some(terms) = self
                .fields
                .read(cx)
                .choice(cx)
                .terms::<UserBanRequestReason>(removing)
            else {
                return;
            };
            let bot = self.subject.as_ref().is_some_and(|subject| subject.bot);
            Some(UserBanRequest {
                reason: terms.reason,
                duration_seconds: terms.duration_seconds,
                delete_messages_seconds: terms.delete_messages_seconds,
                with_owner: Some(bot && self.with_owner),
            })
        } else {
            None
        };
        let request = ReportResolutionRequest {
            warn: self.warn.then(|| self.warning_text(cx)),
            ban,
            delete_message: Some(self.remove),
            clear_nickname: Some(self.clear_nickname),
            reset: Some(if self.reset {
                self.resetting.clone()
            } else {
                Vec::new()
            }),
        };
        self.pending = true;
        self.error = None;
        let (sync, case) = (self.sync.clone(), self.case);
        cx.spawn_in(window, async move |dialog, cx| {
            let done = sync.resolve_report_case(case, &request).await;
            let _ = dialog.update_in(cx, |dialog, window, cx| match done {
                Ok(()) => {
                    window.close_dialog(cx);
                    window.push_notification(
                        Notification::new().message(tr::reports::resolved_toast()),
                        cx,
                    );
                    let _ = dialog.reports.update(cx, |reports, cx| reports.reload(cx));
                }
                Err(error) => {
                    dialog.pending = false;
                    dialog.error = Some(failure_text(&error, dialog.sync.client().base_url()));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// A choice with what it does beneath it.
    fn choice(
        id: &'static str,
        label: String,
        hint_text: String,
        checked: bool,
        disabled: bool,
        set: impl Fn(&mut Self, bool) + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        v_flex()
            .gap_1()
            .child(
                Checkbox::new(id)
                    .label(label)
                    .checked(checked)
                    .disabled(disabled)
                    .on_click(cx.listener(move |dialog, checked: &bool, _, cx| {
                        set(dialog, *checked);
                        cx.notify();
                    })),
            )
            .child(hint(hint_text, cx).pl(px(24.)))
    }
}

impl Render for Resolve {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let removing = self.may(DeploymentPermission::RemoveContent);
        let banning = self.may(DeploymentPermission::BanUsers);
        let foreign = self
            .subject
            .as_ref()
            .is_some_and(|subject| subject.home_domain.is_some());
        let bot = self.subject.as_ref().is_some_and(|subject| subject.bot);
        let warn = Self::choice(
            "resolve-warn",
            tr::reports::warn(),
            tr::reports::warn_hint(),
            self.warn,
            false,
            |dialog, on| dialog.warn = on,
            cx,
        )
        .when(self.warn, |choice| {
            choice.child(
                v_flex()
                    .pl(px(24.))
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr::reports::warn_text_label()),
                    )
                    .child(Textarea::new(&self.warning).aria_label(tr::reports::warn_text_label())),
            )
        });
        let remove = (self.kind == ReportKind::Message && removing).then(|| {
            Self::choice(
                "resolve-delete",
                tr::reports::delete_message(),
                tr::reports::delete_message_hint(),
                self.remove,
                false,
                |dialog, on| dialog.remove = on,
                cx,
            )
        });
        let clear = (self.kind == ReportKind::Nickname && removing).then(|| {
            Self::choice(
                "resolve-clear-nickname",
                tr::reports::clear_nickname(),
                tr::reports::clear_nickname_hint(),
                self.clear_nickname,
                false,
                |dialog, on| dialog.clear_nickname = on,
                cx,
            )
        });
        let reset = (self.kind == ReportKind::Profile && removing).then(|| {
            let aspects = self.reset.then(|| {
                h_flex().pl(px(24.)).flex_wrap().gap_3().children(
                    ProfileAspect::VARIANTS
                        .iter()
                        .filter(|aspect| **aspect != ProfileAspect::Unrecognized)
                        .map(|aspect| {
                            let aspect = *aspect;
                            Checkbox::new(SharedString::from(format!("resolve-aspect-{aspect:?}")))
                                .label(aspect_list(&[aspect]))
                                .checked(self.resetting.contains(&aspect))
                                .on_click(cx.listener(move |dialog, checked: &bool, _, cx| {
                                    dialog.resetting.retain(|each| *each != aspect);
                                    if *checked {
                                        dialog.resetting.push(aspect);
                                    }
                                    cx.notify();
                                }))
                        }),
                )
            });
            Self::choice(
                "resolve-reset",
                tr::reports::reset(),
                if foreign {
                    tr::reports::reset_foreign()
                } else {
                    tr::reports::reset_hint()
                },
                self.reset,
                foreign,
                |dialog, on| dialog.reset = on,
                cx,
            )
            .children(aspects)
        });
        let ban = banning.then(|| {
            Self::choice(
                "resolve-ban",
                tr::reports::ban(),
                tr::reports::ban_hint(),
                self.ban,
                false,
                |dialog, on| dialog.ban = on,
                cx,
            )
            .when(self.ban, |choice| {
                choice.child(
                    v_flex()
                        .pl(px(24.))
                        .gap_3()
                        .child(self.fields.clone())
                        .when(bot, |fields| {
                            fields.child(Self::choice(
                                "resolve-ban-with-owner",
                                tr::deployments::ban_with_owner(),
                                tr::deployments::ban_with_owner_hint(),
                                self.with_owner,
                                false,
                                |dialog, on| dialog.with_owner = on,
                                cx,
                            ))
                        }),
                )
            })
        });
        let chosen = self.chosen(cx);
        v_flex()
            .gap_3()
            .child(hint(tr::reports::resolve_hint(), cx))
            .child(warn)
            .children(remove)
            .children(clear)
            .children(reset)
            .children(ban)
            .children(failed("resolve-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("resolve-confirm")
                        .primary()
                        .large()
                        .label(if self.pending {
                            tr::reports::resolving()
                        } else {
                            tr::reports::resolve()
                        })
                        .disabled(!chosen || self.pending)
                        .on_click(cx.listener(|dialog, _, window, cx| dialog.resolve(window, cx))),
                ),
            )
    }
}
