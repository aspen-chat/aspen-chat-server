//! The moderation log (`moderation_log`): each use of Moderate any community that the
//! community's own permissions would not have allowed, every reading of a DM by someone not in
//! it, each ban from the deployment and its lifting, each warning, deletion, nickname cleared,
//! and profile reset a report's review gave (`app::report`), and how the log is read back with
//! what its ids name.

use crate::context::GlobalServerContext;
use crate::cursor::{List, Paged};
use crate::message::MessageKind;
use crate::{AttachmentId, ChannelId, CommunityId, MessageId, PollId, UserId};
use aspen_schema::moderation_log;
use diesel::prelude::*;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use serde::Serialize;
use std::collections::HashMap;
use utoipa::ToSchema;

/// One action for the moderation log, named there as `spec/moderation_actions.json` lists it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, strum::IntoStaticStr, strum::VariantArray, strum::EnumString,
)]
#[strum(serialize_all = "camelCase")]
pub enum ModerationAction {
    ReadDm,
    DeleteMessage,
    RemoveAttachment,
    RemoveReaction,
    RemoveMember,
    BanMember,
    LiftBan,
    /// A ban's deletion of the person's recent messages; the subject is the person.
    DeleteRecentMessages,
    RenameChannel,
    DeleteChannel,
    RenameCommunity,
    DeleteCommunity,
    /// Everything a deleted community held erased, as its takedown from the dashboard asked
    /// (`app::community_takedown`).
    EraseCommunity,
    RemoveWriteIn,
    /// A poll closed before its deadline; the subject is the poll.
    ClosePoll,
    /// A ban from the deployment (`app::user_ban`); the subject is the person.
    BanUser,
    LiftUserBan,
    /// A warning sent in reviewing a report; the subject is the person warned.
    WarnUser,
    /// A profile reset in reviewing a report; the subject is the person.
    ResetProfile,
    /// A member's nickname cleared, in their community or in reviewing a report of it; the
    /// subject is the person.
    ClearNickname,
    /// The messages around a reported message in a DM, read in reviewing the report; the
    /// subject is the reported message.
    ReadReportContext,
    /// Someone's DMs listed, to open one; the subject is the person.
    ListDms,
    /// Evidence deleted outright from the terminal (`aspen-chat-server attachments purge`,
    /// `app::attachment::evidence::purge`); the subject is the message it was in or taken off
    /// and the attachment, and the entry is an operator's.
    PurgeAttachment,
}

