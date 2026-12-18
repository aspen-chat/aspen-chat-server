//! Banning from a community (`BanDialog.tsx`, `BanFields.tsx`, `StandingBan.tsx`,
//! `BulkBanDialog.tsx`): one member, with the ban already standing on them shown above what
//! would replace it, or many at once by when they joined, which the dashboard's users directory
//! also offers for the whole deployment. A ban's reason, length, and, for a banner who also holds
//! Manage messages (Remove content, from the deployment), how far back the person's messages go
//! with it, are the fields both share ([`BanFields`]).

use super::{failed, hint, labelled};
use crate::date_field::{DateField, DateFieldEvent};
use crate::dialogs::{self, Enter};
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::named_menu::NamedDropdownMenu as _;
use crate::replies::person_name;
use crate::schedule_form::offset_of;
use crate::waiting;
use aspen_client_api::{
    CommunityBanRequestReason, CommunityBulkBanRequestReason, DeploymentBulkBanRequestReason,
};
use aspen_client_core::community_settings::{
    BanChoice, BanLength, BulkBanFrom, BulkBanPreview, BulkBanSpan, BulkBanWindow, DeleteWindow,
    skip_text,
};
use aspen_client_core::composer::schedule::{local_date_time, moment_of};
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::net::Runtime as _;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::bulk_ban::BulkBanStatus;
use aspen_wire::deployment::DeploymentPermission;
use aspen_wire::message_enum::CommunityBan;
use aspen_wire::permissions::Permissions;
use aspen_wire::{BulkBanId, CommunityId, UserId};
use futures::FutureExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Icon as KitIcon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::*;
use std::collections::HashSet;
use std::rc::Rc;

/// Whether the caller may delete a banned member's messages with the ban.
fn may_delete(sync: &Sync, community: CommunityId) -> bool {
    sync.store()
        .access(community)
        .is_some_and(|access| access.has(Permissions::MANAGE_MESSAGES))
}

/// Whether the caller may delete the messages of those a bulk ban from `from` bans: Manage
/// messages in a community, Remove content across the deployment.
fn may_delete_from(sync: &Sync, from: BulkBanFrom) -> bool {
    match from {
        BulkBanFrom::Community(community) => may_delete(sync, community),
        BulkBanFrom::Deployment => sync
            .store()
            .deployment_permissions()
            .any(|held| held == DeploymentPermission::RemoveContent),
    }
}

fn length_name(length: BanLength) -> String {
    match length {
        BanLength::Forever => tr::members::ban_durations::forever(),
        BanLength::Hour => tr::members::ban_durations::hour(),
        BanLength::Day => tr::members::ban_durations::day(),
        BanLength::Week => tr::members::ban_durations::week(),
        BanLength::Month => tr::members::ban_durations::month(),
    }
}

fn window_name(window: DeleteWindow) -> String {
    match window {
        DeleteWindow::None => tr::members::ban_delete_options::none(),
        DeleteWindow::Hour => tr::members::ban_delete_options::hour(),
        DeleteWindow::Day => tr::members::ban_delete_options::day(),
    }
}

/// A moment the server stamped, in milliseconds, as the reader's clock and language write it.
pub(crate) fn when(io: &Io, at_ms: i64) -> String {
    i18n::date_time(io.local_time(at_ms))
}

/// A ban's end and reason, as the banned list and a standing ban show them; `until_ms` is in
/// milliseconds.
pub fn ban_terms_line(io: &Io, until_ms: Option<i64>, reason: Option<&str>) -> String {
    let until = match until_ms {
        None => tr::members::banned_forever(),
        Some(until) => tr::members::banned_until(when(io, until)),
    };
    let reason = match reason {
        None => tr::members::banned_no_reason(),
        Some(reason) => tr::members::banned_reason(reason),
    };
    format!("{until} · {reason}")
}

