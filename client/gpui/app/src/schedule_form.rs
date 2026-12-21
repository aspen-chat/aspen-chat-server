//! The form that picks when a message is sent (`ScheduleTimeForm`): one of the times offered
//! outright (`core::composer::schedule::quick_times`), each with its date and time written out,
//! or a date and time of the reader's own, typed segment by segment on their clock
//! (`date_field`). The times offered are those of the moment the form opened, so they do not
//! shift under the reader; what is chosen is checked against the deployment's bounds as it is
//! submitted, and the reason a time is refused is said in the form, which stays for another
//! try. With a time already chosen, the form opens on the reader's own choice holding it.
//!
//! What a submission does is its holder's: setting the message box to schedule what it holds,
//! or giving a scheduled message another time. It answers with why that failed, if it did,
//! which the form says the same way.

use crate::date_field::{DateField, DateFieldEvent};
use aspen_client_core::composer::schedule::{
    QuickTime, ScheduleBounds, local_date_time, moment_of, quick_times, time_problem,
};
use aspen_client_core::i18n::{self, LocalTime, tr};
use aspen_client_core::net::Runtime as _;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use chrono::{DateTime, Utc};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{ActiveTheme, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// What a submission of a time does; it answers why it failed, if it did.
pub type Submit = Rc<dyn Fn(DateTime<Utc>, &mut Window, &mut App) -> Task<Result<(), String>>>;

/// Which time is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    /// One offered outright, by its place among them.
    Quick(usize),
    Custom,
}

pub struct ScheduleForm {
    this: WeakEntity<ScheduleForm>,
    io: Io,
    sync: Sync,
    quick: Vec<(QuickTime, i64)>,
    choice: Choice,
    field: Entity<DateField>,
    submit_label: String,
    pending_label: String,
    submit: Submit,
    pending: bool,
    error: Option<String>,
    _field_events: Subscription,
}

impl ScheduleForm {
    /// A form whose button reads `submit_label`, and `pending_label` while its submission
    /// runs. `initial`, a time already chosen, opens it on the reader's own choice holding it.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        io: Io,
        sync: Sync,
        initial: Option<i64>,
        submit_label: String,
        pending_label: String,
        submit: Submit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let opened = io.now_ms();
        let offset = offset_of(&io);
        let quick = quick_times(opened, &offset);
        let choice = match (initial, quick.is_empty()) {
            (Some(_), _) | (None, true) => Choice::Custom,
            (None, false) => Choice::Quick(0),
        };
        let field = cx.new(|cx| {
            DateField::new(
                tr::scheduled::custom_label(),
                initial.map(|at| local_date_time(at, &offset)),
                local_date_time(opened, &offset),
                cx,
            )
        });
        let field_events = cx.subscribe(&field, |form, _, event, cx| match event {
            DateFieldEvent::Change => {
                form.error = None;
                form.mark_field(cx);
                cx.notify();
            }
        });
        if choice == Choice::Custom {
            field.update(cx, |field, cx| field.focus(window, cx));
        }
        ScheduleForm {
            this: cx.entity().downgrade(),
            io,
            sync,
            quick,
            choice,
            field,
            submit_label,
            pending_label,
            submit,
            pending: false,
            error: None,
            _field_events: field_events,
        }
    }

    fn bounds(&self) -> Option<ScheduleBounds> {
        self.sync
            .client()
            .known_limits()
            .map(|limits| ScheduleBounds::from(&limits))
    }

    /// The time chosen, in epoch milliseconds, once there is one.
    fn chosen(&self, cx: &App) -> Option<i64> {
        match self.choice {
            Choice::Quick(at) => self.quick.get(at).map(|(_, at)| *at),
            Choice::Custom => self
                .field
                .read(cx)
                .value()
                .map(|local| moment_of(local, &offset_of(&self.io))),
        }
    }

    /// Marks the date field where what it holds is out of the deployment's bounds.
    fn mark_field(&self, cx: &mut Context<Self>) {
        let invalid = self.choice == Choice::Custom
            && self
                .chosen(cx)
                .is_some_and(|at| time_problem(at, self.io.now_ms(), self.bounds()).is_some());
        self.field
            .update(cx, |field, cx| field.set_invalid(invalid, cx));
    }

    fn choose(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        self.choice = choice;
        self.error = None;
        if choice == Choice::Custom {
            self.field.update(cx, |field, cx| field.focus(window, cx));
        }
        self.mark_field(cx);
        cx.notify();
    }

    pub(crate) fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let Some(at) = self.chosen(cx) else {
            return;
        };
        if let Some(problem) = time_problem(at, self.io.now_ms(), self.bounds()) {
            self.error = Some(problem.describe());
            cx.notify();
            return;
        }
        let Some(at) = DateTime::from_timestamp_millis(at) else {
            return;
        };
        self.pending = true;
        self.error = None;
        cx.notify();
        let submitted = (self.submit)(at, window, cx);
        let this = self.this.clone();
        cx.spawn(async move |_, cx| {
            let result = submitted.await;
            let _ = this.update(cx, |form, cx| {
                form.pending = false;
                form.error = result.err();
                cx.notify();
            });
        })
        .detach();
    }
}