/// Writes a moderator's action to the moderation log, and to the server's own log.
/// `subject` names what was acted on beyond the community and channel: a message, a user.
pub async fn log_moderation(
    conn: &mut AsyncPgConnection,
    actor: UserId,
    action: ModerationAction,
    community: Option<CommunityId>,
    channel: Option<ChannelId>,
    subject: Option<String>,
) -> crate::Result<()> {
    let action: &'static str = action.into();
    tracing::info!(
        actor = %actor.0,
        action,
        community = ?community.map(|c| c.0),
        channel = ?channel.map(|c| c.0),
        subject = ?subject,
        "deployment moderation"
    );
    diesel::insert_into(moderation_log::table)
        .values((
            moderation_log::id.eq(uuid::Uuid::now_v7()),
            moderation_log::actor.eq(Some(actor)),
            moderation_log::action.eq(action),
            moderation_log::community.eq(community),
            moderation_log::channel.eq(channel),
            moderation_log::subject.eq(subject),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

/// Writes an operator's action from the terminal to the moderation log, as an operator's
/// (`ActorKind::Operator`) and with no actor, since no account took it, and to the server's own
/// log.
pub async fn log_operator_moderation(
    conn: &mut AsyncPgConnection,
    action: ModerationAction,
    community: Option<CommunityId>,
    channel: Option<ChannelId>,
    subject: Option<String>,
) -> crate::Result<()> {
    let action: &'static str = action.into();
    tracing::info!(
        action,
        community = ?community.map(|c| c.0),
        channel = ?channel.map(|c| c.0),
        subject = ?subject,
        "deployment moderation from the terminal"
    );
    diesel::insert_into(moderation_log::table)
        .values((
            moderation_log::id.eq(uuid::Uuid::now_v7()),
            moderation_log::actor.eq(None::<UserId>),
            moderation_log::by_operator.eq(true),
            moderation_log::action.eq(action),
            moderation_log::community.eq(community),
            moderation_log::channel.eq(channel),
            moderation_log::subject.eq(subject),
        ))
        .execute(conn)
        .await?;
    Ok(())
}

/// Who took an action of the moderation log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum ActorKind {
    /// The account the entry's `actor` names.
    User,
    /// An operator, with a command from the terminal; the entry names no account.
    Operator,
    /// An account whose record is gone; the entry no longer names it.
    DeletedAccount,
}

impl ActorKind {
    /// Who an entry says acted, from its row: whether an operator command wrote it, and the
    /// actor it still names.
    fn of(by_operator: bool, actor: Option<UserId>) -> Self {
        match (by_operator, actor) {
            (true, _) => ActorKind::Operator,
            (false, Some(_)) => ActorKind::User,
            (false, None) => ActorKind::DeletedAccount,
        }
    }
}

/// One entry of the moderation log, with what its ids name.
#[derive(Debug, Clone)]
pub struct ModerationEntry {
    pub id: uuid::Uuid,
    pub actor: Option<UserId>,
    pub actor_kind: ActorKind,
    pub action: String,
    pub community: Option<CommunityId>,
    pub channel: Option<ChannelId>,
    pub subject: Option<String>,
    pub at: chrono::DateTime<chrono::Utc>,
    pub details: ModerationDetails,
}

/// What an entry of the moderation log names, as it stands when the log is read, so its reader
/// sees names rather than ids. Whatever is no longer found is left out, and the entry's own ids
/// remain.
#[aspen_wire::sent]
#[derive(Debug, Clone, Default, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModerationDetails {
    /// The entry's community; `null` when it names none, or it is no longer found.
    pub community: Option<LoggedCommunity>,
    /// The entry's channel; `null` when it names none, or it is no longer found.
    pub channel: Option<LoggedChannel>,
    /// The person acted on: a member removed, someone banned from the deployment or let back,
    /// warned, or whose profile was reset, or whoever's reaction was removed.
    pub user: Option<UserId>,
    /// The message acted on or read: deleted, stripped of an attachment or a reaction, or the
    /// poll a write-in was taken from.
    pub message: Option<LoggedMessage>,
    /// The reaction removed.
    pub emoji: Option<String>,
    /// The removed attachment's file name.
    pub attachment: Option<String>,
    /// The removed write-in's text.
    pub write_in: Option<String>,
    /// The name a community or channel was given.
    pub renamed_to: Option<String>,
}

/// A community a moderation log entry names, as it stands when the log is read.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LoggedCommunity {
    /// Its name now.
    pub name: String,
    /// Whether it has been deleted.
    pub deleted: bool,
}

/// A channel a moderation log entry names, as it stands when the log is read.
#[aspen_wire::sent]
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LoggedChannel {
    /// Its name now; empty for a thread or a DM.
    pub name: String,
    /// What kind of channel it is.
    pub ty: crate::channel::ChannelType,
    /// Whether it has been deleted.
    pub deleted: bool,
    /// The channel a thread belongs to; `null` for any other channel.
    pub parent_channel: Option<ChannelId>,
    /// A DM's people, who name it, since a DM has no name of its own.
    pub recipients: Vec<UserId>,
}

/// A message a moderation log entry names, as it stands when the log is read.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LoggedMessage {
    /// The message's id.
    pub id: MessageId,
    /// The channel it is in.
    pub channel: ChannelId,
    /// Who posted it.
    pub author: UserId,
    /// Whether it has been deleted.
    pub deleted: bool,
}

/// What an entry's `subject` names, which depends on its action.
#[derive(Debug, Clone, PartialEq)]
enum Subject {
    User(UserId),
    Message(MessageId),
    Attachment(MessageId, AttachmentId),
    Reaction(MessageId, String, UserId),
    WriteIn(PollId, i32),
    /// A poll itself, named in the log by the message it is shown in.
    Poll(PollId),
    Name(String),
}