/// A ban's reason, how long it lasts, and, where the banner may delete messages, how far back
/// the person's go with it. The reason cannot be typed past the deployment's limit.
pub struct BanFields {
    reason: Entity<InputState>,
    length: BanLength,
    window: DeleteWindow,
    may_delete: bool,
    /// What the reason's help and the deletion's label say: a community's ban speaks of its
    /// members, a ban from the deployment of everyone's messages everywhere.
    reason_hint: String,
    delete_label: String,
}

impl BanFields {
    pub(crate) fn new(
        sync: &Sync,
        initial: BanChoice,
        may_delete: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let limit = sync
            .client()
            .known_limits()
            .map(|limits| limits.ban_reason_chars as usize);
        let reason = cx.new(|cx| {
            InputState::new(window, cx)
                .validate(move |text, _| limit.is_none_or(|limit| text.chars().count() <= limit))
        });
        reason.update(cx, |input, cx| input.set_value(initial.reason, window, cx));
        BanFields {
            reason,
            length: initial.length,
            window: initial.window,
            may_delete,
            reason_hint: tr::members::ban_reason_hint(),
            delete_label: tr::members::ban_delete_label(),
        }
    }

    /// The fields worded as a ban from the deployment's (`UserBanDialog`).
    pub(crate) fn for_deployment(mut self) -> Self {
        self.reason_hint = tr::deployments::ban_reason_hint();
        self.delete_label = tr::deployments::ban_delete_label();
        self
    }

    /// The fields worded as the ban of a community's members its takedown asks for
    /// (`CommunityBanDialog`).
    pub(crate) fn for_members(mut self) -> Self {
        self.reason_hint = tr::admin::ban_members_reason_hint();
        self.delete_label = tr::admin::ban_members_delete_label();
        self
    }

    pub(crate) fn choice(&self, cx: &App) -> BanChoice {
        BanChoice {
            reason: self.reason.read(cx).value().to_string(),
            length: self.length,
            window: self.window,
        }
    }

    /// A dropdown of `all`, showing `current`, setting the field `set` names.
    fn dropdown<T: Copy + PartialEq + 'static>(
        id: &'static str,
        label: String,
        current: T,
        all: &'static [T],
        name: fn(T) -> String,
        set: fn(&mut BanFields, T),
        cx: &mut Context<Self>,
    ) -> Div {
        let fields = cx.entity().downgrade();
        let button = Button::new(id)
            .outline()
            .label(name(current))
            .icon(KitIcon::new(Icon::CaretDown).small())
            .accessibility_label(label.clone())
            .named_menu(label.clone(), move |menu, _, _| {
                all.iter().fold(menu, |menu, choice| {
                    let (fields, choice) = (fields.clone(), *choice);
                    menu.item(
                        PopupMenuItem::new(name(choice))
                            .checked(choice == current)
                            .on_click(move |_, _, cx| {
                                let _ = fields.update(cx, |fields, cx| {
                                    set(fields, choice);
                                    cx.notify();
                                });
                            }),
                    )
                })
            });
        labelled(label.into(), button)
    }
}

impl Render for BanFields {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let length = Self::dropdown(
            "ban-length",
            tr::members::ban_duration_label(),
            self.length,
            &BanLength::ALL,
            length_name,
            |fields, length| fields.length = length,
            cx,
        );
        let deleting = self.may_delete.then(|| {
            Self::dropdown(
                "ban-delete",
                self.delete_label.clone(),
                self.window,
                &DeleteWindow::ALL,
                window_name,
                |fields, window| fields.window = window,
                cx,
            )
        });
        v_flex()
            .gap_3()
            .child(
                labelled(
                    tr::members::ban_reason_label().into(),
                    Input::new(&self.reason).aria_label(tr::members::ban_reason_label()),
                )
                .child(hint(self.reason_hint.clone(), cx)),
            )
            .child(length)
            .children(deleting)
    }
}

/// Bans one member: a reason they are shown when they try to come back, how long for, and how
/// far back their messages go with it, which the opener may choose ahead. A ban already standing
/// on them is shown, and banning again replaces it. Done, it says so in a toast and closes.
pub struct BanDialog {
    sync: Sync,
    io: Io,
    community: CommunityId,
    user: UserId,
    name: String,
    fields: Entity<BanFields>,
    standing: Option<CommunityBan>,
    pending: bool,
    error: Option<String>,
    _standing: Task<()>,
}

