//! How far each user has read each channel, and so which channels hold something new for them.
//!
//! A read position is a message id rather than a reference to a message: ids are UUIDv7 and
//! ordered by time, so "read up to this id" stays exact after the message it names is deleted,
//! and deleting a message never writes here. Reading only moves a position forward, whichever
//! device reports it, and each move is published to the user's own subject as `channelRead` so
//! their other devices follow. Posting in a channel moves the poster's position to their
//! message. Several positions move in one request ([`mark_many_read`]), as when a user marks
//! everything read at once. Marking a channel unread ([`mark_unread`]) is the one way back,
//! published as `channelMarkedUnread`.
//!
//! Nothing a member's channels held before they joined (the community, or the DM) is unread to
//! them: until they have read past it, their position is that moment. A channel is unread while
//! it holds a message by someone else after the position; the caller's own messages, and those
//! of anyone they have blocked (`app::block`), never make a channel unread. A thread keeps a
//! position of its own, read only when asked for by name: until its reader has one there, it is
//! the moment they joined where the thread's parent belongs.
//!
//! Each read state also counts the unread messages that tag the caller (`app::mention`):
//! directly, through a role they hold now, or as everyone, up to [`MAX_COUNTED_MENTIONS`]. The
//! same messages are left out as for being unread.

use crate::context::GlobalServerContext;
use crate::t;
use crate::visibility::Visibility;
use crate::{ChannelId, CommunityId, EventScope, MessageId, UserId, publish_event};
use aspen_schema::{dm_recipient, message};
use aspen_wire::message_enum::server_event::ServerEvent;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel::sql_types::{Array, Nullable, Timestamptz, Uuid as PgUuid};
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};

/// Where a user has read a channel up to, and the newest message there by anyone else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadState {
    pub channel: ChannelId,
    /// A position among the channel's message ids: every message after it is unread. It may
    /// name a message that has since been deleted, or none at all when it is the moment the
    /// user joined.
    pub last_read: MessageId,
    /// The newest message after `last_read` written by neither the user nor anyone they have
    /// blocked, if there is one: the channel is unread exactly when there is.
    pub last_message: Option<MessageId>,
    /// How many of the unread messages tag the user, up to [`MAX_COUNTED_MENTIONS`].
    pub mentions: u32,
}

/// The position just before every message posted after `at`: the smallest UUIDv7 of its
/// millisecond.
pub(crate) fn position_at(at: DateTime<Utc>) -> MessageId {
    let millis = u64::try_from(at.timestamp_millis()).unwrap_or(0);
    MessageId(uuid::Builder::from_unix_timestamp_millis(millis, &[0; 10]).into_uuid())
}

#[derive(QueryableByName)]
struct Row {
    #[diesel(sql_type = PgUuid)]
    channel: ChannelId,
    #[diesel(sql_type = Nullable<PgUuid>)]
    last_read: Option<MessageId>,
    #[diesel(sql_type = Timestamptz)]
    joined_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<PgUuid>)]
    last_message: Option<MessageId>,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    mentions: i64,
}

impl From<Row> for ReadState {
    fn from(row: Row) -> Self {
        let joined = position_at(row.joined_at);
        ReadState {
            channel: row.channel,
            last_read: row.last_read.filter(|r| r.0 > joined.0).unwrap_or(joined),
            last_message: row.last_message,
            mentions: u32::try_from(row.mentions).unwrap_or(u32::MAX),
        }
    }
}

/// The most unread tags counted in one channel: a count this high reads as "this many or more",
/// which the apps show as "99+", and no read of a channel's tags goes further than it.
pub const MAX_COUNTED_MENTIONS: i64 = 100;

