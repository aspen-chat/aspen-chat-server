//! Scheduling what the box holds (`ScheduleMessageModal`, `ScheduleBar`, and the box's
//! `schedule`): the box's schedule control opens a dialog choosing a time (`schedule_form`),
//! which the box then holds, shown in a bar over it whose X lets it go, Send reading Schedule
//! with a clock. While a time is held, sending schedules the message instead, as Send would post
//! it (picks as references, its reply), and empties the box and the bar; what cannot be
//! scheduled (a reply also shown in the thread's parent, a time no longer far enough ahead or
//! too far) is said in the box's error line, the bar staying. The time is kept with the draft.
//!
//! The box's controls other than the smiley and Send are its tools ([`Tool`]): each a button of
//! its own beside the box on a wide window, and an item of one + menu on a narrow one, so the
//! two never offer different things. A scheduled message taken back to be changed
//! ([`Composer::take_back_scheduled`]) fills the box with its text, picks, reply, and time.

use super::Composer;
use super::field::{StoreNames, Writes};
use crate::dialogs::{self, Enter};
use crate::failure::failure_text;
use crate::foot::CONTROL;
use crate::icons::Icon;
use crate::layout::IconButton as _;
use crate::named_menu::NamedDropdownMenu as _;
use crate::polls::create::open_create_poll;
use crate::schedule_form::ScheduleForm;
use crate::spoken::said;
use crate::theme::ActiveTokens as _;
use aspen_client_api::ScheduledMessageCreateRequestContent;
use aspen_client_core::composer::schedule::{ScheduleBounds, time_problem};
use aspen_client_core::i18n::{self, LocalTime, tr};
use aspen_client_core::net::Runtime as _;
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::Reply;
use aspen_wire::HeldMessageId;
use aspen_wire::held::HeldMessage;
use aspen_wire::held::ScheduledMessage;
use aspen_wire::permissions::Permissions;
use chrono::{DateTime, Utc};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{ActiveTheme, WindowExt as _, h_flex};
use gpui_kit::*;
use std::rc::Rc;

/// What a tool does when chosen.
pub type Run = Rc<dyn Fn(&mut Composer, &mut Window, &mut Context<Composer>)>;

/// One of the box's controls besides the smiley and Send.
pub struct Tool {
    /// Its element id, and the start of its menu item's.
    pub id: &'static str,
    pub icon: Icon,
    /// Its name: the button's tooltip and accessible name, and the menu item's text.
    pub label: String,
    pub run: Run,
}

impl Composer {
    /// The box's tools, in the order they are drawn: attaching a file, where the caller may;
    /// opening a poll, where they hold Create polls; and choosing when the message is sent. A
    /// thread not made yet offers neither of the last two.
    pub(super) fn tools(&self) -> Vec<Tool> {
        let store = self.sync.store();
        let attach = self.may_attach(&store).then(|| Tool {
            id: "attach-file",
            icon: Icon::Paperclip,
            label: tr::attach_file(),
            run: Rc::new(|composer, window, cx| composer.pick_files(window, cx)),
        });
        // A thread's first reply makes the thread, which a poll cannot.
        let poll = (self.starts_thread_of.is_none()
            && store
                .channel_access(self.channel)
                .contains(Permissions::CREATE_POLLS))
        .then(|| Tool {
            id: "create-poll",
            icon: Icon::ChartBar,
            label: tr::poll::open(),
            run: Rc::new(|composer, window, cx| {
                open_create_poll(&composer.sync, composer.channel, window, cx)
            }),
        });
        drop(store);
        // A thread's first reply makes the thread, which a scheduled message cannot.
        let schedule = self.starts_thread_of.is_none().then(|| Tool {
            id: "schedule",
            icon: Icon::Clock,
            label: tr::scheduled::open(),
            run: Rc::new(|composer, window, cx| composer.open_schedule(window, cx)),
        });
        attach.into_iter().chain(poll).chain(schedule).collect()
    }

