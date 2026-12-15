//! The Jobs tab (`Jobs.tsx`): a preview of the deployment's background jobs, read again every few
//! seconds while it shows: those running, those waiting by class and then by how long, and the
//! latest given up with why, at most 100 in all. A glance at what the server is doing, not a tool
//! for finding out why; the operator has `jobs list` and the logs for that.

use super::parts::{Cell, Head, Read, TableShape, Width, every, note, read_failed, section, table};
use crate::theme::ActiveTokens as _;
use aspen_client_api::{JobEntry, JobsOverview};
use aspen_client_core::admin::jobs_count_text;
use aspen_client_core::i18n::{figures, tr};
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::job::JobClass;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;

const ID: &str = "admin-jobs";

/// How often the preview is read again while the tab shows and the window is (`JOBS_REFRESH_MS`).
const JOBS_REFRESH: Duration = Duration::from_secs(5);

fn class_name(class: JobClass) -> String {
    match class {
        JobClass::Urgent => tr::admin::job_classes::urgent(),
        JobClass::Interactive => tr::admin::job_classes::interactive(),
        JobClass::Normal => tr::admin::job_classes::normal(),
        JobClass::Bulk => tr::admin::job_classes::bulk(),
        JobClass::Maintenance => tr::admin::job_classes::maintenance(),
        // A class this build does not know has no name to give.
        JobClass::Unrecognized => "—".to_owned(),
    }
}

/// Which part of the preview a list is, which says what its time column holds.
#[derive(Clone, Copy)]
enum Part {
    Running,
    Waiting,
    Failed,
}

impl Part {
    fn key(self) -> &'static str {
        match self {
            Part::Running => "running",
            Part::Waiting => "waiting",
            Part::Failed => "failed",
        }
    }

    fn at(self, job: &JobEntry) -> Option<i64> {
        match self {
            Part::Running => job.running_since,
            Part::Waiting => Some(job.due),
            Part::Failed => job.failed_at,
        }
        .map(|at| at.timestamp_millis())
    }

    fn time_heading(self) -> String {
        match self {
            Part::Running => tr::admin::job_started(),
            Part::Waiting => tr::admin::job_age(),
            Part::Failed => tr::admin::job_failed_at(),
        }
    }
}

pub struct Jobs {
    sync: Sync,
    io: Io,
    read: Read<JobsOverview>,
    _every: Task<()>,
}

fn read_of(view: &mut Jobs) -> &mut Read<JobsOverview> {
    &mut view.read
}

impl Jobs {
    pub fn new(sync: Sync, io: Io, window: &Window, cx: &mut Context<Self>) -> Self {
        let mut view = Jobs {
            sync,
            io,
            read: Read::default(),
            _every: every(window, cx, JOBS_REFRESH, Jobs::read_again),
        };
        view.reload(cx);
        view
    }

    /// Reads again on the timer, unless the last read failed: then the preview waits for Retry,
    /// as `Jobs.tsx` does, rather than asking a deployment that refused every few seconds.
    fn read_again(&mut self, cx: &mut Context<Self>) {
        if self.read.error.is_none() {
            self.reload(cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        let load = {
            let sync = sync.clone();
            async move { sync.admin_jobs().await }
        };
        self.read.start(cx, &sync, read_of, load);
    }

    fn list(&self, part: Part, title: String, jobs: Option<&[JobEntry]>, cx: &App) -> AnyElement {
        let id = format!("{ID}-{}", part.key());
        let tokens = cx.tokens();
        let body = if jobs.is_some_and(<[JobEntry]>::is_empty) {
            note(format!("{id}-none"), tr::admin::jobs_none(), cx)
        } else {
            let last = match part {
                Part::Failed => Head::text(tr::admin::job_error(), Width::Share(2.)),
                Part::Running | Part::Waiting => {
                    Head::text(tr::admin::job_attempts(), Width::Fixed(96.)).numeric()
                }
            };
            let rows = jobs
                .unwrap_or_default()
                .iter()
                .map(|job| {
                    let kind = h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            div()
                                .font_family(crate::fonts::CODE_FAMILY)
                                .text_xs()
                                .child(job.kind.clone()),
                        )
                        .when(job.recurring, |kind| {
                            kind.child(
                                div()
                                    .text_xs()
                                    .text_color(tokens.ink_muted)
                                    .child(tr::admin::job_recurring()),
                            )
                        });
                    let said = if job.recurring {
                        format!("{}, {}", job.kind, tr::admin::job_recurring())
                    } else {
                        job.kind.clone()
                    };
                    let time = part
                        .at(job)
                        .map(|at| figures::instant(self.io.local_time(at)))
                        .unwrap_or_default();
                    let last = match part {
                        Part::Failed => Cell::text(job.error.clone().unwrap_or_default()),
                        Part::Running | Part::Waiting => {
                            Cell::text(figures::count(i64::from(job.attempts)))
                        }
                    };
                    (
                        ElementId::from(SharedString::from(job.id.to_string())),
                        vec![
                            Cell::labelled(kind, said),
                            Cell::text(class_name(job.class)),
                            Cell::text(time),
                            last,
                        ],
                    )
                })
                .collect();
            table(
                TableShape {
                    id: SharedString::from(format!("{id}-table")),
                    label: title.clone(),
                    heads: vec![
                        Head::text(tr::admin::job_kind(), Width::Share(1.5)),
                        Head::text(tr::admin::job_class(), Width::Fixed(120.)),
                        Head::text(part.time_heading(), Width::Fixed(220.)),
                        last,
                    ],
                    dimmed: false,
                    skeleton_rows: if jobs.is_none() && self.read.error.is_none() {
                        3
                    } else {
                        0
                    },
                },
                rows,
                cx,
            )
        };
        v_flex()
            .gap_2()
            .child(
                crate::spoken::heading(SharedString::from(format!("{id}-heading")), 3, title)
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .test_support(),
            )
            .child(body)
            .into_any_element()
    }
}

impl Render for Jobs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let failure = self.read.error.clone().map(|error| {
            let view = cx.entity().downgrade();
            read_failed(
                ID,
                error,
                move |_, cx| {
                    let _ = view.update(cx, |view, cx| view.reload(cx));
                },
                cx,
            )
        });
        let jobs = self.read.data.as_ref();
        let count = |counted: Option<i64>| counted.map_or_else(|| "…".to_owned(), jobs_count_text);
        let running =
            tr::admin::jobs_running(count(jobs.map(|jobs| i64::from(jobs.running_count))));
        let waiting = tr::admin::jobs_waiting(count(jobs.map(|jobs| {
            jobs.waiting_counts
                .iter()
                .map(|counted| i64::from(counted.count))
                .sum()
        })));
        let failed = tr::admin::jobs_failed(count(jobs.map(|jobs| i64::from(jobs.failed_count))));
        section(ID, tr::admin::jobs(), Some(tr::admin::jobs_hint()), cx)
            .children(failure)
            .child(self.list(
                Part::Running,
                running,
                jobs.map(|jobs| jobs.running.as_slice()),
                cx,
            ))
            .child(self.list(
                Part::Waiting,
                waiting,
                jobs.map(|jobs| jobs.waiting.as_slice()),
                cx,
            ))
            .child(self.list(
                Part::Failed,
                failed,
                jobs.map(|jobs| jobs.failed.as_slice()),
                cx,
            ))
    }
}