/// Reads a `subject` as `log_moderation`'s callers write it for `action`.
fn subject_of(action: &str, subject: &str) -> Option<Subject> {
    let id = |text: &str| uuid::Uuid::parse_str(text).ok();
    match action.parse::<ModerationAction>().ok()? {
        ModerationAction::RemoveMember
        | ModerationAction::BanMember
        | ModerationAction::LiftBan
        | ModerationAction::DeleteRecentMessages
        | ModerationAction::BanUser
        | ModerationAction::LiftUserBan
        | ModerationAction::WarnUser
        | ModerationAction::ResetProfile
        | ModerationAction::ClearNickname
        | ModerationAction::ListDms => Some(Subject::User(UserId(id(subject)?))),
        ModerationAction::DeleteMessage
        | ModerationAction::ReadDm
        | ModerationAction::ReadReportContext => Some(Subject::Message(MessageId(id(subject)?))),
        ModerationAction::RemoveAttachment | ModerationAction::PurgeAttachment => {
            let (message, attachment) = subject.split_once('/')?;
            Some(Subject::Attachment(
                MessageId(id(message)?),
                AttachmentId(id(attachment)?),
            ))
        }
        ModerationAction::RemoveReaction => {
            let (message, rest) = subject.split_once('/')?;
            let (emoji, author) = rest.rsplit_once('/')?;
            Some(Subject::Reaction(
                MessageId(id(message)?),
                emoji.to_string(),
                UserId(id(author)?),
            ))
        }
        ModerationAction::ClosePoll => Some(Subject::Poll(PollId(id(subject)?))),
        ModerationAction::RemoveWriteIn => {
            let (poll, option) = subject.split_once('/')?;
            Some(Subject::WriteIn(PollId(id(poll)?), option.parse().ok()?))
        }
        ModerationAction::RenameChannel | ModerationAction::RenameCommunity => {
            Some(Subject::Name(subject.to_string()))
        }
        ModerationAction::DeleteChannel
        | ModerationAction::DeleteCommunity
        | ModerationAction::EraseCommunity => None,
    }
}

/// An entry as the table keeps it: its id, actor, whether an operator made it, action,
/// community, channel, subject, and time.
type LogRow = (
    uuid::Uuid,
    Option<UserId>,
    bool,
    String,
    Option<CommunityId>,
    Option<ChannelId>,
    Option<String>,
    chrono::DateTime<chrono::Utc>,
);

/// The most entries one page of the log holds.
pub const MAX_PAGE: i64 = 100;

/// The place a moderation log cursor holds: the id of the last entry of the page before, which
/// is all the log is ordered by.
fn log_position(cursor: &str) -> crate::Result<uuid::Uuid> {
    crate::cursor::decode(List::ModerationLog, cursor)
}

/// One page of the log's rows, newest first by id through the primary key, after `after`, and
/// the cursor of the next.
async fn log_page(
    conn: &mut AsyncPgConnection,
    after: Option<uuid::Uuid>,
    limit: i64,
) -> crate::Result<Paged<LogRow>> {
    let limit = limit.clamp(1, MAX_PAGE);
    let mut query = moderation_log::table
        .select((
            moderation_log::id,
            moderation_log::actor,
            moderation_log::by_operator,
            moderation_log::action,
            moderation_log::community,
            moderation_log::channel,
            moderation_log::subject,
            moderation_log::at,
        ))
        .order(moderation_log::id.desc())
        .limit(limit + 1)
        .into_boxed();
    if let Some(after) = after {
        query = query.filter(moderation_log::id.lt(after));
    }
    let rows: Vec<LogRow> = query.load(conn).await?;
    Ok(crate::cursor::cut(
        List::ModerationLog,
        rows,
        limit as usize,
        |last| last.0,
    ))
}

