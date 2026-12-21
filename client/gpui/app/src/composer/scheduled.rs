//! What the caller has scheduled in the channel (`Composer::scheduled_strip`, `ScheduledList`): one
//! row above the box saying how many are still to be sent and, apart and marked as a failure, how
//! many could not be, each only when there are some, and no row when none. It is drawn where the
//! caller may no longer post too, since what they scheduled is still theirs to delete. A press
//! opens the list, the soonest first, each with when it is sent, that it waits for the channel's
//! mana, or why it failed, its text with spoilers hidden and its picks read as names, and what may
//! be done with it: send it now (not while it waits for mana), give it another time (a second step
//! of the same dialog), take it back into the box to change it, where the caller may post, or
//! delete it. One still waiting for its files is left out until they arrive, as the TypeScript
//! client leaves it out.

use super::Composer;
use crate::dialogs::{self, Enter, LargeDialog as _};
use crate::failure::failure_text;
use crate::heard::{joined, on_one_line};
use crate::icons::Icon;
use crate::schedule_form::ScheduleForm;
use crate::spoken::said;
use aspen_client_core::i18n::{self, LocalTime, tr};
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_client_markup::mask_spoilers;
use aspen_client_markup::reply_preview::{decode_custom_emoji, decode_tags};
use aspen_wire::held::{ScheduledMessage, ScheduledStatus};
use aspen_wire::{ChannelId, CommunityId, HeldMessageId, UserId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Icon as Glyph, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;
use std::rc::Rc;

/// The scheduled messages of `channel` the strip and the list show: all but those still
/// waiting for their files.
fn shown(store: &RecordStore, channel: ChannelId) -> Vec<&ScheduledMessage> {
    store
        .scheduled_messages(channel)
        .into_iter()
        .filter(|scheduled| match scheduled.status {
            ScheduledStatus::Uploading => false,
            // One whose state this build cannot read is still listed, so it can be cancelled.
            ScheduledStatus::Scheduled
            | ScheduledStatus::WaitingForMana
            | ScheduledStatus::Failed
            | ScheduledStatus::Unrecognized => true,
        })
        .collect()
}

/// `at` as the scheduled time is written, on the reader's clock.
fn written(io: &Io, at: i64) -> String {
    i18n::weekday_date_time(LocalTime {
        at_ms: at,
        offset_seconds: io.local_time(at).offset_seconds,
    })
}

impl Composer {
    /// The strip above the box, while anything is scheduled here, rising into place as it
    /// appears.
    pub(super) fn scheduled_strip(
        &self,
        store: &RecordStore,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // A thread not made yet has nothing scheduled in it, and its box no clock (`tools`).
        if self.starts_thread_of.is_some() {
            return None;
        }
        let scheduled = shown(store, self.channel);
        if scheduled.is_empty() {
            return None;
        }
        let failed = scheduled
            .iter()
            .filter(|scheduled| scheduled.status == ScheduledStatus::Failed)
            .count();
        let waiting = scheduled.len() - failed;
        let theme = cx.theme();
        let caret = Icon::CaretRight.along_text().xsmall();
        let said = [
            (waiting > 0).then(|| tr::scheduled::count(waiting)),
            (failed > 0).then(|| tr::scheduled::failed_count(failed)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
        let strip = h_flex()
            .id("scheduled-strip")
            .role(Role::Button)
            .aria_label(said)
            .w_full()
            .flex_wrap()
            .items_center()
            .gap_x_3()
            .gap_y_1()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .text_sm()
            .text_color(theme.muted_foreground)
            .cursor_pointer()
            .tab_index(0)
            .hover(|strip| strip.bg(theme.accent))
            .focus_visible(|strip| strip.bg(theme.accent))
            .on_click(cx.listener(|composer, _, window, cx| composer.open_scheduled(window, cx)))
            .child(Glyph::new(Icon::Clock).small())
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .gap_x_3()
                    .when(waiting > 0, |line| {
                        line.child(div().child(tr::scheduled::count(waiting)))
                    })
                    .when(failed > 0, |line| {
                        line.child(
                            h_flex()
                                .id("scheduled-failures")
                                .items_center()
                                .gap_1()
                                .text_color(theme.danger)
                                .child(Glyph::new(Icon::WarningCircle).small())
                                .child(tr::scheduled::failed_count(failed)),
                        )
                    }),
            )
            .child(caret)
            .test_support();
        Some(
            crate::motion::appear(
                "scheduled-strip-appearing",
                crate::motion::Appear::Rise,
                strip,
                cx,
            )
            .into_any_element(),
        )
    }

    /// Opens the list of what is scheduled here.
    fn open_scheduled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editable = self.may_post(&self.sync.store());
        let composer = editable.then(|| self.this.clone());
        let list = cx.new(|_| ScheduledList {
            sync: self.sync.clone(),
            io: self.io.clone(),
            channel: self.channel,
            composer,
            changing: None,
            rows: HashMap::new(),
        });
        self.scheduled_list = Some(list.downgrade());
        // The title is built again each render, so it follows the list from step to step: giving
        // one another time puts Back beside its heading, as the TypeScript client's
        // `DialogHeading` does.
        // Enter schedules the message whose time is being changed, as that step's form does.
        let changed = list.downgrade();
        let enter = Enter::Submits(Rc::new(move |window, cx| {
            let form = changed
                .upgrade()
                .and_then(|list| list.read(cx).changing_one());
            if let Some(form) = form {
                form.update(cx, |form, cx| form.submit(window, cx));
            }
        }));
        dialogs::open(window, cx, enter, move |dialog, _, cx| {
            let changing = list.read(cx).changing_one().is_some();
            let back = changing.then(|| {
                let list = list.clone();
                Button::new("scheduled-back")
                    .ghost()
                    .small()
                    .icon(Icon::ArrowLeft.along_text())
                    .accessibility_label(tr::back())
                    .tooltip(tr::back())
                    .on_click(move |_, _, cx| {
                        list.update(cx, |list, cx| {
                            list.changing = None;
                            cx.notify();
                        })
                    })
            });
            let heading = match changing {
                true => tr::scheduled::change_time(),
                false => tr::scheduled::list_heading(),
            };
            dialog
                .large()
                .title(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .children(back)
                        .child(heading),
                )
                .child(list.clone())
        });
    }
}

/// A row's request in flight, and why its last one failed.
#[derive(Default)]
struct Row {
    pending: bool,
    error: Option<String>,
}

pub struct ScheduledList {
    sync: Sync,
    io: Io,
    channel: ChannelId,
    /// The box a message is taken back into to be changed; `None` where the caller may not
    /// post, which leaves that out.
    composer: Option<WeakEntity<Composer>>,
    /// The message being given another time, and the form choosing it.
    changing: Option<(HeldMessageId, Entity<ScheduleForm>)>,
    rows: HashMap<HeldMessageId, Row>,
}

impl ScheduledList {
    /// Runs a row's request, its buttons waiting until it answers, and says why it failed.
    fn run(
        &mut self,
        id: HeldMessageId,
        request: Task<Result<(), String>>,
        cx: &mut Context<Self>,
    ) {
        let row = self.rows.entry(id).or_default();
        if row.pending {
            return;
        }
        row.pending = true;
        row.error = None;
        cx.notify();
        cx.spawn(async move |list, cx| {
            let result = request.await;
            let _ = list.update(cx, |list, cx| {
                let row = list.rows.entry(id).or_default();
                row.pending = false;
                row.error = result.err();
                cx.notify();
            });
        })
        .detach();
    }

    /// `request` as a row's: its failure said as the deployment's refusal is.
    fn request(
        &self,
        cx: &mut Context<Self>,
        request: impl Future<Output = Result<(), aspen_client_core::net::Error>> + 'static,
    ) -> Task<Result<(), String>> {
        let base_url = self.sync.client().base_url().to_owned();
        cx.spawn(async move |_, _| {
            request
                .await
                .map_err(|error| failure_text(&error, &base_url))
        })
    }

    fn change_time(&mut self, id: HeldMessageId, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let sync = self.sync.clone();
        let form = cx.new(|cx| {
            ScheduleForm::new(
                self.io.clone(),
                self.sync.clone(),
                None,
                tr::scheduled::change_time(),
                tr::scheduled::changing(),
                Rc::new(move |send_at, _, cx| {
                    let (sync, this) = (sync.clone(), this.clone());
                    let base_url = sync.client().base_url().to_owned();
                    cx.spawn(async move |cx| {
                        sync.reschedule(id, send_at)
                            .await
                            .map_err(|error| failure_text(&error, &base_url))?;
                        let _ = this.update(cx, |list, cx| {
                            list.changing = None;
                            cx.notify();
                        });
                        Ok(())
                    })
                }),
                window,
                cx,
            )
        });
        self.changing = Some((id, form));
        cx.notify();
    }

    fn take_back(&mut self, id: HeldMessageId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(composer) = self.composer.as_ref().and_then(WeakEntity::upgrade) else {
            return;
        };
        let taken = composer.update(cx, |composer, cx| {
            composer.take_back_scheduled(id, window, cx)
        });
        self.run(id, taken, cx);
    }

    fn row(
        &self,
        scheduled: &ScheduledMessage,
        store: &RecordStore,
        community: Option<CommunityId>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let id = scheduled.id;
        let row = self.rows.get(&id);
        let pending = row.is_some_and(|row| row.pending);
        let error = row.and_then(|row| row.error.clone());
        let time = written(&self.io, scheduled.send_at.timestamp_millis());
        let text = line_of(&scheduled.content, store, community);
        let files = scheduled.attachments.len();
        let key = |what: &str| ElementId::Name(format!("{what}-{}", id.0).into());
        let state = match scheduled.status {
            ScheduledStatus::Failed => h_flex()
                .items_start()
                .gap_1p5()
                .text_color(theme.danger)
                .child(Glyph::new(Icon::WarningCircle).small())
                .child(
                    said(
                        key("scheduled-state"),
                        tr::scheduled::failed(scheduled.failure.as_deref().unwrap_or_default()),
                    )
                    .min_w_0(),
                ),
            ScheduledStatus::WaitingForMana => h_flex()
                .items_start()
                .gap_1p5()
                .text_color(theme.muted_foreground)
                .child(Glyph::new(Icon::Clock).small())
                .child(
                    v_flex()
                        .min_w_0()
                        .child(
                            said(key("scheduled-state"), tr::scheduled::waiting_for_mana())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground),
                        )
                        .child(
                            said(
                                key("scheduled-hint"),
                                tr::scheduled::waiting_for_mana_hint(),
                            )
                            .text_xs(),
                        ),
                ),
            ScheduledStatus::Scheduled
            | ScheduledStatus::Uploading
            | ScheduledStatus::Unrecognized => h_flex()
                .items_start()
                .gap_1p5()
                .text_color(theme.muted_foreground)
                .child(Glyph::new(Icon::Clock).small())
                .child(
                    said(key("scheduled-state"), tr::scheduled::sends_at(&time))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground),
                ),
        };
        let meta = [
            (scheduled.status != ScheduledStatus::Scheduled)
                .then(|| tr::scheduled::scheduled_for(&time)),
            scheduled.reply_to.map(|_| tr::scheduled::reply()),
            (files > 0).then(|| tr::held::files(files)),
        ];
        let state_words = match scheduled.status {
            ScheduledStatus::Failed => {
                tr::scheduled::failed(scheduled.failure.as_deref().unwrap_or_default())
            }
            ScheduledStatus::WaitingForMana => tr::scheduled::waiting_for_mana(),
            ScheduledStatus::Scheduled
            | ScheduledStatus::Uploading
            | ScheduledStatus::Unrecognized => tr::scheduled::sends_at(&time),
        };
        // Named by what it says and when it goes, for its buttons to be told from another's.
        let row_name = joined(
            [on_one_line(&text), state_words]
                .into_iter()
                .chain(meta.iter().flatten().cloned()),
        );
        let button = |what: &str, label: String| {
            Button::new(key(what))
                .outline()
                .small()
                .label(label)
                .disabled(pending)
        };
        let sync = self.sync.clone();
        v_flex()
            .id(key("scheduled"))
            .role(Role::ListItem)
            .aria_label(row_name)
            .gap_2()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .text_sm()
            .child(state)
            .when(!text.is_empty(), |row| {
                row.child(said(key("scheduled-text"), text).line_clamp(4))
            })
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_3()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .children(
                        meta.into_iter()
                            .flatten()
                            .enumerate()
                            .map(|(at, meta)| said(key(&format!("scheduled-meta-{at}")), meta)),
                    ),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .when(scheduled.status != ScheduledStatus::WaitingForMana, |row| {
                        let sync = sync.clone();
                        row.child(button("send-now", tr::scheduled::send_now()).on_click(
                            cx.listener(move |list, _, _, cx| {
                                let sync = sync.clone();
                                let request = list
                                    .request(cx, async move { sync.send_scheduled_now(id).await });
                                list.run(id, request, cx);
                            }),
                        ))
                    })
                    .child(
                        button("change-time", tr::scheduled::change_time()).on_click(
                            cx.listener(move |list, _, window, cx| {
                                list.change_time(id, window, cx)
                            }),
                        ),
                    )
                    .when(self.composer.is_some(), |row| {
                        row.child(button("edit", tr::scheduled::edit()).on_click(
                            cx.listener(move |list, _, window, cx| list.take_back(id, window, cx)),
                        ))
                    })
                    .child(
                        button("delete", tr::scheduled::delete()).on_click(cx.listener(
                            move |list, _, _, cx| {
                                let sync = sync.clone();
                                let request = list
                                    .request(cx, async move { sync.delete_scheduled(id).await });
                                list.run(id, request, cx);
                            },
                        )),
                    ),
            )
            .children(error.map(|error| {
                div()
                    .id(key("scheduled-failed"))
                    .role(Role::Alert)
                    .aria_label(error.clone())
                    .text_xs()
                    .text_color(theme.danger)
                    .child(error)
            }))
            .test_support()
            .into_any_element()
    }

    /// The form giving a message another time, while that message is still scheduled.
    fn changing_one(&self) -> Option<Entity<ScheduleForm>> {
        let (id, form) = self.changing.as_ref()?;
        self.sync
            .store()
            .scheduled_message(*id)
            .is_some()
            .then(|| form.clone())
    }
}

