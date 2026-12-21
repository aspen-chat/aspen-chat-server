//! What the caller sent in a channel before its files had finished uploading, drawn under the
//! newest message as the message it will be, faded, until the deployment posts it and it arrives
//! as any message does (`PendingMessages.tsx`): messages and commands held until each file is
//! confirmed and its preview made (`held_in_place`), and scheduled messages still uploading. One
//! the deployment dropped waits above the message box instead, with the rest it dropped.
//!
//! The uploads go on whatever is shown (`Sync::uploads`); each file says how far it has come, and
//! one that failed can be sent again. A message can be deleted, which cancels it with the
//! deployment and stops its files.

use super::Conversation;
use crate::avatar::{AvatarSize, avatar};
use crate::heard::{joined, on_one_line};
use crate::icons::Icon;
use crate::markdown::{self, Drawing};
use crate::media::{Fit, Media, Seen};
use crate::message_text;
use crate::theme::Look;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::identity::shown_name;
use aspen_client_core::media::{is_image_type, picture_src, plain_file_name};
use aspen_client_core::store::{HeldPlace, RecordStore, held_in_place};
use aspen_client_core::sync::{FailureCause, Upload, UploadKey, UploadState};
use aspen_wire::held::{HeldKind, HeldMessage, HeldWaiting, ScheduledMessage, ScheduledStatus};
use aspen_wire::{AttachmentId, HeldMessageId, MessageId};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Icon as Glyph, Sizable as _, StyledExt as _,
};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// How strongly an unsent message is drawn, beside a sent one's 1.
const FADED: f32 = 0.8;
const THUMBNAIL: Rems = rems(3.5);

/// A message the deployment holds until its files have arrived.
#[derive(Clone, Copy)]
enum Unsent<'a> {
    Held(&'a HeldMessage),
    Scheduled(&'a ScheduledMessage),
}

impl<'a> Unsent<'a> {
    fn id(self) -> HeldMessageId {
        match self {
            Unsent::Held(held) => held.id,
            Unsent::Scheduled(scheduled) => scheduled.id,
        }
    }

    fn content(self) -> &'a str {
        match self {
            Unsent::Held(held) => &held.content,
            Unsent::Scheduled(scheduled) => &scheduled.content,
        }
    }

    fn held(self) -> Option<&'a HeldMessage> {
        match self {
            Unsent::Held(held) => Some(held),
            Unsent::Scheduled(_) => None,
        }
    }

    fn attachments(self) -> &'a [AttachmentId] {
        match self {
            Unsent::Held(held) => &held.attachments,
            Unsent::Scheduled(scheduled) => &scheduled.attachments,
        }
    }

    /// Whether it still waits for files, rather than for a preview of them.
    fn uploading(self) -> bool {
        match self {
            Unsent::Held(held) => held.waiting == HeldWaiting::Uploads,
            Unsent::Scheduled(scheduled) => scheduled.status == ScheduledStatus::Uploading,
        }
    }

    /// Whether it can be taken back into the box as written: a message or one scheduled, not a
    /// command, whose text is the deployment's wording of it, nor another kind the box does not
    /// write.
    fn rewritable(self) -> bool {
        match self {
            Unsent::Scheduled(_) => true,
            Unsent::Held(held) => match held.kind {
                HeldKind::Message => true,
                HeldKind::Command
                | HeldKind::Edit
                | HeldKind::Poll
                | HeldKind::Echo
                | HeldKind::Unrecognized => false,
            },
        }
    }

    /// Whether it is a command, whose text is the deployment's wording of it.
    fn command(self) -> bool {
        match self {
            Unsent::Held(held) => held.kind == HeldKind::Command,
            Unsent::Scheduled(_) => false,
        }
    }
}

/// The caller's messages in `channel` that wait for their files where they will be posted, in
/// the order they were sent.
fn unsent(store: &RecordStore, channel: aspen_wire::ChannelId) -> Vec<Unsent<'_>> {
    let mut unsent: Vec<Unsent> = store
        .held_messages(HeldPlace::Channel(channel))
        .into_iter()
        .filter(|entry| entry.failure.is_none() && held_in_place(&entry.message))
        .map(|entry| Unsent::Held(&entry.message))
        .chain(
            store
                .scheduled_messages(channel)
                .into_iter()
                .filter(|scheduled| scheduled.status == ScheduledStatus::Uploading)
                .map(Unsent::Scheduled),
        )
        .collect();
    // Their ids are made in the order they were sent.
    unsent.sort_by_key(|message| message.id());
    unsent
}