/// A page of the moderation log, newest first: at most `limit` entries (up to [`MAX_PAGE`]),
/// after the place `cursor` holds when given, which is the `next_cursor` of the page before,
/// each with what its ids name, read one query per kind of record for the whole page.
pub async fn read_moderation_log(
    state: &GlobalServerContext,
    cursor: Option<&str>,
    limit: i64,
) -> crate::Result<Paged<ModerationEntry>> {
    use aspen_schema::{attachment, channel, community, dm_recipient, message, poll_option};
    let after = cursor.map(log_position).transpose()?;
    let mut conn = state.connection_pool.get().await?;
    let Paged {
        items: rows,
        next_cursor,
    } = log_page(conn.as_mut(), after, limit).await?;
    let subjects: Vec<Option<Subject>> = rows
        .iter()
        .map(|(_, _, _, action, _, _, subject, _)| {
            subject.as_deref().and_then(|s| subject_of(action, s))
        })
        .collect();

    let community_ids: Vec<CommunityId> = rows.iter().filter_map(|r| r.4).collect();
    let communities: HashMap<CommunityId, LoggedCommunity> = community::table
        .select((
            community::id,
            community::name,
            community::deleted_at.is_not_null(),
        ))
        .filter(community::id.eq_any(&community_ids))
        .load::<(CommunityId, String, bool)>(conn.as_mut())
        .await?
        .into_iter()
        .map(|(id, name, deleted)| (id, LoggedCommunity { name, deleted }))
        .collect();

    let mut message_ids: Vec<MessageId> = Vec::new();
    let mut poll_ids: Vec<PollId> = Vec::new();
    let mut attachment_ids: Vec<AttachmentId> = Vec::new();
    for subject in subjects.iter().flatten() {
        match subject {
            Subject::Message(id) | Subject::Reaction(id, _, _) => message_ids.push(*id),
            Subject::Attachment(id, attachment) => {
                message_ids.push(*id);
                attachment_ids.push(*attachment);
            }
            Subject::WriteIn(poll, _) | Subject::Poll(poll) => poll_ids.push(*poll),
            Subject::User(_) | Subject::Name(_) => {}
        }
    }
    let messages: Vec<(MessageId, ChannelId, UserId, bool, Option<PollId>)> = message::table
        .select((
            message::id,
            message::channel,
            message::author,
            message::deleted_at.is_not_null(),
            message::poll,
        ))
        .filter(
            // A poll's entry links the message it is shown in, never its `poll_closed` notice,
            // which `message_poll_shown_once` finds by this very condition.
            message::id.eq_any(&message_ids).or(message::kind
                .eq(MessageKind::Poll)
                .and(message::poll.eq_any(&poll_ids))),
        )
        .load(conn.as_mut())
        .await?;
    let logged = |(id, channel, author, deleted, _): &(
        MessageId,
        ChannelId,
        UserId,
        bool,
        Option<PollId>,
    )| {
        LoggedMessage {
            id: *id,
            channel: *channel,
            author: *author,
            deleted: *deleted,
        }
    };
    let by_id: HashMap<MessageId, LoggedMessage> =
        messages.iter().map(|m| (m.0, logged(m))).collect();
    let by_poll: HashMap<PollId, LoggedMessage> = messages
        .iter()
        .filter_map(|m| m.4.map(|poll| (poll, logged(m))))
        .collect();
    let attachments: HashMap<AttachmentId, String> = attachment::table
        .select((attachment::id, attachment::file_name))
        .filter(attachment::id.eq_any(&attachment_ids))
        .load(conn.as_mut())
        .await?
        .into_iter()
        .collect();
    let write_ins: HashMap<(PollId, i32), String> = poll_option::table
        .select((poll_option::poll, poll_option::index, poll_option::label))
        .filter(poll_option::poll.eq_any(&poll_ids))
        .load::<(PollId, i32, String)>(conn.as_mut())
        .await?
        .into_iter()
        .map(|(poll, index, label)| ((poll, index), label))
        .collect();

    let channel_ids: Vec<ChannelId> = rows.iter().filter_map(|r| r.5).collect();
    let channels: Vec<(
        ChannelId,
        String,
        crate::channel::ChannelType,
        bool,
        Option<ChannelId>,
    )> = channel::table
        .select((
            channel::id,
            channel::name,
            channel::ty,
            channel::deleted_at.is_not_null(),
            channel::parent_channel,
        ))
        .filter(channel::id.eq_any(&channel_ids))
        .load(conn.as_mut())
        .await?;
    let mut recipients: HashMap<ChannelId, Vec<UserId>> = HashMap::new();
    for (channel, user) in dm_recipient::table
        .select((dm_recipient::channel, dm_recipient::user))
        .filter(dm_recipient::channel.eq_any(&channel_ids))
        .order((dm_recipient::channel, dm_recipient::joined_at))
        .load::<(ChannelId, UserId)>(conn.as_mut())
        .await?
    {
        recipients.entry(channel).or_default().push(user);
    }
    let channels: HashMap<ChannelId, LoggedChannel> = channels
        .into_iter()
        .map(|(id, name, ty, deleted, parent_channel)| {
            let channel = LoggedChannel {
                name,
                ty,
                deleted,
                parent_channel,
                recipients: recipients.remove(&id).unwrap_or_default(),
            };
            (id, channel)
        })
        .collect();

    let items = rows
        .into_iter()
        .zip(subjects)
        .map(
            |((id, actor, by_operator, action, community, channel, subject, at), named)| {
                let mut details = ModerationDetails {
                    community: community.and_then(|c| communities.get(&c).cloned()),
                    channel: channel.and_then(|c| channels.get(&c).cloned()),
                    ..ModerationDetails::default()
                };
                match named {
                    Some(Subject::User(user)) => details.user = Some(user),
                    Some(Subject::Message(message)) => {
                        details.message = by_id.get(&message).cloned()
                    }
                    Some(Subject::Attachment(message, attachment)) => {
                        details.message = by_id.get(&message).cloned();
                        details.attachment = attachments.get(&attachment).cloned();
                    }
                    Some(Subject::Reaction(message, emoji, author)) => {
                        details.message = by_id.get(&message).cloned();
                        details.emoji = Some(emoji);
                        details.user = Some(author);
                    }
                    Some(Subject::Name(name)) => details.renamed_to = Some(name),
                    Some(Subject::WriteIn(poll, option)) => {
                        details.message = by_poll.get(&poll).cloned();
                        details.write_in = write_ins.get(&(poll, option)).cloned();
                    }
                    Some(Subject::Poll(poll)) => {
                        details.message = by_poll.get(&poll).cloned();
                    }
                    None => {}
                }
                ModerationEntry {
                    id,
                    actor,
                    actor_kind: ActorKind::of(by_operator, actor),
                    action,
                    community,
                    channel,
                    subject,
                    at,
                    details,
                }
            },
        )
        .collect();
    Ok(Paged { items, next_cursor })
}