    /// The tools as buttons beside the box, on a wide window.
    pub(super) fn tool_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.tools()
            .into_iter()
            .map(|tool| {
                let run = tool.run.clone();
                Button::new(tool.id)
                    .outline()
                    .text_color(cx.tokens().ink_muted)
                    .size(CONTROL)
                    .flex_none()
                    .icon(tool.icon.sized(20.))
                    .accessibility_label(tool.label.clone())
                    .tooltip(tool.label)
                    .on_click(cx.listener(move |composer, _, window, cx| run(composer, window, cx)))
                    .into_any_element()
            })
            .collect()
    }

    /// The tools as one + button's menu, on a narrow window, leaving the box room.
    pub(super) fn tools_menu(&self, cx: &App) -> AnyElement {
        let this = self.this.clone();
        Button::new("composer-more")
            .outline()
            .text_color(cx.tokens().ink_muted)
            .size(CONTROL)
            .flex_none()
            .icon(Icon::Plus.sized(20.))
            .accessibility_label(tr::composer_more())
            .tooltip(tr::composer_more())
            .named_menu(tr::composer_more(), move |popup, _, cx| {
                let Some(composer) = this.upgrade() else {
                    return popup;
                };
                composer
                    .read(cx)
                    .tools()
                    .into_iter()
                    .fold(popup, |popup, tool| {
                        let (this, run) = (this.clone(), tool.run.clone());
                        popup.item(PopupMenuItem::new(tool.label).icon(tool.icon).on_click(
                            move |_, window, cx| {
                                let _ = this.update(cx, |composer, cx| run(composer, window, cx));
                            },
                        ))
                    })
            })
            // Above the button, where the TypeScript client's menu flips to from the foot of
            // the window.
            .anchor(Anchor::BottomLeft)
            .into_any_element()
    }

    /// Opens the dialog that chooses when the message is sent, on the time held if there is
    /// one; the time chosen replaces it.
    pub(super) fn open_schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = self.this.clone();
        let (io, sync, initial) = (self.io.clone(), self.sync.clone(), self.scheduled_for);
        let form = cx.new(|cx| {
            ScheduleForm::new(
                io,
                sync,
                initial,
                tr::scheduled::set_time(),
                tr::scheduled::set_time(),
                Rc::new(move |at, window, cx| {
                    let _ = this.update(cx, |composer, cx| {
                        composer.scheduled_for = Some(at.timestamp_millis());
                        composer.error = None;
                        composer.note_draft(cx);
                        cx.notify();
                    });
                    window.close_dialog(cx);
                    let _ = this.update(cx, |composer, cx| composer.focus(window, cx));
                    Task::ready(Ok(()))
                }),
                window,
                cx,
            )
        });
        let enter = Enter::submits(&form, ScheduleForm::submit);
        dialogs::open(window, cx, enter, move |dialog, _, _| {
            dialog.title(tr::scheduled::heading()).child(form.clone())
        });
    }

    /// The deployment's bounds on how far ahead a message may be scheduled, once known.
    fn schedule_bounds(&self) -> Option<ScheduleBounds> {
        self.sync
            .client()
            .known_limits()
            .map(|limits| ScheduleBounds::from(&limits))
    }

    /// `at` as the scheduled time is written (`SCHEDULED_TIME_FORMAT`), on the reader's clock.
    pub(super) fn scheduled_time(&self, at: i64) -> String {
        i18n::weekday_date_time(LocalTime {
            at_ms: at,
            offset_seconds: self.io.local_time(at).offset_seconds,
        })
    }

    /// The bar over the box while a time is held, whose X lets it go.
    pub(super) fn schedule_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.scheduled_for?;
        let theme = cx.theme();
        Some(
            h_flex()
                .id("schedule-bar")
                .gap_2()
                .items_center()
                .pl_2()
                .rounded_md()
                .bg(theme.muted)
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(Icon::Clock.sized(16.))
                .child(
                    said(
                        "schedule-bar-time",
                        tr::scheduled::scheduling_for(self.scheduled_time(at)),
                    )
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .test_support(),
                )
                .child(
                    Button::new("schedule-cancel")
                        .ghost()
                        .around(Icon::X, 14., 4.)
                        .accessibility_label(tr::scheduled::cancel())
                        .tooltip(tr::scheduled::cancel())
                        .on_click(cx.listener(|composer, _, window, cx| {
                            composer.scheduled_for = None;
                            composer.note_draft(cx);
                            composer.focus(window, cx);
                            cx.notify();
                        })),
                )
                .test_support()
                .into_any_element(),
        )
    }

    /// What `content`, the box's text as it is sent, is scheduled for `at` with, if it may be:
    /// what cannot be scheduled is said in the box's error line, the bar staying so the message
    /// or the time may be changed. `Composer::send` schedules it with the box's files.
    pub(super) fn schedule_request(
        &mut self,
        content: String,
        at: i64,
        cx: &mut Context<Self>,
    ) -> Option<(ScheduledMessageCreateRequestContent, DateTime<Utc>)> {
        let refused = {
            let store = self.sync.store();
            self.schedule_refused(&store, at)
        };
        if let Some(refused) = refused {
            self.error = Some(refused);
            cx.notify();
            return None;
        }
        let content = ScheduledMessageCreateRequestContent::try_from(content).ok()?;
        Some((content, DateTime::from_timestamp_millis(at)?))
    }

    /// Why what the box holds cannot be scheduled for `at`, if it cannot: a thread reply also
    /// shown in the parent channel, or a time no longer far enough ahead, or too far.
    fn schedule_refused(&self, store: &RecordStore, at: i64) -> Option<String> {
        if self.echo
            && let Some(parent) = store
                .channel(self.channel)
                .and_then(|channel| channel.parent_channel)
                .and_then(|parent| store.channel(parent))
        {
            return Some(tr::scheduled::no_echo(&parent.name));
        }
        time_problem(at, self.io.now_ms(), self.schedule_bounds()).map(|problem| problem.describe())
    }

    /// Fills the box with a scheduled message taken back from the deployment
    /// (`Sync::unschedule`): its text with its tags and custom emoji as picks, what it replies
    /// to, and its time, unless that has passed or is about to, when the message is then sent
    /// now or given a time.
    pub(super) fn fill_scheduled(
        &mut self,
        scheduled: &ScheduledMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let written = {
            let store = self.sync.store();
            StoreNames {
                store: &store,
                community: self.community(&store),
            }
            .decode(&scheduled.content)
        };
        self.field.set(written, window, cx);
        self.reply = scheduled.reply_to.map(|to| Reply {
            to,
            tag: scheduled.tag_replied,
        });
        let at = scheduled.send_at.timestamp_millis();
        self.scheduled_for = time_problem(at, self.io.now_ms(), self.schedule_bounds())
            .is_none()
            .then_some(at);
        Writes::changed(self, cx);
        self.focus(window, cx);
    }

    /// Takes `held`, a message the deployment holds until its files have arrived, back into the
    /// box to be changed (`takeBack` in `Composer.tsx`): it is cancelled there, and its text with
    /// its tags as picks, what it replies to, whether it is shown in the parent channel too, and
    /// its files become what the box holds, those still on their way going on as the box's own.
    /// Refused while the box holds something else, which this would replace; what fails is
    /// answered for the row to say.
    pub(crate) fn take_back_held(
        &mut self,
        held: HeldMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        if !self.field.written.text.trim().is_empty() || self.has_files_to_send() {
            return Task::ready(Err(tr::scheduled::box_in_use()));
        }
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |composer, cx| {
            let cancelled = sync.cancel_held(held.id).await;
            composer
                .update_in(cx, |composer, window, cx| match cancelled {
                    Ok(()) => {
                        let (written, arrived) = {
                            let store = composer.sync.store();
                            let written = StoreNames {
                                store: &store,
                                community: composer.community(&store),
                            }
                            .decode(&held.content);
                            let arrived = held
                                .attachments
                                .iter()
                                .filter_map(|id| store.attachment(*id).cloned())
                                .collect();
                            (written, arrived)
                        };
                        composer.field.set(written, window, cx);
                        composer.reply = held.reply_to.map(|to| Reply {
                            to,
                            tag: held.tag_replied,
                        });
                        composer.echo = held.echo_to_parent;
                        composer.files_taken_back(&held.attachments, arrived, cx);
                        Writes::changed(composer, cx);
                        composer.focus(window, cx);
                        Ok(())
                    }
                    Err(error) => Err(failure_text(&error, composer.sync.client().base_url())),
                })
                .unwrap_or(Ok(()))
        })
    }

    /// Takes scheduled message `id` back into the box to be changed: it is deleted where it
    /// waited, and becomes what the box holds. Refused while the box holds something else,
    /// which this would replace; what fails is answered for the list to say.
    pub(crate) fn take_back_scheduled(
        &mut self,
        id: HeldMessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        if !self.field.written.text.trim().is_empty() || self.has_files_to_send() {
            return Task::ready(Err(tr::scheduled::box_in_use()));
        }
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |composer, cx| {
            let taken = sync.unschedule(id).await;
            composer
                .update_in(cx, |composer, window, cx| match taken {
                    Ok((scheduled, attachments)) => {
                        composer.fill_scheduled(&scheduled, window, cx);
                        composer.files_taken_back(&scheduled.attachments, attachments, cx);
                        window.close_dialog(cx);
                        Ok(())
                    }
                    Err(error) => Err(failure_text(&error, composer.sync.client().base_url())),
                })
                .unwrap_or(Ok(()))
        })
    }
}