/// A scheduled or held message's text as its row shows it: spoilers hidden first, since a name
/// may hold what would read as a marker, then its tags and the community's emoji read as names.
pub(crate) fn line_of(
    content: &str,
    store: &RecordStore,
    community: Option<CommunityId>,
) -> String {
    let masked = mask_spoilers(content, &tr::replies::spoiler());
    let tagged = decode_tags(
        &masked,
        |id| {
            uuid::Uuid::parse_str(id)
                .ok()
                .and_then(|id| store.user(UserId::from(id)))
                .map(|user| aspen_client_core::identity::username(user).to_owned())
        },
        |id| {
            uuid::Uuid::parse_str(id)
                .ok()
                .and_then(|id| store.role(id.into()))
                .map(|role| role.name.clone())
        },
    );
    match community {
        None => tagged,
        Some(_) => decode_custom_emoji(&tagged, |id| {
            uuid::Uuid::parse_str(id)
                .ok()
                .and_then(|id| store.custom_emoji_by_id(id.into()))
                .map(|emoji| emoji.name.clone())
        }),
    }
}

impl Render for ScheduledList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(form) = self.changing_one() {
            return form.into_any_element();
        }
        self.changing = None;
        let sync = self.sync.clone();
        let store = sync.store();
        let community =
            store
                .channel(self.channel)
                .and_then(|channel| match channel.parent_channel {
                    Some(parent) => store.channel(parent).and_then(|parent| parent.community),
                    None => channel.community,
                });
        let scheduled = shown(&store, self.channel);
        if scheduled.is_empty() {
            return said("scheduled-none", tr::scheduled::none())
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .test_support()
                .into_any_element();
        }
        let rows: Vec<AnyElement> = scheduled
            .into_iter()
            .map(|scheduled| self.row(scheduled, &store, community, cx))
            .collect();
        v_flex()
            .id("scheduled-list")
            .role(Role::List)
            .aria_label(tr::scheduled::list_label())
            .gap_2()
            .children(rows)
            .test_support()
            .into_any_element()
    }
}