#[cfg(test)]
mod database_tests {
    use super::*;
    use diesel_async::{AsyncConnection, SimpleAsyncConnection};

    fn entry(n: u8) -> uuid::Uuid {
        format!("ffffffff-ffff-7fff-bfff-ffffffffff{n:02x}")
            .parse()
            .unwrap()
    }

    /// Which entries one page holds, by their numbers, and the next page's cursor.
    async fn page(
        conn: &mut AsyncPgConnection,
        cursor: Option<&str>,
        limit: i64,
    ) -> (Vec<u8>, Option<String>) {
        let page = log_page(conn, cursor.map(|c| log_position(c).unwrap()), limit)
            .await
            .unwrap();
        let entries = page
            .items
            .into_iter()
            .map(|row| (1..=u8::MAX).find(|n| entry(*n) == row.0).unwrap())
            .collect();
        (entries, page.next_cursor)
    }

    /// The log pages by its entries' ids, newest first, and its last page says it is the last
    /// however many it holds.
    #[tokio::test]
    async fn the_log_pages_to_a_last_page_that_is_full() {
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        // The log is the deployment's, so the test's entries are the only ones only once the
        // rest are gone, for as long as its transaction lasts.
        conn.batch_execute("DELETE FROM moderation_log")
            .await
            .unwrap();
        for n in 1..=5 {
            conn.batch_execute(&format!(
                "INSERT INTO moderation_log (id, action, at) VALUES ('{}', 'banUser', now())",
                entry(n)
            ))
            .await
            .unwrap();
        }
        let (entries, cursor) = page(&mut conn, None, 2).await;
        assert_eq!(entries, [5, 4]);
        // The fourth, which the cursor was made from, is gone.
        conn.batch_execute(&format!(
            "DELETE FROM moderation_log WHERE id = '{}'",
            entry(4)
        ))
        .await
        .unwrap();
        let (entries, cursor) = page(&mut conn, cursor.as_deref(), 2).await;
        assert_eq!(entries, [3, 2]);
        assert!(cursor.is_some());
        let (entries, cursor) = page(&mut conn, cursor.as_deref(), 2).await;
        assert_eq!(entries, [1]);
        assert_eq!(cursor, None);
        let (entries, cursor) = page(&mut conn, None, 4).await;
        assert_eq!(entries, [5, 3, 2, 1]);
        assert_eq!(cursor, None);
    }