/// A row's request in flight, and why its last one failed.
#[derive(Default)]
pub(super) struct Request {
    pending: bool,
    error: Option<String>,
}

fn key(what: &str, id: impl std::fmt::Display) -> ElementId {
    ElementId::Name(format!("{what}-{id}").into())
}

impl Conversation {
    /// Lets go of what the rows no longer show: the requests of messages gone, and the pictures
    /// of uploads ended.
    pub(super) fn retain_unsent(&mut self, cx: &mut App) {
        let shown: Vec<HeldMessageId> = unsent(&self.sync.store(), self.channel)
            .into_iter()
            .map(Unsent::id)
            .collect();
        self.unsent.retain(|id, _| shown.contains(id));
        let uploads: Vec<UploadKey> = self
            .sync
            .uploads()
            .into_iter()
            .map(|upload| upload.key)
            .collect();
        let ended: Vec<String> = {
            let mut pictures = self.unsent_pictures.borrow_mut();
            let ended = pictures
                .iter()
                .filter(|(key, _)| !uploads.contains(key))
                .map(|(_, url)| url.clone())
                .collect();
            pictures.retain(|key, _| uploads.contains(key));
            ended
        };
        for url in ended {
            Media::release_local(&url, cx);
        }
    }

    /// The rows, under the newest message; `None` when nothing waits.
    pub(super) fn unsent_rows(&self, cx: &App) -> Option<AnyElement> {
        let store = self.sync.store();
        let messages = unsent(&store, self.channel);
        if messages.is_empty() {
            return None;
        }
        let uploads = self.sync.uploads();
        let rows: Vec<AnyElement> = messages
            .into_iter()
            .map(|message| self.unsent_row(message, &store, &uploads, cx))
            .collect();
        Some(
            v_flex()
                .id("unsent-messages")
                .role(Role::List)
                .aria_label(tr::pending::label())
                .w_full()
                .pb_2()
                .children(rows)
                .test_support()
                .into_any_element(),
        )
    }