/// The user's read states for the listed channels, threads among them, in one query: only
/// channels they belong to (as a member of the community or a recipient of the DM, a thread's
/// parent's), never deleted ones. Everything is read from the channel's position on: the newest
/// message after it through the `(channel, id)` index, and its tags through `mention`'s indexes
/// on who is tagged (one branch each for the user, everyone, and each role the user holds), so
/// the work grows with what is unread and is cut off at [`MAX_COUNTED_MENTIONS`].
async fn read(
    conn: &mut AsyncPgConnection,
    user: UserId,
    channels: &[ChannelId],
) -> crate::Result<Vec<ReadState>> {
    let rows: Vec<Row> = diesel::sql_query(
        r#"
        SELECT c.id AS channel,
               rs.message AS last_read,
               j.joined_at,
               m.id AS last_message,
               COALESCE(mc.mentions, 0) AS mentions
        FROM channel c
        LEFT JOIN community_user cu ON cu.community = c.community AND cu."user" = $1
        LEFT JOIN dm_recipient dr
            ON dr.channel = COALESCE(c.parent_channel, c.id) AND dr."user" = $1
        LEFT JOIN read_state rs ON rs.channel = c.id AND rs."user" = $1
        CROSS JOIN LATERAL (
            SELECT COALESCE(cu.joined_at, dr.joined_at) AS joined_at
        ) j
        CROSS JOIN LATERAL (
            SELECT GREATEST(rs.message, aspen_uuid_floor(j.joined_at)) AS after
        ) p
        LEFT JOIN LATERAL (
            SELECT message.id FROM message
            WHERE message.channel = c.id
              AND message.id > p.after
              AND message.deleted_at IS NULL
              AND message.author <> $1
              AND NOT EXISTS (
                  SELECT 1 FROM user_block
                  WHERE user_block.blocker = $1 AND user_block.blocked = message.author
              )
            ORDER BY message.id DESC
            LIMIT 1
        ) m ON true
        LEFT JOIN LATERAL (
            SELECT count(*) AS mentions FROM (
                SELECT tagged.id
                FROM (
                    SELECT mn.message FROM mention mn
                    WHERE mn.target_user = $1 AND mn.channel = c.id AND mn.message > p.after
                    UNION
                    SELECT mn.message FROM mention mn
                    WHERE mn.everyone AND mn.channel = c.id AND mn.message > p.after
                    UNION
                    SELECT mn.message
                    FROM community_member_role r
                    JOIN community_role cr ON cr.id = r.role AND cr.deleted_at IS NULL
                    JOIN mention mn ON mn.target_role = r.role
                    WHERE r."user" = $1 AND r.community = c.community
                      AND mn.channel = c.id AND mn.message > p.after
                ) t
                JOIN message tagged ON tagged.id = t.message
                WHERE tagged."timestamp" > j.joined_at
                  AND tagged.deleted_at IS NULL
                  AND tagged.author <> $1
                  AND NOT EXISTS (
                      SELECT 1 FROM user_block
                      WHERE user_block.blocker = $1 AND user_block.blocked = tagged.author
                  )
                LIMIT $3
            ) counted
        ) mc ON true
        WHERE c.id = ANY($2)
          AND c.deleted_at IS NULL
          AND (cu."user" IS NOT NULL OR dr."user" IS NOT NULL)
        "#,
    )
    .bind::<PgUuid, _>(user.0)
    .bind::<Array<PgUuid>, _>(channels.iter().map(|c| c.0).collect::<Vec<_>>())
    .bind::<diesel::sql_types::BigInt, _>(MAX_COUNTED_MENTIONS)
    .load(conn)
    .await?;
    Ok(rows.into_iter().map(ReadState::from).collect())
}

/// The tags of the user left in each of `channels` past their positions, as [`read`] counts
/// them, read on `conn` inside the transaction that moved those positions, for the `channelRead`
/// announcing each. A channel the user does not belong to, which [`read`] leaves out, has none.
async fn tags_left(
    conn: &mut AsyncPgConnection,
    user: UserId,
    channels: &[ChannelId],
) -> crate::Result<std::collections::HashMap<ChannelId, u32>> {
    Ok(read(conn, user, channels)
        .await?
        .into_iter()
        .map(|state| (state.channel, state.mentions))
        .collect())
}

/// The read state of every channel of `visible`'s communities that its user may view.
pub async fn read_communities_read_states(
    state: &GlobalServerContext,
    visible: &crate::visibility::Visibility,
) -> crate::Result<Vec<ReadState>> {
    let mut conn = state.connection_pool.get().await?;
    read(conn.as_mut(), visible.user(), &visible.visible_channels()).await
}

/// The user's read state of each of `channels` they belong to.
pub async fn read_channels_read_states(
    state: &GlobalServerContext,
    user: UserId,
    channels: &[ChannelId],
) -> crate::Result<Vec<ReadState>> {
    let mut conn = state.connection_pool.get().await?;
    read(conn.as_mut(), user, channels).await
}

/// The user's read state of one channel or thread; not found for one they do not belong to or
/// may not view.
pub async fn read_read_state(
    state: &GlobalServerContext,
    user: UserId,
    channel: ChannelId,
) -> crate::Result<ReadState> {
    {
        let mut conn = state.connection_pool.get().await?;
        crate::permissions::channel_access(state, conn.as_mut(), user, channel).await?;
    }
    read_channels_read_states(state, user, &[channel])
        .await?
        .into_iter()
        .next()
        .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))
}