    #[test]
    fn a_cursor_of_no_log_is_refused() {
        let refused =
            |cursor: &str| matches!(log_position(cursor), Err(crate::Error::Validation(_)));
        assert!(refused("garbage"));
        // An entry's id as it is, which is not a cursor.
        assert!(refused(&entry(1).to_string()));
        // A place of another shape, and a cursor of the record of file offers, whose place
        // is an id alone too.
        assert!(refused(&crate::cursor::encode(
            List::ModerationLog,
            &(1_i64, entry(1))
        )));
        assert!(refused(&crate::cursor::encode(List::FileOffers, &entry(1))));
        assert!(!refused(&crate::cursor::encode(
            List::ModerationLog,
            &entry(1)
        )));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each action's subject reads back as what its caller wrote, an emoji with a slash in its
    /// neighbours included, and a subject that does not parse names nothing.
    #[test]
    fn subjects_read_back_by_action() {
        let a = "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b";
        let b = "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5c";
        let id = |text: &str| uuid::Uuid::parse_str(text).unwrap();
        assert_eq!(
            subject_of("removeMember", a),
            Some(Subject::User(UserId(id(a))))
        );
        assert_eq!(
            subject_of("liftUserBan", a),
            Some(Subject::User(UserId(id(a))))
        );
        assert_eq!(
            subject_of("readDm", a),
            Some(Subject::Message(MessageId(id(a))))
        );
        assert_eq!(
            subject_of("removeAttachment", &format!("{a}/{b}")),
            Some(Subject::Attachment(MessageId(id(a)), AttachmentId(id(b))))
        );
        assert_eq!(
            subject_of("removeReaction", &format!("{a}/👍🏽/{b}")),
            Some(Subject::Reaction(
                MessageId(id(a)),
                "👍🏽".into(),
                UserId(id(b))
            ))
        );
        assert_eq!(
            subject_of("removeWriteIn", &format!("{a}/3")),
            Some(Subject::WriteIn(PollId(id(a)), 3))
        );
        assert_eq!(subject_of("deleteMessage", "not an id"), None);
        assert_eq!(
            subject_of("renameChannel", "a new / name"),
            Some(Subject::Name("a new / name".into()))
        );
        assert_eq!(subject_of("deleteChannel", a), None);
        assert_eq!(subject_of("somethingNew", a), None);
    }

    /// An operator's entry is told from one whose actor's record is gone by what wrote it, not
    /// by its action: both name no account.
    #[test]
    fn an_entry_says_who_acted() {
        let someone = UserId(uuid::Uuid::from_u128(1));
        assert_eq!(ActorKind::of(false, Some(someone)), ActorKind::User);
        assert_eq!(ActorKind::of(false, None), ActorKind::DeletedAccount);
        assert_eq!(ActorKind::of(true, None), ActorKind::Operator);
        assert_eq!(
            serde_json::to_value(ActorKind::DeletedAccount).unwrap(),
            "deletedAccount"
        );
    }

    /// The log's action names are the ones `spec/moderation_actions.json` lists, which the
    /// client names in its dashboard.
    #[test]
    fn moderation_actions_match_the_spec() {
        #[derive(serde::Deserialize)]
        struct Spec {
            actions: Vec<String>,
        }
        let spec: Spec =
            serde_json::from_str(include_str!("../../../spec/moderation_actions.json")).unwrap();
        let names: Vec<String> = <ModerationAction as strum::VariantArray>::VARIANTS
            .iter()
            .map(|action| <&str>::from(*action).to_string())
            .collect();
        assert_eq!(names, spec.actions);
    }
}