impl BanDialog {
    #[allow(clippy::too_many_arguments)]
    fn new(
        sync: Sync,
        io: Io,
        community: CommunityId,
        user: UserId,
        name: String,
        initial: BanChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let deleting = may_delete(&sync, community);
        let fields = cx.new(|cx| BanFields::new(&sync, initial, deleting, window, cx));
        let reader = sync.clone();
        let standing = cx.spawn(async move |dialog, cx| {
            let read = reader.standing_ban(community, user).await;
            let _ = dialog.update(cx, |dialog, cx| {
                match read {
                    Ok(standing) => dialog.standing = standing,
                    Err(error) => {
                        dialog.error = Some(failure_text(&error, dialog.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        });
        BanDialog {
            sync,
            io,
            community,
            user,
            name,
            fields,
            standing: None,
            pending: false,
            error: None,
            _standing: standing,
        }
    }

    fn ban(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let deleting = may_delete(&self.sync, self.community);
        let Some(terms) = self
            .fields
            .read(cx)
            .choice(cx)
            .terms::<CommunityBanRequestReason>(deleting)
        else {
            return;
        };
        self.pending = true;
        self.error = None;
        let (sync, community, user) = (self.sync.clone(), self.community, self.user);
        cx.spawn_in(window, async move |dialog, cx| {
            let done = sync.ban_member(community, user, terms).await;
            let _ = dialog.update_in(cx, |dialog, window, cx| match done {
                Ok(deleted) => {
                    let said = if deleted > 0 {
                        tr::members::banned_and_deleted(&dialog.name, deleted)
                    } else {
                        tr::members::banned(&dialog.name)
                    };
                    window.close_dialog(cx);
                    window.push_notification(Notification::new().message(said), cx);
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

    fn standing(&self, cx: &App) -> Option<Div> {
        let ban = self.standing.as_ref()?;
        let theme = cx.theme();
        let set = when(&self.io, ban.banned_at.timestamp_millis());
        let by = ban
            .banned_by
            .and_then(|banner| person_name(banner, Some(self.community), &self.sync.store()));
        let said = match by {
            Some(banner) => tr::members::standing_ban_by(set, banner),
            None => tr::members::standing_ban(set),
        };
        Some(
            v_flex()
                .gap_1()
                .px_3()
                .py_2()
                .rounded_md()
                .border_1()
                .border_color(theme.danger.opacity(0.4))
                .text_sm()
                .child(said)
                .child(hint(
                    ban_terms_line(
                        &self.io,
                        ban.until.map(|until| until.timestamp_millis()),
                        ban.reason.as_deref(),
                    ),
                    cx,
                ))
                .child(hint(tr::members::standing_ban_replace(), cx)),
        )
    }
}

impl Render for BanDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let community = self
            .sync
            .store()
            .community(self.community)
            .map(|community| community.name.clone())
            .unwrap_or_default();
        let label = match (self.standing.is_some(), self.pending) {
            (true, true) => tr::members::replacing_ban(),
            (true, false) => tr::members::replace_ban(),
            (false, true) => tr::members::banning(),
            (false, false) => tr::members::ban_now(),
        };
        v_flex()
            .gap_3()
            .child(hint(tr::members::ban_hint(community), cx))
            .children(self.standing(cx))
            .child(self.fields.clone())
            .children(failed("ban-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("ban-confirm")
                        .danger()
                        .label(label)
                        .disabled(self.pending)
                        .on_click(cx.listener(|dialog, _, window, cx| dialog.ban(window, cx))),
                ),
            )
    }
}

/// Opens the ban of `user` from `community`, its fields first set to `initial`.
#[allow(clippy::too_many_arguments)]
pub fn open_ban(
    sync: &Sync,
    io: &Io,
    community: CommunityId,
    user: UserId,
    name: String,
    initial: BanChoice,
    window: &mut Window,
    cx: &mut App,
) {
    let title = tr::members::ban_heading(&name);
    let (sync, io) = (sync.clone(), io.clone());
    let dialog = cx.new(|cx| BanDialog::new(sync, io, community, user, name, initial, window, cx));
    dialogs::open(window, cx, Enter::Nothing, move |dialog_box, _, _| {
        dialog_box
            .title(title.clone())
            .w(px(520.))
            .child(dialog.clone())
    });
}

enum Step {
    Window,
    Preview(BulkBanPreview),
    Running(BulkBanId),
}

/// The window chosen: one offered outright, or two times typed (`custom`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum WindowChoice {
    Last(BulkBanWindow),
    Custom,
}

impl WindowChoice {
    const ALL: [WindowChoice; 6] = [
        WindowChoice::Last(BulkBanWindow::Minutes15),
        WindowChoice::Last(BulkBanWindow::Hour),
        WindowChoice::Last(BulkBanWindow::Hours6),
        WindowChoice::Last(BulkBanWindow::Day),
        WindowChoice::Last(BulkBanWindow::Week),
        WindowChoice::Custom,
    ];

    fn name(self) -> String {
        match self {
            WindowChoice::Last(window) => window.name(),
            WindowChoice::Custom => tr::bulk_ban::windows::custom(),
        }
    }
}

/// Told once a bulk ban the dialog started has ended, for a list that does not follow bans by
/// events (the dashboard's users directory).
pub type OnEnded = Rc<dyn Fn(&mut Window, &mut App)>;

/// Bans many at once by when they joined, from a community (for holders of Ban members) or from
/// the deployment (for holders of Ban users): a window of join times, then whom it picks, each
/// with why a ban would pass them over, where any of them can be left out, with the ban's
/// fields, and then how far the ban has come, which its events tell this device as the server's
/// job bans them.
pub struct BulkBanDialog {
    sync: Sync,
    io: Io,
    from: BulkBanFrom,
    step: Step,
    window: WindowChoice,
    /// A custom window's first time and its end, on the reader's clock; the end may be empty.
    starts: Entity<DateField>,
    ends: Entity<DateField>,
    left_out: HashSet<UserId>,
    fields: Entity<BanFields>,
    busy: bool,
    error: Option<String>,
    on_ended: Option<OnEnded>,
    /// Whether `on_ended` was told of the ban shown.
    told_ended: bool,
    _typed: Vec<Subscription>,
}

impl BulkBanDialog {
    fn new(
        sync: Sync,
        io: Io,
        from: BulkBanFrom,
        on_ended: Option<OnEnded>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let deleting = may_delete_from(&sync, from);
        let fields = cx.new(|cx| {
            let fields = BanFields::new(&sync, BanChoice::default(), deleting, window, cx);
            match from {
                BulkBanFrom::Community(_) => fields,
                BulkBanFrom::Deployment => fields.for_deployment(),
            }
        });
        let now = local_date_time(io.now_ms(), &offset_of(&io));
        let starts = cx.new(|cx| DateField::new(tr::bulk_ban::from_label(), None, now, cx));
        let ends = cx.new(|cx| DateField::new(tr::bulk_ban::until_label(), None, now, cx));
        let typed = [&starts, &ends]
            .into_iter()
            .map(|field| {
                cx.subscribe(field, |dialog, _, event, cx| match event {
                    DateFieldEvent::Change => {
                        dialog.error = None;
                        cx.notify();
                    }
                })
            })
            .collect();
        BulkBanDialog {
            sync,
            io,
            from,
            step: Step::Window,
            window: WindowChoice::Last(BulkBanWindow::default()),
            starts,
            ends,
            left_out: HashSet::new(),
            fields,
            busy: false,
            error: None,
            on_ended,
            told_ended: false,
            _typed: typed,
        }
    }

    /// The window chosen, or `None` while a custom one lacks its first time.
    fn span(&self, cx: &App) -> Option<BulkBanSpan> {
        match self.window {
            WindowChoice::Last(window) => Some(BulkBanSpan::Last(window)),
            WindowChoice::Custom => {
                let offset = offset_of(&self.io);
                let moment = |field: &Entity<DateField>| {
                    field
                        .read(cx)
                        .value()
                        .map(|local| moment_of(local, &offset))
                };
                Some(BulkBanSpan::Between {
                    from_ms: moment(&self.starts)?,
                    until_ms: moment(&self.ends),
                })
            }
        }
    }

    /// Reads whom the window picks.
    fn preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(span) = self.span(cx) else {
            return;
        };
        if self.busy {
            return;
        }
        if span.backwards() {
            self.error = Some(tr::bulk_ban::window_backwards());
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        let (sync, from) = (self.sync.clone(), self.from);
        cx.spawn_in(window, async move |dialog, cx| {
            let read = sync.bulk_ban_preview(from, span).await;
            let _ = dialog.update(cx, |dialog, cx| {
                dialog.busy = false;
                match read {
                    Ok(preview) => {
                        dialog.left_out.clear();
                        dialog.step = Step::Preview(preview);
                    }
                    Err(error) => {
                        dialog.error = Some(failure_text(&error, dialog.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn picked(&self, preview: &BulkBanPreview) -> Vec<UserId> {
        preview
            .bannable()
            .filter(|user| !self.left_out.contains(user))
            .collect()
    }

    fn ban(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Step::Preview(preview) = &self.step else {
            return;
        };
        let users = self.picked(preview);
        if self.busy || users.is_empty() {
            return;
        }
        let deleting = may_delete_from(&self.sync, self.from);
        let choice = self.fields.read(cx).choice(cx);
        let sync = self.sync.clone();
        let begin = match self.from {
            BulkBanFrom::Community(community) => {
                let Some(terms) = choice.terms::<CommunityBulkBanRequestReason>(deleting) else {
                    return;
                };
                async move { sync.bulk_ban(community, users, terms).await }.boxed_local()
            }
            BulkBanFrom::Deployment => {
                let Some(terms) = choice.terms::<DeploymentBulkBanRequestReason>(deleting) else {
                    return;
                };
                async move { sync.bulk_ban_from_deployment(users, terms).await }.boxed_local()
            }
        };
        self.busy = true;
        self.error = None;
        cx.spawn_in(window, async move |dialog, cx| {
            let begun = begin.await;
            let _ = dialog.update(cx, |dialog, cx| {
                dialog.busy = false;
                match begun {
                    Ok(begun) => dialog.step = Step::Running(begun.id),
                    Err(error) => {
                        dialog.error = Some(failure_text(&error, dialog.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn window_step(&self, cx: &mut Context<Self>) -> Div {
        let about = match self.from {
            BulkBanFrom::Community(community) => {
                let name = self
                    .sync
                    .store()
                    .community(community)
                    .map(|community| community.name.clone())
                    .unwrap_or_default();
                tr::bulk_ban::community_hint(name)
            }
            BulkBanFrom::Deployment => tr::bulk_ban::deployment_hint(),
        };
        let selected = WindowChoice::ALL
            .iter()
            .position(|choice| *choice == self.window);
        let custom = self.window == WindowChoice::Custom;
        // Typed on the reader's own clock; each names an instant, which is what is sent.
        let times = custom.then(|| {
            h_flex()
                .gap_3()
                .flex_wrap()
                .items_start()
                .child(labelled(
                    tr::bulk_ban::from_label().into(),
                    self.starts.clone(),
                ))
                .child(
                    v_flex()
                        .gap_1()
                        .child(labelled(
                            tr::bulk_ban::until_label().into(),
                            self.ends.clone(),
                        ))
                        .child(hint(tr::bulk_ban::until_hint(), cx)),
                )
        });
        let ready = !custom || self.starts.read(cx).value().is_some();
        v_flex()
            .gap_3()
            .child(hint(about, cx))
            .child(labelled(
                tr::bulk_ban::window_label().into(),
                RadioGroup::vertical("bulk-ban-window")
                    .children(WindowChoice::ALL.iter().enumerate().map(|(at, choice)| {
                        Radio::new(("bulk-ban-window", at)).label(choice.name())
                    }))
                    .selected_index(selected)
                    .on_click(cx.listener(|dialog, at: &usize, window, cx| {
                        if let Some(choice) = WindowChoice::ALL.get(*at) {
                            dialog.window = *choice;
                            dialog.error = None;
                            if *choice == WindowChoice::Custom {
                                dialog
                                    .starts
                                    .update(cx, |field, cx| field.focus(window, cx));
                            }
                            cx.notify();
                        }
                    })),
            ))
            .children(times)
            .children(failed("bulk-ban-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("bulk-ban-preview")
                        .outline()
                        .label(if self.busy {
                            tr::bulk_ban::reading()
                        } else {
                            tr::bulk_ban::preview()
                        })
                        .disabled(self.busy || !ready)
                        .on_click(cx.listener(|dialog, _, window, cx| dialog.preview(window, cx))),
                ),
            )
    }

    fn preview_step(&self, preview: &BulkBanPreview, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let picked = self.picked(preview);
        let back = Button::new("bulk-ban-back")
            .ghost()
            .small()
            .icon(Icon::ArrowLeft.along_text())
            .accessibility_label(tr::back())
            .on_click(cx.listener(|dialog, _, _, cx| {
                dialog.step = Step::Window;
                dialog.error = None;
                cx.notify();
            }));
        let body = if preview.rows.is_empty() {
            v_flex().child(hint(tr::bulk_ban::none(), cx))
        } else {
            let store = self.sync.store();
            let community = match self.from {
                BulkBanFrom::Community(community) => Some(community),
                BulkBanFrom::Deployment => None,
            };
            let rows = preview.rows.iter().enumerate().map(|(at, row)| {
                let user = row.user;
                let name = person_name(user, community, &store).unwrap_or_default();
                let mut about =
                    tr::bulk_ban::joined(when(&self.io, row.joined_at.timestamp_millis()));
                if let Some(skip) = row.skip {
                    about = format!("{about} · {}", tr::bulk_ban::skipped(skip_text(skip)));
                }
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(
                        Checkbox::new(("bulk-ban-candidate", at))
                            .label(name)
                            .checked(row.skip.is_none() && !self.left_out.contains(&user))
                            .disabled(row.skip.is_some())
                            .on_click(cx.listener(move |dialog, picked: &bool, _, cx| {
                                if *picked {
                                    dialog.left_out.remove(&user);
                                } else {
                                    dialog.left_out.insert(user);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(about),
                    )
            });
            let bannable: Vec<UserId> = preview.bannable().collect();
            v_flex()
                .gap_3()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .id("bulk-ban-picked")
                                .role(gpui_kit::Role::Status)
                                .flex_1()
                                .text_sm()
                                .child(tr::bulk_ban::picked(picked.len(), preview.rows.len())),
                        )
                        .child(
                            Button::new("bulk-ban-all")
                                .outline()
                                .small()
                                .label(tr::bulk_ban::pick_all())
                                .on_click(cx.listener(|dialog, _, _, cx| {
                                    dialog.left_out.clear();
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("bulk-ban-none")
                                .outline()
                                .small()
                                .label(tr::bulk_ban::pick_none())
                                .on_click(cx.listener(move |dialog, _, _, cx| {
                                    dialog.left_out = bannable.iter().copied().collect();
                                    cx.notify();
                                })),
                        ),
                )
                .children(
                    preview
                        .truncated
                        .then(|| hint(tr::bulk_ban::truncated(preview.max), cx)),
                )
                .child(
                    v_flex()
                        .id("bulk-ban-candidates")
                        .role(gpui_kit::Role::List)
                        .aria_label(tr::bulk_ban::list_label())
                        .gap_1()
                        .max_h(rems(16.))
                        .overflow_y_scroll()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .children(rows),
                )
                .child(self.fields.clone())
        };
        v_flex()
            .gap_3()
            .child(h_flex().child(back))
            .child(body)
            .children(failed("bulk-ban-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("bulk-ban-confirm")
                        .danger()
                        .label(if self.busy {
                            tr::bulk_ban::starting()
                        } else {
                            tr::bulk_ban::confirm(picked.len())
                        })
                        .disabled(self.busy || picked.is_empty())
                        .on_click(cx.listener(|dialog, _, window, cx| dialog.ban(window, cx))),
                ),
            )
    }

    fn running_step(&self, id: BulkBanId, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let store = self.sync.store();
        let Some(ban) = store.bulk_ban(id) else {
            return v_flex().child(waiting::rows(
                "bulk-ban-loading",
                tr::loading(),
                2,
                waiting::SMALL_PICTURE,
            ));
        };
        let done = ban.banned + ban.skipped;
        let percent = if ban.total == 0 {
            100.
        } else {
            done as f32 * 100. / ban.total as f32
        };
        let mut progress = tr::bulk_ban::progress(done, ban.total, ban.banned, ban.skipped);
        if ban.deleted_messages > 0 {
            progress = format!(
                "{progress} · {}",
                tr::bulk_ban::deleted(ban.deleted_messages)
            );
        }
        let (status, ended, alarming) = match ban.status {
            BulkBanStatus::Running => (tr::bulk_ban::status::running(), false, false),
            BulkBanStatus::Done => (tr::bulk_ban::status::done(), true, false),
            BulkBanStatus::Stopped => (tr::bulk_ban::status::stopped(), true, true),
            BulkBanStatus::Failed => (tr::bulk_ban::status::failed(), true, true),
            // As the TypeScript client reads one it cannot name: ended, and unsaid.
            BulkBanStatus::Unrecognized => (String::new(), true, false),
        };
        v_flex()
            .gap_3()
            .child(
                Progress::new("bulk-ban-progress")
                    .value(percent)
                    .accessibility_label(tr::bulk_ban::progress_label()),
            )
            .child(div().text_sm().child(progress))
            .child(
                div()
                    .id("bulk-ban-status")
                    .role(if alarming {
                        gpui_kit::Role::Alert
                    } else {
                        gpui_kit::Role::Status
                    })
                    .aria_label(status.clone())
                    .text_sm()
                    .text_color(if alarming {
                        theme.danger
                    } else {
                        theme.muted_foreground
                    })
                    .child(status)
                    .test_support(),
            )
            .children((!ended).then(|| hint(tr::bulk_ban::close_hint(), cx)))
            .child(
                h_flex().justify_end().child(
                    Button::new("bulk-ban-close")
                        .outline()
                        .label(tr::close())
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    }
}

impl Render for BulkBanDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Step::Running(id) = self.step
            && !self.told_ended
            && self
                .sync
                .store()
                .bulk_ban(id)
                .is_some_and(|ban| ban.status != BulkBanStatus::Running)
        {
            self.told_ended = true;
            if let Some(on_ended) = self.on_ended.clone() {
                let sync = self.sync.clone();
                window
                    .spawn(cx, async move |cx| {
                        sync.bulk_ban_committed(id).await;
                        let _ = cx.update(|window, cx| on_ended(window, cx));
                    })
                    .detach();
            }
        }
        // The step is lent out while it is drawn, as drawing it reads the rest of the dialog.
        let step = std::mem::replace(&mut self.step, Step::Window);
        let drawn = match &step {
            Step::Window => self.window_step(cx),
            Step::Preview(preview) => self.preview_step(preview, cx),
            Step::Running(id) => self.running_step(*id, cx),
        };
        self.step = step;
        drawn
    }
}

/// Opens a bulk ban from `from`, starting from its window; `on_ended` is told once a ban it
/// starts has ended, while the dialog is open.
pub fn open_bulk_ban(
    sync: &Sync,
    io: &Io,
    from: BulkBanFrom,
    on_ended: Option<OnEnded>,
    window: &mut Window,
    cx: &mut App,
) {
    let (sync, io) = (sync.clone(), io.clone());
    let dialog = cx.new(|cx| BulkBanDialog::new(sync, io, from, on_ended, window, cx));
    dialogs::open(window, cx, Enter::Nothing, move |dialog_box, _, _| {
        dialog_box
            .title(tr::bulk_ban::heading())
            .w(px(600.))
            .child(dialog.clone())
    });
}