/// The reader's offset from UTC at a moment, in seconds, as their device says it then.
pub(crate) fn offset_of(io: &Io) -> impl Fn(i64) -> i32 + use<> {
    let io = io.clone();
    move |at| io.local_time(at).offset_seconds
}

impl Render for ScheduleForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let offset = offset_of(&self.io);
        let custom = self.choice == Choice::Custom;
        let quick = self.quick.iter().enumerate().map(|(at, (time, moment))| {
            let label = time.label();
            let written = i18n::weekday_date_time(LocalTime {
                at_ms: *moment,
                offset_seconds: offset(*moment),
            });
            Radio::new(("quick-time", at))
                .accessibility_label(format!("{label}, {written}"))
                .child(
                    v_flex()
                        .child(div().font_weight(FontWeight::MEDIUM).child(label))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(written),
                        ),
                )
        });
        let custom_radio = Radio::new("custom-time").label(tr::scheduled::custom());
        let count = self.quick.len();
        let selected = match self.choice {
            Choice::Quick(at) => at,
            Choice::Custom => count,
        };
        let can_submit = self.chosen(cx).is_some();
        v_flex()
            .id("schedule-form")
            .gap_4()
            // Enter in the date field submits the form, as a form's would.
            .on_key_down(cx.listener(|form, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" {
                    form.submit(window, cx);
                }
            }))
            .children(self.error.clone().map(|error| {
                div()
                    .id("schedule-form-error")
                    .role(Role::Alert)
                    .aria_label(error.clone())
                    .text_sm()
                    .text_color(theme.danger)
                    .child(error)
                    .test_support()
            }))
            .child(
                v_flex()
                    .id("schedule-when")
                    .role(Role::Group)
                    .aria_label(tr::scheduled::when())
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr::scheduled::when()),
                    )
                    .child(
                        RadioGroup::vertical("schedule-times")
                            .gap_2()
                            .children(quick)
                            .child(custom_radio)
                            .selected_index(Some(selected))
                            .on_change(cx.listener(move |form, at: &usize, window, cx| {
                                let choice = if *at < count {
                                    Choice::Quick(*at)
                                } else {
                                    Choice::Custom
                                };
                                form.choose(choice, window, cx);
                            })),
                    )
                    .test_support(),
            )
            .when(custom, |form| {
                form.child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(tr::scheduled::custom_label()),
                        )
                        .child(self.field.clone()),
                )
            })
            .child(
                h_flex().justify_end().child(
                    Button::new("schedule-submit")
                        .primary()
                        .large()
                        .label(if self.pending {
                            self.pending_label.clone()
                        } else {
                            self.submit_label.clone()
                        })
                        .disabled(!can_submit)
                        .on_click(cx.listener(|form, _, window, cx| form.submit(window, cx))),
                ),
            )
    }
}
