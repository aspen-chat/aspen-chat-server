//! What a held message waits for, and what it is: messages, and the other things that wait for
//! a channel's mana (`app::message::held`, `app::mana::queue`); and a message scheduled for
//! later as its author's apps hold it (`app::message::scheduled`).

use crate::{AttachmentId, ChannelId, HeldMessageId, MessageId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// What a held message waits for before it is posted.
#[crate::open]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = diesel::sql_types::Text)
)]
pub enum HeldWaiting {
    /// Its attachments' previews, being made.
    Preview,
    /// Its channel's mana: the channel is busy, and it waits its turn.
    Mana,
    /// The time its author scheduled it for, or, having failed, its author's decision.
    Scheduled,
    /// Its files: it was sent while some were still uploading, and waits for each to be
    /// confirmed.
    Uploads,
}

crate::wire_name_traits!(HeldWaiting);
#[cfg(feature = "database")]
crate::text_sql_traits!(HeldWaiting);

/// What a held message is. A `message` or a `command` waits for its files to be uploaded, and
/// then for their previews; the rest wait only for mana.
#[crate::open]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = diesel::sql_types::Text)
)]
pub enum HeldKind {
    Message,
    /// A slash command, as its invocation was given.
    Command,
    /// An edit of the author's message `target`.
    Edit,
    /// A poll, as it was asked for; its duration counts from when it is posted.
    Poll,
    /// The echo of the author's thread reply `target` to the thread's parent.
    Echo,
}

crate::wire_name_traits!(HeldKind);
#[cfg(feature = "database")]
crate::text_sql_traits!(HeldKind);

/// How a scheduled message stands.
#[crate::open]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ScheduledStatus {
    /// It was scheduled while some of its files were still uploading, and waits for each to be
    /// confirmed; it is then `scheduled`, or posted if `sendAt` has come meanwhile.
    Uploading,
    /// It is posted at `sendAt`.
    Scheduled,
    /// Its time came while its channel was busy, and it waits its turn for the channel's mana,
    /// however long that takes.
    WaitingForMana,
    /// It could not be posted, `failure` says why, and it is kept for its author to schedule
    /// again or delete.
    Failed,
}

/// Something its author sent that is held, as their apps show it waiting: a message or a
/// command sent while its files were still uploading, until each is confirmed; a message while
/// a preview of one of its attachments is being made; or, its channel being busy, a message,
/// command, edit, poll, or echo waiting its turn for the channel's mana. `heldMessageChanged` carries it when what it waits for changes;
/// `heldMessagePosted` names the message it becomes (an edit's, the message it changed);
/// `heldMessageFailed` says why it was dropped instead; and `heldMessageCancelled` that its
/// author cancelled it.
// See `app::message::held` and `app::mana`.
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeldMessage {
    /// The held message's id, which the events about it name.
    pub id: HeldMessageId,
    /// Where it is posted; for an echo, the thread's parent.
    pub channel_id: ChannelId,
    /// Its text: a message's, a command's as shown, an edit's new text, or a poll's question.
    pub content: String,
    /// Its files, in the order shown.
    pub attachments: Vec<AttachmentId>,
    /// Whether a thread reply is also shown in the thread's parent channel, as `echoToParent`
    /// asked when it was sent.
    pub echo_to_parent: bool,
    /// The message it replies to, which it is posted replying to; `null` for none.
    pub reply_to: Option<MessageId>,
    /// Whether it tags the author of `replyTo`; absent from a deployment that predates replies.
    #[serde(default)]
    #[schema(required = false)]
    pub tag_replied: bool,
    /// When it was held.
    pub held_at: DateTime<Utc>,
    /// What it waits for now.
    pub waiting: HeldWaiting,
    /// What it is.
    pub kind: HeldKind,
    /// The message an edit changes, or a thread reply an echo copies; `null` for the other
    /// kinds.
    pub target: Option<MessageId>,
    /// Whether it was sent while its files were still uploading, which stays true once they
    /// are all there: the author's apps show such a message where it will be posted, not yet
    /// sent, until it is. Absent from a deployment that never holds a message for its uploads.
    #[serde(default)]
    #[schema(required = false)]
    pub awaited_uploads: bool,
}

/// A message its author scheduled for later, which only they are told of until it is
/// posted. `scheduledMessageChanged` carries it whenever it changes;
/// `heldMessagePosted` names the message it becomes, `heldMessageCancelled` says it was deleted
/// before then, and `heldMessageFailed` that it was dropped because its author can no longer
/// see where it would go.
// See `app::message::scheduled`.
#[crate::sent]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledMessage {
    /// The scheduled message's id, which the events about it name.
    pub id: HeldMessageId,
    /// Where it is posted: a channel, a thread, or a DM.
    pub channel_id: ChannelId,
    /// Its text, in Markdown.
    pub content: String,
    /// Its files, in the order shown.
    pub attachments: Vec<AttachmentId>,
    /// The message it replies to, which it is posted replying to; `null` for none.
    pub reply_to: Option<MessageId>,
    /// Whether it tags the author of `replyTo`.
    pub tag_replied: bool,
    /// When it is posted; once `status` is no longer `scheduled`, when it was to be.
    pub send_at: DateTime<Utc>,
    /// How it stands.
    pub status: ScheduledStatus,
    /// Why it could not be posted, in the language it was scheduled in; with `status` `failed`
    /// only.
    pub failure: Option<String>,
}