/// Moves the user's position in `channel` forward to `message`, publishing `channelRead` when
/// it moved, on `conn`, which is expected to be inside the caller's transaction. A position
/// already at or past `message` is left alone. Returns whether it moved.
pub async fn advance(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    user: UserId,
    channel: ChannelId,
    message: MessageId,
) -> crate::Result<bool> {
    // Inserts the position, or moves an existing one, but only ever forward.
    let written = diesel::sql_query(
        r#"
        INSERT INTO read_state ("user", channel, message) VALUES ($1, $2, $3)
        ON CONFLICT ("user", channel) DO UPDATE SET message = excluded.message
        WHERE read_state.message < excluded.message
        "#,
    )
    .bind::<PgUuid, _>(user.0)
    .bind::<PgUuid, _>(channel.0)
    .bind::<PgUuid, _>(message.0)
    .execute(conn)
    .await?;
    if written == 0 {
        return Ok(false);
    }
    let mentions = tags_left(conn, user, &[channel]).await?;
    publish_event(
        state,
        conn,
        EventScope::User(user),
        &ServerEvent::ChannelRead {
            channel,
            last_read: message,
            mentions: Some(mentions.get(&channel).copied().unwrap_or(0)),
        },
    )
    .await?;
    Ok(true)
}

/// Records that the user has read `channel` up to `message`, a message of that channel,
/// deleted or not. A position already past it stays where it is.
pub async fn mark_read(
    state: &GlobalServerContext,
    user: UserId,
    channel_id: ChannelId,
    message_id: MessageId,
) -> crate::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    crate::permissions::channel_access(state, conn.as_mut(), user, channel_id).await?;
    let in_channel: bool = diesel::select(diesel::dsl::exists(
        message::table.filter(
            message::id
                .eq(message_id)
                .and(message::channel.eq(channel_id)),
        ),
    ))
    .get_result(conn.as_mut())
    .await?;
    if !in_channel {
        return Err(crate::Error::Diesel(diesel::result::Error::NotFound));
    }
    conn.transaction(|conn| {
        async move {
            advance(state, conn.as_mut(), user, channel_id, message_id).await?;
            Ok::<_, crate::Error>(())
        }
        .scope_boxed()
    })
    .await
}

/// Where marking a channel unread starts it ([`mark_unread`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnreadFrom {
    /// A message of the channel, not deleted.
    Message(MessageId),
    /// The newest message by neither the user nor anyone they blocked, among the channel's
    /// newest [`NEWEST_LOOKED_AT`].
    Newest,
}

/// How many of a channel's newest messages marking it unread from its newest looks through for
/// one by someone else ([`UnreadFrom::Newest`]).
pub const NEWEST_LOOKED_AT: i64 = 100;

/// The position just before `message`: it and every later message are after it. A position
/// need name no message, so this one is exact whatever ids the messages around it have.
fn just_before(message: MessageId) -> MessageId {
    MessageId(uuid::Uuid::from_u128(message.0.as_u128().saturating_sub(1)))
}

#[derive(QueryableByName)]
struct Found {
    #[diesel(sql_type = PgUuid)]
    id: MessageId,
}

/// The message `from` names in `channel`, if it is one the user may mark unread from.
async fn unread_start(
    conn: &mut AsyncPgConnection,
    user: UserId,
    channel: ChannelId,
    from: UnreadFrom,
) -> crate::Result<Option<MessageId>> {
    match from {
        UnreadFrom::Message(message_id) => Ok(message::table
            .select(message::id)
            .filter(message::id.eq(message_id))
            .filter(message::channel.eq(channel))
            .filter(message::deleted_at.is_null())
            .first(conn)
            .await
            .optional()?),
        UnreadFrom::Newest => {
            let found: Option<Found> = diesel::sql_query(
                r#"
                SELECT newest.id FROM (
                    SELECT id, author FROM message
                    WHERE channel = $2 AND deleted_at IS NULL
                    ORDER BY id DESC
                    LIMIT $3
                ) newest
                WHERE newest.author <> $1
                  AND NOT EXISTS (
                      SELECT 1 FROM user_block
                      WHERE user_block.blocker = $1 AND user_block.blocked = newest.author
                  )
                ORDER BY newest.id DESC
                LIMIT 1
                "#,
            )
            .bind::<PgUuid, _>(user.0)
            .bind::<PgUuid, _>(channel.0)
            .bind::<diesel::sql_types::BigInt, _>(NEWEST_LOOKED_AT)
            .get_result(conn)
            .await
            .optional()?;
            Ok(found.map(|f| f.id))
        }
    }
}