    fn unsent_row(
        &self,
        message: Unsent,
        store: &RecordStore,
        uploads: &[Upload],
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let id = message.id();
        let request = self.unsent.get(&id);
        let busy = request.is_some_and(|request| request.pending);
        let community = store
            .channel(self.channel)
            .and_then(|channel| channel.community);
        let me = store.my_user_id().and_then(|me| store.user(me));
        let color =
            me.and_then(|me| crate::manage::colors::name_color(&self.sync, me.id, community, cx));
        let name: SharedString = me
            .map(|user| {
                community
                    .and_then(|community| store.nickname(community, user.id))
                    .unwrap_or_else(|| shown_name(user))
                    .to_owned()
            })
            .unwrap_or_default()
            .into();
        let picture = avatar(
            &name,
            me.and_then(|user| user.icon),
            AvatarSize::Md,
            &self.sync,
            cx,
        );
        let mine: Vec<&Upload> = message
            .attachments()
            .iter()
            .filter_map(|attachment| {
                uploads
                    .iter()
                    .find(|upload| upload.attachment == Some(*attachment))
            })
            .collect();
        let failed: Vec<&Upload> = mine
            .iter()
            .copied()
            .filter(|upload| matches!(upload.state, UploadState::Failed { .. }))
            .collect();
        let retriable: Vec<UploadKey> = failed
            .iter()
            .filter(|upload| {
                matches!(
                    upload.state,
                    UploadState::Failed {
                        retriable: true,
                        ..
                    }
                )
            })
            .map(|upload| upload.key)
            .collect();
        // One failure is said at a time: the first that trying again can put right, else the
        // first.
        let failure = failed
            .iter()
            .find(|upload| retriable.contains(&upload.key))
            .or(failed.first())
            .copied();
        let status = failed.is_empty().then(|| match message {
            Unsent::Scheduled(scheduled) => tr::pending::scheduling(i18n::date_time(
                self.io.local_time(scheduled.send_at.timestamp_millis()),
            )),
            Unsent::Held(_) if message.uploading() => tr::pending::uploading(),
            Unsent::Held(_) => tr::held::waiting(),
        });
        let content = message.content();
        let text = (!content.is_empty()).then(|| {
            if message.command() {
                div()
                    .w_full()
                    .text_size(message_text::BODY)
                    .child(content.to_owned())
                    .into_any_element()
            } else {
                // Its text as it will read once posted, under an id of its own: a held message's
                // spoilers are revealed apart from any message's.
                let drawing = Drawing {
                    message: MessageId(id.0),
                    store,
                    community,
                    hosts: &self.hosts,
                    revealed: &self.revealed,
                    on_click: self.on_click.clone(),
                    sync: Some(&self.sync),
                    loopback: self.loopback,
                    text: self.text,
                    mentions: &markdown::NO_MENTIONS,
                    channel: Some(self.channel),
                    pointed: None,
                    selectable: true,
                    // The caller's own, who is never the system account.
                    links: true,
                };
                div()
                    .w_full()
                    .text_size(message_text::BODY)
                    .child(markdown::body(
                        &aspen_client_markup::parse(content),
                        content,
                        &drawing,
                        cx,
                    ))
                    .into_any_element()
            }
        });
        let files = (!message.attachments().is_empty()).then(|| {
            h_flex()
                .flex_row_dir(cx)
                .id(key("unsent-files", id.0))
                .role(Role::List)
                .aria_label(tr::pending_attachments_label())
                .flex_wrap()
                .gap_2()
                .mt_1()
                .children(message.attachments().iter().map(|attachment| {
                    self.unsent_file(*attachment, uploads, message.uploading(), store, cx)
                }))
                .into_any_element()
        });
        let faded = if cx
            .try_global::<Look>()
            .is_some_and(|look| look.full_strength())
        {
            1.
        } else {
            FADED
        };
        let failed_words = failure.map(|upload| match &upload.state {
            UploadState::Failed { cause, .. } => match cause {
                FailureCause::Refused => tr::pending::failed::refused(&upload.name),
                FailureCause::Unreachable => tr::pending::failed::unreachable(&upload.name),
                FailureCause::Interrupted => tr::pending::failed::interrupted(&upload.name),
            },
            UploadState::Uploading { .. } => String::new(),
        });
        // Named by what it says and what holds it, for its buttons to be told from another's.
        let row_name = joined(
            [
                Some(crate::composer::line_of(content, store, community)),
                (!message.attachments().is_empty())
                    .then(|| tr::held::files(message.attachments().len())),
                status.clone(),
                failed_words.clone(),
            ]
            .into_iter()
            .flatten()
            .map(|part| on_one_line(&part)),
        );
        let failure_line = failure.zip(failed_words).map(|(upload, said)| {
            let reason = match &upload.state {
                UploadState::Failed { reason, .. } => reason.clone(),
                UploadState::Uploading { .. } => None,
            };
            h_flex()
                .flex_row_dir(cx)
                .id(key("unsent-failed", id.0))
                .role(Role::Alert)
                .items_start()
                .gap_1()
                .text_sm()
                .text_color(theme.danger)
                .child(Glyph::new(Icon::WarningCircle).small().mt_0p5())
                .child(v_flex().flex_1().min_w_0().child(said).children(reason))
                .into_any_element()
        });
        let error_line = request
            .and_then(|request| request.error.clone())
            .map(|error| {
                div()
                    .id(key("unsent-error", id.0))
                    .role(Role::Alert)
                    .text_sm()
                    .text_color(theme.danger)
                    .child(error)
                    .into_any_element()
            });
        // Taken back into the box while it is open here, and only with every file: one another
        // device is sending cannot be taken into this one's box.
        let editable = message.rewritable()
            && self.composer.read(cx).may_post(store)
            && message.attachments().iter().all(|attachment| {
                uploads
                    .iter()
                    .any(|upload| upload.attachment == Some(*attachment))
                    || store.attachment(*attachment).is_some()
            });
        let this = self.this.clone();
        let edit = (self.this.clone(), message.held().cloned());
        let attachments = message.attachments().to_vec();
        let scheduled = matches!(message, Unsent::Scheduled(_));
        let sync = self.sync.clone();
        let actions = h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_2()
            .when(!retriable.is_empty(), |row| {
                row.child(
                    Button::new(key("unsent-retry", id.0))
                        .outline()
                        .xsmall()
                        .label(tr::pending::retry())
                        .disabled(busy)
                        .on_click(move |_, _, _| {
                            for upload in &retriable {
                                sync.retry_upload(*upload);
                            }
                        }),
                )
            })
            .when(editable, |row| {
                row.child(
                    Button::new(key("unsent-edit", id.0))
                        .outline()
                        .xsmall()
                        .label(tr::pending::edit())
                        .disabled(busy)
                        .on_click(move |_, window, cx| {
                            let (this, held) = edit.clone();
                            let _ = this.update(cx, |conversation, cx| {
                                conversation.take_back_unsent(id, held, window, cx)
                            });
                        }),
                )
            })
            .child(
                Button::new(key("unsent-delete", id.0))
                    .outline()
                    .xsmall()
                    .label(tr::pending::delete())
                    .disabled(busy)
                    .on_click(move |_, _, cx| {
                        let attachments = attachments.clone();
                        let _ = this.update(cx, |conversation, cx| {
                            conversation.delete_unsent(id, scheduled, attachments, cx)
                        });
                    }),
            );
        v_flex()
            .id(key("unsent", id.0))
            .role(Role::ListItem)
            .aria_label(row_name)
            .w_full()
            .px_4()
            .pt_3()
            .gap_1()
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .w_full()
                    .items_start()
                    .gap_3()
                    .opacity(faded)
                    .child(
                        div()
                            .flex_none()
                            .size(super::AVATAR)
                            .mt_0p5()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(picture),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .flex_row_dir(cx)
                                    .flex_wrap()
                                    .gap_x_2()
                                    .items_baseline()
                                    .child(
                                        div()
                                            .id("unsent-author")
                                            .test_support()
                                            .text_size(message_text::BODY)
                                            .font_medium()
                                            .when_some(color, |name, color| name.text_color(color))
                                            .child(name),
                                    )
                                    .when(message.command(), |head| {
                                        head.child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(tr::held::kind::command()),
                                        )
                                    })
                                    .children(status.map(|status| {
                                        div()
                                            .id(key("unsent-status", id.0))
                                            .role(Role::Status)
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(status)
                                    })),
                            )
                            .children(text)
                            .children(files),
                    ),
            )
            .child(
                v_flex()
                    .ps(super::AVATAR + rems(0.75), cx)
                    .gap_1()
                    .children(failure_line)
                    .children(error_line)
                    .child(actions),
            )
            .into_any_element()
    }

    /// One file of a message not yet sent: on its way from this device, with how far it has come
    /// or that it failed; arrived; or, when neither is known here, on its way from another device.
    fn unsent_file(
        &self,
        attachment: AttachmentId,
        uploads: &[Upload],
        uploading: bool,
        store: &RecordStore,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let chip = |id: ElementId| {
            h_flex()
                .flex_row_dir(cx)
                .id(id)
                .role(Role::ListItem)
                .items_center()
                .gap_2()
                .p_1p5()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .text_sm()
        };
        let thumbnail = |src: &str, cx: &App| {
            let drawn = match Media::global(cx).picture(src, Fit::square(THUMBNAIL), cx) {
                Seen::Ready(image) => img(image)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .into_any_element(),
                Seen::Reading | Seen::Failed => div().into_any_element(),
            };
            div()
                .flex_none()
                .size(THUMBNAIL)
                .rounded(px(4.))
                .overflow_hidden()
                .bg(theme.muted)
                .child(drawn)
                .into_any_element()
        };
        let file_glyph = || {
            Glyph::new(Icon::File)
                .text_color(theme.muted_foreground)
                .into_any_element()
        };
        if let Some(upload) = uploads
            .iter()
            .find(|upload| upload.attachment == Some(attachment))
        {
            let picture = upload
                .body
                .as_ref()
                .filter(|_| is_image_type(&upload.mime_type))
                .map(|body| {
                    self.unsent_pictures
                        .borrow_mut()
                        .entry(upload.key)
                        .or_insert_with(|| Media::global(cx).hold_local(body.clone()))
                        .clone()
                });
            let name = plain_file_name(&upload.name);
            let below = match upload.state {
                UploadState::Uploading { sent } => {
                    Progress::new(key("unsent-progress", attachment.0))
                        .xsmall()
                        .mt_1()
                        .value(sent * 100.)
                        .accessibility_label(tr::uploading_file(&upload.name))
                        .into_any_element()
                }
                UploadState::Failed { .. } => div()
                    .text_xs()
                    .child(tr::upload_failed())
                    .into_any_element(),
            };
            let failed = matches!(upload.state, UploadState::Failed { .. });
            return chip(key("unsent-file", attachment.0))
                .when(failed, |chip| {
                    chip.border_color(theme.danger).text_color(theme.danger)
                })
                .child(match &picture {
                    Some(src) => thumbnail(src, cx),
                    None => file_glyph(),
                })
                .child(
                    v_flex()
                        .min_w_0()
                        .w(rems(10.))
                        .child(div().truncate().child(name))
                        .child(below),
                )
                .into_any_element();
        }
        let record = store.attachment(attachment);
        if record.is_none() {
            self.sync.ensure_attachment(attachment);
        }
        match record {
            None if uploading => chip(key("unsent-file", attachment.0))
                .child(file_glyph())
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(tr::pending::elsewhere()),
                )
                .into_any_element(),
            record => {
                let picture = record.and_then(|record| picture_src(record, false, self.loopback));
                chip(key("unsent-file", attachment.0))
                    .child(match &picture {
                        Some(src) => thumbnail(src, cx),
                        None => file_glyph(),
                    })
                    .child(
                        v_flex()
                            .min_w_0()
                            .max_w(rems(10.))
                            .child(
                                div().truncate().child(
                                    record
                                        .map(|record| plain_file_name(&record.file_name))
                                        .unwrap_or_default(),
                                ),
                            )
                            .child(
                                h_flex()
                                    .flex_row_dir(cx)
                                    .gap_1()
                                    .items_center()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(Glyph::new(Icon::Check).xsmall())
                                    .child(tr::pending::uploaded()),
                            ),
                    )
                    .into_any_element()
            }
        }
    }

    /// Cancels an unsent message with the deployment, and stops its files still on their way,
    /// which would arrive for nothing.
    /// Takes an unsent message back into the box (`takeBackIn`): `held` when the deployment
    /// holds it for its files, none when it is scheduled. What fails is said under it.
    fn take_back_unsent(
        &mut self,
        id: HeldMessageId,
        held: Option<HeldMessage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let request = self.unsent.entry(id).or_default();
        if request.pending {
            return;
        }
        request.pending = true;
        request.error = None;
        self.remeasure_foot();
        cx.notify();
        let taking = self.composer.update(cx, |composer, cx| match held {
            Some(held) => composer.take_back_held(held, window, cx),
            None => composer.take_back_scheduled(id, window, cx),
        });
        cx.spawn(async move |conversation, cx| {
            let result = taking.await;
            let _ = conversation.update(cx, |conversation, cx| {
                let request = conversation.unsent.entry(id).or_default();
                request.pending = false;
                request.error = result.err();
                conversation.remeasure_foot();
                cx.notify();
            });
        })
        .detach();
    }

    fn delete_unsent(
        &mut self,
        id: HeldMessageId,
        scheduled: bool,
        attachments: Vec<AttachmentId>,
        cx: &mut Context<Self>,
    ) {
        let request = self.unsent.entry(id).or_default();
        if request.pending {
            return;
        }
        request.pending = true;
        request.error = None;
        self.remeasure_foot();
        cx.notify();
        let sync = self.sync.clone();
        cx.spawn(async move |conversation, cx| {
            let result = if scheduled {
                sync.delete_scheduled(id).await
            } else {
                sync.cancel_held(id).await
            };
            if result.is_ok() {
                sync.discard_attachment_uploads(&attachments);
            }
            let _ = conversation.update(cx, |conversation, cx| {
                let base_url = conversation.sync.client().base_url().to_owned();
                let request = conversation.unsent.entry(id).or_default();
                request.pending = false;
                request.error = result
                    .err()
                    .map(|error| crate::failure::failure_text(&error, &base_url));
                conversation.remeasure_foot();
                cx.notify();
            });
        })
        .detach();
    }
}