/// Marks `channel_id` unread for the user from `from` on, the one way a position moves back:
/// it is set just before that message, wherever it was, and published as `channelMarkedUnread`
/// with the read state that results. Nothing from before the user joined becomes unread, since
/// joining still bounds what is unread. A message not of the channel, or deleted, is not
/// found; a channel whose newest messages are all the user's own, or of people they blocked,
/// is refused with `validation`.
pub async fn mark_unread(
    state: &GlobalServerContext,
    user: UserId,
    channel_id: ChannelId,
    from: UnreadFrom,
) -> crate::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    crate::permissions::channel_access(state, conn.as_mut(), user, channel_id).await?;
    let Some(start) = unread_start(conn.as_mut(), user, channel_id, from).await? else {
        return Err(match from {
            UnreadFrom::Message(_) => crate::Error::Diesel(diesel::result::Error::NotFound),
            UnreadFrom::Newest => {
                crate::Error::Validation(t!("nothingToMarkUnread", count = NEWEST_LOOKED_AT))
            }
        });
    };
    conn.transaction(|conn| {
        async move {
            diesel::sql_query(
                r#"
                INSERT INTO read_state ("user", channel, message) VALUES ($1, $2, $3)
                ON CONFLICT ("user", channel) DO UPDATE SET message = excluded.message
                "#,
            )
            .bind::<PgUuid, _>(user.0)
            .bind::<PgUuid, _>(channel_id.0)
            .bind::<PgUuid, _>(just_before(start).0)
            .execute(conn.as_mut())
            .await?;
            let now = read(conn.as_mut(), user, &[channel_id])
                .await?
                .into_iter()
                .next()
                .ok_or(crate::Error::Diesel(diesel::result::Error::NotFound))?;
            publish_event(
                state,
                conn,
                EventScope::User(user),
                &ServerEvent::ChannelMarkedUnread {
                    channel: channel_id,
                    last_read: now.last_read,
                    last_message: now.last_message,
                    mentions: now.mentions,
                },
            )
            .await?;
            Ok::<_, crate::Error>(())
        }
        .scope_boxed()
    })
    .await
}

/// The most positions one request may move ([`mark_many_read`]), and so the most `channelRead`
/// events one publishes.
pub const MAX_MARKED: usize = aspen_wire::limits::LIMITS.read_positions_per_request as usize;

/// A channel, DM, or thread, and a message of it its reader has seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub channel: ChannelId,
    pub message: MessageId,
}

#[derive(QueryableByName)]
struct Listed {
    #[diesel(sql_type = PgUuid)]
    id: ChannelId,
    #[diesel(sql_type = PgUuid)]
    home: ChannelId,
    #[diesel(sql_type = Nullable<PgUuid>)]
    community: Option<CommunityId>,
}

#[derive(QueryableByName)]
struct Moved {
    #[diesel(sql_type = PgUuid)]
    channel: ChannelId,
    #[diesel(sql_type = PgUuid)]
    message: MessageId,
}

/// One position for each channel of `positions`, the furthest named for it.
fn furthest(positions: &[Position]) -> Vec<Position> {
    let mut by_channel: std::collections::HashMap<ChannelId, MessageId> =
        std::collections::HashMap::new();
    for position in positions {
        by_channel
            .entry(position.channel)
            .and_modify(|held| *held = (*held).max(position.message))
            .or_insert(position.message);
    }
    by_channel
        .into_iter()
        .map(|(channel, message)| Position { channel, message })
        .collect()
}

/// Records that the user has read each of `positions`, at most [`MAX_MARKED`] of them, as
/// [`mark_read`] records one, publishing `channelRead` for each that moved. A position is
/// passed over, not refused, when its channel is not one the user may read or its message is
/// not of that channel: what a client marks read together may have lost a channel since it was
/// listed.
pub async fn mark_many_read(
    state: &GlobalServerContext,
    user: UserId,
    positions: &[Position],
) -> crate::Result<()> {
    if positions.len() > MAX_MARKED {
        return Err(crate::Error::Validation(t!(
            "tooManyReadPositions",
            max = MAX_MARKED
        )));
    }
    let positions = furthest(positions);
    if positions.is_empty() {
        return Ok(());
    }
    let channels: Vec<uuid::Uuid> = positions.iter().map(|p| p.channel.0).collect();
    let mut conn = state.connection_pool.get().await?;
    // Each listed channel with where it is read: a thread in its parent, and the community
    // that parent is in.
    let listed: Vec<Listed> = diesel::sql_query(
        r#"
        SELECT c.id,
               COALESCE(c.parent_channel, c.id) AS home,
               COALESCE(p.community, c.community) AS community
        FROM channel c
        LEFT JOIN channel p ON p.id = c.parent_channel
        WHERE c.id = ANY($1) AND c.deleted_at IS NULL AND p.deleted_at IS NULL
        "#,
    )
    .bind::<Array<PgUuid>, _>(&channels)
    .load(conn.as_mut())
    .await?;
    let memberships = crate::events::memberships(conn.as_mut(), user).await?;
    let mut communities: Vec<CommunityId> = listed
        .iter()
        .filter_map(|c| c.community)
        .filter(|community| memberships.contains(community))
        .collect();
    communities.sort_unstable();
    communities.dedup();
    let dms: Vec<ChannelId> = dm_recipient::table
        .select(dm_recipient::channel)
        .filter(dm_recipient::user.eq(user))
        .filter(
            dm_recipient::channel.eq_any(
                listed
                    .iter()
                    .filter(|c| c.community.is_none())
                    .map(|c| c.home),
            ),
        )
        .load(conn.as_mut())
        .await?;
    drop(conn);
    let visible = Visibility::load(state, user, &communities).await?;
    let readable: std::collections::HashSet<ChannelId> = listed
        .iter()
        .filter(|c| match c.community {
            Some(community) => communities.contains(&community) && visible.can_view(c.home),
            None => dms.contains(&c.home),
        })
        .map(|c| c.id)
        .collect();
    let (channels, messages): (Vec<uuid::Uuid>, Vec<uuid::Uuid>) = positions
        .iter()
        .filter(|p| readable.contains(&p.channel))
        .map(|p| (p.channel.0, p.message.0))
        .unzip();
    if channels.is_empty() {
        return Ok(());
    }
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            // Only positions whose message is of their channel are written, and each only
            // forward, as `advance` writes one.
            let moved: Vec<Moved> = diesel::sql_query(
                r#"
                INSERT INTO read_state ("user", channel, message)
                SELECT $1, p.channel, p.message
                FROM unnest($2::uuid[], $3::uuid[]) AS p(channel, message)
                JOIN message m ON m.id = p.message AND m.channel = p.channel
                ON CONFLICT ("user", channel) DO UPDATE SET message = excluded.message
                WHERE read_state.message < excluded.message
                RETURNING channel, message
                "#,
            )
            .bind::<PgUuid, _>(user.0)
            .bind::<Array<PgUuid>, _>(&channels)
            .bind::<Array<PgUuid>, _>(&messages)
            .load(conn.as_mut())
            .await?;
            let channels: Vec<ChannelId> = moved.iter().map(|moved| moved.channel).collect();
            let mentions = tags_left(conn, user, &channels).await?;
            for Moved { channel, message } in moved {
                publish_event(
                    state,
                    conn,
                    EventScope::User(user),
                    &ServerEvent::ChannelRead {
                        channel,
                        last_read: message,
                        mentions: Some(mentions.get(&channel).copied().unwrap_or(0)),
                    },
                )
                .await?;
            }
            Ok::<_, crate::Error>(())
        }
        .scope_boxed()
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn a_join_is_read_before_everything_posted_after_it() {
        let joined = Utc.with_ymd_and_hms(2026, 9, 28, 12, 0, 0).unwrap();
        let position = position_at(joined);
        let later = uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            u64::try_from(joined.timestamp()).unwrap(),
            1_000_000,
        ));
        let earlier = uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            u64::try_from(joined.timestamp()).unwrap() - 1,
            0,
        ));
        assert!(later > position.0);
        assert!(earlier < position.0);
    }

    #[test]
    fn a_channel_named_twice_keeps_its_furthest_position() {
        let channel = ChannelId::new();
        let (older, newer) = (MessageId::new(), MessageId::new());
        let positions = [
            Position {
                channel,
                message: newer.max(older),
            },
            Position {
                channel,
                message: newer.min(older),
            },
        ];
        assert_eq!(
            furthest(&positions),
            vec![Position {
                channel,
                message: newer.max(older),
            }]
        );
    }

    #[test]
    fn marking_unread_puts_the_message_after_the_position() {
        let message = MessageId::new();
        let before = just_before(message);
        assert!(before < message);
        assert_eq!(before.0.as_u128() + 1, message.0.as_u128());
    }

    #[test]
    fn a_position_from_before_joining_counts_from_the_join() {
        let old = MessageId::new();
        let joined_at = Utc::now() + chrono::Duration::seconds(5);
        let state = ReadState::from(Row {
            channel: ChannelId::new(),
            last_read: Some(old),
            joined_at,
            last_message: None,
            mentions: 0,
        });
        assert_eq!(state.last_read, position_at(joined_at));
    }
}
