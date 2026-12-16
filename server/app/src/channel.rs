use crate::category::Category;
use crate::community::Community;
use crate::context::GlobalServerContext;
use crate::link_preview::load_previews;
use crate::message::{Message, MessageWithRelations};
use crate::moderation_log::{ModerationAction, log_moderation};
use crate::permissions::{Permissions, missing, require_member, to_names};
use crate::role::GrantedOverride;
use crate::t;
use crate::{
    CategoryId, ChannelId, CommunityId, EventScope, Loadable, MaybeLoaded, MessageId, UserId,
    publish_event,
};
use aspen_schema::{channel, message};
pub use aspen_wire::channel::ChannelType;
use aspen_wire::message_enum;
use aspen_wire::message_enum::request::{ChannelCreateRequest, ChannelUpdateRequest};
use aspen_wire::message_enum::server_event::{ChannelEvent, ChannelOverrideEvent, ServerEvent};
use diesel::{
    AsChangeset, BoolExpressionMethods, CombineDsl, ExpressionMethods, Insertable, QueryDsl,
    Queryable, Selectable, SelectableHelper,
};
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use vecmap::VecMap;

/// `text COLLATE "C"`: text compared by its bytes, which in the database's UTF-8 is by code point
/// whatever its locale, as Rust compares `str` and as the clients compare names.
#[derive(Debug, Clone, Copy, diesel::query_builder::QueryId, diesel::expression::ValidGrouping)]
pub(crate) struct ByCodePoint<T>(pub(crate) T);

impl<T> diesel::Expression for ByCodePoint<T>
where
    T: diesel::Expression<SqlType = diesel::sql_types::Text>,
{
    type SqlType = diesel::sql_types::Text;
}

impl<T> diesel::query_builder::QueryFragment<diesel::pg::Pg> for ByCodePoint<T>
where
    T: diesel::query_builder::QueryFragment<diesel::pg::Pg>,
{
    fn walk_ast<'b>(
        &'b self,
        mut out: diesel::query_builder::AstPass<'_, 'b, diesel::pg::Pg>,
    ) -> diesel::QueryResult<()> {
        self.0.walk_ast(out.reborrow())?;
        out.push_sql(" COLLATE \"C\"");
        Ok(())
    }
}

impl<T, QS> diesel::AppearsOnTable<QS> for ByCodePoint<T>
where
    T: diesel::AppearsOnTable<QS>,
    Self: diesel::Expression,
{
}

impl<T, QS> diesel::SelectableExpression<QS> for ByCodePoint<T>
where
    T: diesel::SelectableExpression<QS>,
    Self: diesel::AppearsOnTable<QS>,
{
}

/// The order channels are listed in, within a community or a category: by sort index, then by
/// name by code point, then by id, so channels of equal sort index read in one order from every
/// read, and the clients that order what they hold order them alike.
pub(crate) type ListedOrder = (
    diesel::helper_types::Asc<channel::sort_index>,
    diesel::helper_types::Asc<ByCodePoint<channel::name>>,
    diesel::helper_types::Asc<channel::id>,
);

pub(crate) fn listed_order() -> ListedOrder {
    (
        channel::sort_index.asc(),
        ByCodePoint(channel::name).asc(),
        channel::id.asc(),
    )
}

#[derive(Debug, Clone, Selectable, Insertable, Queryable)]
#[diesel(table_name=channel)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct Channel {
    pub id: ChannelId,
    pub community: Option<MaybeLoaded<Community>>,
    pub parent_category: Option<MaybeLoaded<Category>>,
    pub name: String,
    pub ty: ChannelType,
    pub sort_index: i32,
    pub deleted_at: Option<chrono::DateTime<chrono::Utc>>,
    pub parent_channel: Option<ChannelId>,
    pub starter_message: Option<MessageId>,
    pub reply_count: i32,
    pub last_reply_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The two people of a one-to-one DM, as `app::dm::pair_key` writes them; `None` otherwise.
    pub dm_key: Option<String>,
    /// For a channel of a kind a plugin adds, the plugin and the kind
    /// (`org.example.forums:board`); `None` otherwise.
    pub plugin_type: Option<String>,
    /// A community channel's own mana settings (`app::mana`); `None` follows the deployment's.
    pub mana_recharge: Option<i32>,
    pub mana_max: Option<i32>,
}

/// The channel's wire record. `recipients` are a DM's or group DM's people, empty for any other
/// channel.
pub fn record(c: &Channel, recipients: Vec<UserId>) -> message_enum::Channel {
    message_enum::Channel {
        id: c.id,
        parent_category: c.parent_category.as_ref().map(MaybeLoaded::id).copied(),
        community: c.community.as_ref().map(MaybeLoaded::id).copied(),
        name: c.name.clone(),
        sort_index: c.sort_index,
        ty: c.ty,
        parent_channel: c.parent_channel,
        starter_message: c.starter_message,
        reply_count: c.reply_count,
        last_reply_at: c.last_reply_at,
        recipients,
        plugin_type: c.plugin_type.clone(),
        mana_recharge: c.mana_recharge.and_then(|n| u32::try_from(n).ok()),
        mana_max: c.mana_max.and_then(|n| u32::try_from(n).ok()),
    }
}

impl Loadable for Channel {
    type Id = ChannelId;

    async fn load_from_db(state: &GlobalServerContext, id: Self::Id) -> crate::Result<Self> {
        let channel = channel::table
            .select(Channel::as_select())
            .filter(
                channel::dsl::id
                    .eq(id)
                    .and(channel::dsl::deleted_at.is_null()),
            )
            .first(&mut state.connection_pool.get().await?)
            .await?;
        Ok(channel)
    }

    fn id(&self) -> &Self::Id {
        &self.id
    }
}

/// Makes a text or voice channel in a community, or one of a kind a plugin running there adds,
/// which takes Manage channels there, with the overrides it starts with, each on the terms
/// setting it afterwards would take.
pub async fn create_channel(
    state: &GlobalServerContext,
    caller: UserId,
    request: ChannelCreateRequest,
) -> super::error::Result<Channel> {
    let Some(community) = request.community else {
        return Err(crate::Error::Validation(t!("channelNeedsCommunity")));
    };
    let name = channel_name(&request.name)?;
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let access = require_member(conn.as_mut(), caller, community).await?;
            access.require(Permissions::MANAGE_CHANNELS)?;
            if let Some(category) = request.parent_category {
                ensure_category_of(conn.as_mut(), &access, category, community).await?;
            }
            if let Some(plugin_type) = &request.plugin_type {
                crate::plugin::channel_type::check(state, conn.as_mut(), community, plugin_type)
                    .await?;
            }
            let overrides = crate::role::check_initial_overrides(
                conn.as_mut(),
                &access,
                request.overrides.as_deref().unwrap_or_default(),
            )
            .await?;
            let new = NewChannel {
                name,
                sort_index: request.sort_index,
                ty: request.ty,
                community,
                parent_category: request.parent_category,
                plugin_type: request.plugin_type,
                mana_recharge: request.mana_recharge,
                mana_max: request.mana_max,
            };
            insert_channel(state, conn.as_mut(), new, &overrides).await
        }
        .scope_boxed()
    })
    .await
}

/// Refuses, as not found, a category that is not a live one of `community` that `access`'s
/// holder may view.
async fn ensure_category_of(
    conn: &mut AsyncPgConnection,
    access: &crate::permissions::CommunityAccess,
    category_id: CategoryId,
    community: CommunityId,
) -> crate::Result<()> {
    use aspen_schema::category;
    category::table
        .select(category::id)
        .filter(
            category::id
                .eq(category_id)
                .and(category::community.eq(community))
                .and(category::deleted_at.is_null()),
        )
        .first::<CategoryId>(conn)
        .await?;
    // A channel filed in a category takes its overrides, so only someone who may view the
    // category (`app::category::viewed_category`) files one there; to anyone else it is not
    // found, as it is everywhere.
    if !crate::permissions::in_category(conn, access, category_id)
        .await?
        .contains(Permissions::VIEW_CHANNEL)
    {
        return Err(crate::Error::Diesel(diesel::result::Error::NotFound));
    }
    Ok(())
}

/// A text or voice channel, or one of a plugin's kinds, to be made in a community.
pub struct NewChannel {
    pub name: String,
    pub sort_index: i32,
    pub ty: ChannelType,
    pub community: CommunityId,
    pub parent_category: Option<CategoryId>,
    /// For `ChannelType::Plugin`, the plugin's kind, which the caller has checked.
    pub plugin_type: Option<String>,
    /// Its own mana settings, checked here against the deployment's.
    pub mana_recharge: Option<u32>,
    pub mana_max: Option<u32>,
}

/// Writes a new text or voice channel with its overrides and announces it, inside the caller's
/// transaction.
pub async fn insert_channel(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    new: NewChannel,
    overrides: &[GrantedOverride],
) -> crate::Result<Channel> {
    let NewChannel {
        name,
        sort_index,
        ty,
        community,
        parent_category,
        plugin_type,
        mana_recharge,
        mana_max,
    } = new;
    crate::mana::check_channel_settings(
        crate::mana::PoolSettings::deployment(&state.settings()),
        mana_recharge,
        mana_max,
    )?;
    // Threads, DMs, and group DMs have endpoints of their own, which set what they need; a
    // plugin's channel names its kind, and nothing else does.
    match (ty, &plugin_type) {
        (ChannelType::Text | ChannelType::Voice, None) | (ChannelType::Plugin, Some(_)) => {}
        (ChannelType::Plugin, None) => {
            return Err(crate::Error::Validation(t!("pluginTypeMissing")));
        }
        _ => return Err(crate::Error::Validation(t!("channelTypeNotCreatable"))),
    }
    crate::community::ensure_room_for_channel(conn, community).await?;
    let channel = Channel {
        id: ChannelId::new(),
        community: Some(MaybeLoaded::NotLoaded(community)),
        parent_category: parent_category.map(MaybeLoaded::NotLoaded),
        ty,
        sort_index,
        name,
        deleted_at: None,
        parent_channel: None,
        starter_message: None,
        reply_count: 0,
        last_reply_at: None,
        dm_key: None,
        plugin_type,
        mana_recharge: mana_recharge.map(stored),
        mana_max: mana_max.map(stored),
    };
    diesel::insert_into(channel::table)
        .values(&channel)
        .execute(conn)
        .await?;
    crate::role::insert_initial_overrides(state, conn, channel.id, overrides).await?;
    // Published as the channel's own event, after its overrides, so it reaches only those who
    // may view it: each feed's model of the community applies the overrides as they pass, and
    // judges the creation by them.
    let event = ServerEvent::Channel(ChannelEvent::Create(record(&channel, Vec::new())));
    let scope = EventScope::ChannelDefinition {
        channel: channel.id,
        departed: None,
    };
    crate::publish_event(state, conn, scope.clone(), &event).await?;
    // The overrides' first copies reached no reader, since nobody views a channel a feed's
    // model does not know yet (`app::event_feed::may_read`); published again after the
    // creation, they reach exactly those who received it. A client and a model that apply an
    // override twice hold what they would from once.
    let repeated = overrides
        .iter()
        .map(|o| {
            (
                scope.clone(),
                ServerEvent::ChannelOverride(ChannelOverrideEvent::Create(
                    message_enum::ChannelOverride {
                        channel: channel.id,
                        role: o.role,
                        allow: to_names(o.allow),
                        deny: to_names(o.deny),
                    },
                )),
            )
        })
        .collect();
    crate::events::publish_events(state, conn, repeated).await?;
    if ty == ChannelType::Text {
        crate::default_channel::channel_created(state, conn, community, channel.id).await?;
    }
    Ok(channel)
}

/// A channel's wire record, with its recipients when it is a DM or group DM.
pub async fn read_channel(
    state: &GlobalServerContext,
    caller: UserId,
    id: ChannelId,
) -> crate::error::Result<message_enum::Channel> {
    let mut conn = state.connection_pool.get().await?;
    let channel = channel::table
        .select(Channel::as_select())
        .filter(channel::id.eq(id).and(channel::deleted_at.is_null()))
        .first(conn.as_mut())
        .await?;
    // A DM's record, which a deployment moderator's list of someone's DMs already shows them.
    crate::permissions::channel_access_moderating(state, conn.as_mut(), caller, id).await?;
    let recipients = if matches!(channel.ty, ChannelType::Dm | ChannelType::GroupDm) {
        crate::events::dm_recipients(conn.as_mut(), id).await?
    } else {
        Vec::new()
    };
    Ok(record(&channel, recipients))
}

/// The wire records of the channels named in `ids` that still exist, a DM's or group DM's with
/// its people. Two queries however many there are.
pub async fn read_channels(
    state: &GlobalServerContext,
    ids: &[ChannelId],
) -> crate::error::Result<Vec<message_enum::Channel>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut conn = state.connection_pool.get().await?;
    let channels: Vec<Channel> = channel::table
        .select(Channel::as_select())
        .filter(channel::id.eq_any(ids).and(channel::deleted_at.is_null()))
        .load(conn.as_mut())
        .await?;
    let mut recipients = crate::events::dms_recipients(conn.as_mut(), ids).await?;
    Ok(channels
        .iter()
        .map(|c| record(c, recipients.remove(&c.id).unwrap_or_default()))
        .collect())
}

/// Every live channel the user of `visible` may view in its communities, including those filed
/// under a category, ordered by community and then as listed (`listed_order`). This is the batch
/// a client needs to render the channel tree of every community it belongs to in one request.
pub async fn read_communities_channels(
    state: &GlobalServerContext,
    visible: &crate::visibility::Visibility,
) -> crate::error::Result<Vec<crate::channel::Channel>> {
    let communities = visible.communities();
    if communities.is_empty() {
        return Ok(Vec::new());
    }
    let mut conn = state.connection_pool.get().await?;
    Ok(communities_channels(conn.as_mut(), communities)
        .await?
        .into_iter()
        .filter(|c| visible.can_view(c.id))
        .collect())
}

/// Every live channel of `communities` but their threads, by community and then as listed.
/// `channel_community_live` bounds it.
async fn communities_channels(
    conn: &mut AsyncPgConnection,
    communities: &[CommunityId],
) -> crate::error::Result<Vec<Channel>> {
    Ok(channel::table
        .select(Channel::as_select())
        .filter(
            channel::community
                .eq_any(communities)
                // Threads record their community too, but belong under their parent channel.
                .and(channel::parent_channel.is_null())
                .and(channel::deleted_at.is_null()),
        )
        .order_by(channel::community.asc())
        .then_order_by(listed_order())
        .load(conn)
        .await?)
}

/// The top-level channels of a community the caller may view.
pub async fn read_community_channels(
    state: &GlobalServerContext,
    caller: UserId,
    community: CommunityId,
) -> crate::error::Result<Vec<crate::channel::Channel>> {
    let mut conn = state.connection_pool.get().await?;
    require_member(conn.as_mut(), caller, community).await?;
    let visibility = crate::visibility::Visibility::load(state, caller, &[community]).await?;
    let channels = channel::table
        .select(crate::channel::Channel::as_select())
        .filter(
            channel::community
                .eq(community)
                .and(channel::parent_category.is_null())
                .and(channel::parent_channel.is_null())
                .and(channel::deleted_at.is_null()),
        )
        .order_by(listed_order())
        .load::<crate::channel::Channel>(conn.as_mut())
        .await?
        .into_iter()
        .filter(|c| visibility.can_view(c.id))
        .collect();
    Ok(channels)
}

/// Upper bound on the number of messages a single read returns.
pub const MAX_MESSAGES_QUERIED: u32 = aspen_wire::limits::LIMITS.messages_per_read;

/// Which slice of a channel's history to read. Message ids are UUIDv7 and therefore sort
/// chronologically, so every window is a keyset range over the id column.
#[derive(Debug, Clone, Copy)]
pub enum MessageWindow {
    /// The newest `limit` messages.
    Latest { limit: u32 },
    /// Up to `limit` messages older than `anchor`, excluding `anchor` itself.
    Before { anchor: MessageId, limit: u32 },
    /// Up to `limit` messages newer than `anchor`, excluding `anchor` itself.
    After { anchor: MessageId, limit: u32 },
    /// `anchor` itself plus up to `radius` messages on either side of it, oldest first,
    /// `radius` read as at most half of [`MAX_MESSAGES_QUERIED`].
    Around { anchor: MessageId, radius: u32 },
}

/// A window of a channel's history, and whether the channel holds messages beyond each end of
/// it.
pub struct MessagesRead {
    pub messages: Vec<MessageWithRelations>,
    /// Whether the channel holds messages older than these.
    pub more_before: bool,
    /// Whether the channel holds messages newer than these.
    pub more_after: bool,
}

/// Cuts `rows`, read with a limit of `limit + 1` in order of distance from where the read
/// began, to `limit`, and says whether a row past them was read.
fn cut_side<T>(rows: &mut Vec<T>, limit: usize) -> bool {
    let more = rows.len() > limit;
    rows.truncate(limit);
    more
}

/// The ids of `window` and whether there are messages beyond each end of them, of the channel's
/// messages as `in_channel` filters them. Each direction a window reads is read one row past
/// what it returns, which is what says whether more lie that way; the direction a window does
/// not read is its anchor's side, answered as having more, except that nothing is newer than
/// the latest.
async fn window_rows(
    conn: &mut AsyncPgConnection,
    id: ChannelId,
    window: MessageWindow,
) -> crate::error::Result<(Vec<Message>, bool, bool)> {
    let query = message::table
        .select(Message::as_select())
        .filter(message::channel.eq(id).and(message::deleted_at.is_null()));
    let page = |limit: u32| limit.min(MAX_MESSAGES_QUERIED) as usize;
    Ok(match window {
        MessageWindow::Latest { limit } => {
            let mut rows: Vec<Message> = query
                .limit(page(limit) as i64 + 1)
                .order_by(message::id.desc())
                .load(conn)
                .await?;
            let more_before = cut_side(&mut rows, page(limit));
            (rows, more_before, false)
        }
        MessageWindow::Before { anchor, limit } => {
            let mut rows: Vec<Message> = query
                .limit(page(limit) as i64 + 1)
                .filter(message::id.lt(anchor))
                .order_by(message::id.desc())
                .load(conn)
                .await?;
            let more_before = cut_side(&mut rows, page(limit));
            (rows, more_before, true)
        }
        MessageWindow::After { anchor, limit } => {
            let mut rows: Vec<Message> = query
                .limit(page(limit) as i64 + 1)
                .filter(message::id.gt(anchor))
                .order_by(message::id.asc())
                .load(conn)
                .await?;
            let more_after = cut_side(&mut rows, page(limit));
            (rows, true, more_after)
        }
        MessageWindow::Around { anchor, radius } => {
            let radius = radius.min(MAX_MESSAGES_QUERIED / 2) as usize;
            let around: Vec<Message> = query
                .limit(radius as i64 + 2)
                .filter(message::id.le(anchor))
                .order_by(message::id.desc())
                .union(
                    query
                        .limit(radius as i64 + 1)
                        .filter(message::id.gt(anchor))
                        .order_by(message::id.asc()),
                )
                .load(conn)
                .await?;
            // A union's rows come in no order of their own: each side is put in the order it
            // was read in, nearest the anchor first, and cut there.
            let (mut older, mut newer): (Vec<Message>, Vec<Message>) =
                around.into_iter().partition(|message| message.id <= anchor);
            older.sort_unstable_by_key(|message| std::cmp::Reverse(message.id));
            newer.sort_unstable_by_key(|message| message.id);
            // The older side holds the anchor too.
            let more_before = cut_side(&mut older, radius + 1);
            let more_after = cut_side(&mut newer, radius);
            older.reverse();
            older.extend(newer);
            (older, more_before, more_after)
        }
    })
}

pub async fn read_channel_messages(
    state: &GlobalServerContext,
    caller: UserId,
    id: ChannelId,
    window: MessageWindow,
) -> crate::error::Result<MessagesRead> {
    let mut conn = state.connection_pool.get().await?;
    // Reading a DM one is not in is moderation, and every such reading is logged. The check
    // finds a deleted channel not found.
    crate::permissions::channel_access_reading(state, conn.as_mut(), caller, id, None).await?;
    let (messages, more_before, more_after) = window_rows(conn.as_mut(), id, window).await?;
    Ok(MessagesRead {
        messages: with_relations(state, conn.as_mut(), messages).await?,
        more_before,
        more_after,
    })
}

/// `messages` with their attachments and link previews, in the order given.
pub async fn with_relations(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    messages: Vec<Message>,
) -> crate::error::Result<Vec<MessageWithRelations>> {
    let message_ids: Vec<MessageId> = messages.iter().map(|m| m.id).collect();
    let message_attachments = crate::message::attachments_of_many(conn, &message_ids).await?;
    // Link previews live in a separate child table; batch-load them by
    // message id so we don't N+1 the query for larger backfills.
    let mut previews_by_id = load_previews(conn, state.media_store.as_ref(), &message_ids).await?;
    let mut ret = messages
        .into_iter()
        .map(|message| {
            let link_previews = previews_by_id.remove(&message.id).unwrap_or_default();
            (
                message.id,
                MessageWithRelations {
                    message,
                    attachments: Vec::new(),
                    link_previews,
                },
            )
        })
        .collect::<VecMap<_, _>>();
    for attachment in message_attachments {
        if let Some(entry) = ret.get_mut(&attachment.0) {
            entry.attachments.push(attachment.1);
        }
    }
    Ok(ret.into_values().collect())
}

use aspen_schema::pin;

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = pin)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct Pin {
    pub message_id: MessageId,
    pub timestamp: chrono::DateTime<chrono::Utc>,
    pub sort_index: i32,
}

pub async fn read_channel_pins(
    state: &GlobalServerContext,
    caller: UserId,
    channel_id: ChannelId,
) -> crate::error::Result<Vec<Pin>> {
    let mut conn = state.connection_pool.get().await?;
    crate::permissions::channel_access_reading(state, conn.as_mut(), caller, channel_id, None)
        .await?;
    let pins = pin::table
        .inner_join(message::table)
        .select(Pin::as_select())
        .filter(
            pin::channel
                .eq(channel_id)
                .and(message::deleted_at.is_null()),
        )
        .order_by(pin::sort_index.asc())
        .load(conn.as_mut())
        .await?;
    Ok(pins)
}

#[derive(Debug, Clone, AsChangeset)]
#[diesel(table_name = channel)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct ChannelChangeset {
    pub parent_category: Option<Option<CategoryId>>,
    pub name: Option<String>,
    pub sort_index: Option<i32>,
    pub mana_recharge: Option<Option<i32>>,
    pub mana_max: Option<Option<i32>>,
}

impl ChannelChangeset {
    /// Whether it changes nothing, which Diesel cannot write as an update: a patch that is empty,
    /// or names only fields this server does not know, which it ignores.
    pub fn is_empty(&self) -> bool {
        let Self {
            parent_category,
            name,
            sort_index,
            mana_recharge,
            mana_max,
        } = self;
        parent_category.is_none()
            && name.is_none()
            && sort_index.is_none()
            && mana_recharge.is_none()
            && mana_max.is_none()
    }
}

/// A mana setting as its column holds it; `check_channel_settings` keeps it within the
/// deployment's, which are themselves within `INTEGER`.
fn stored(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// The community of the community channel `id` and what the caller may do across it, for
/// managing the channel: a channel they may not view is not found to them (`channel_access`), so
/// nobody renames, moves, or deletes a channel, or edits its overrides, from outside it, which
/// would let a holder of Manage channels undo the overrides that hide it from them. Manage
/// channels is a community permission, which no override changes, so the access across the
/// community says what they may do to it. DMs and threads are not managed this way.
pub async fn managed_channel(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    caller: UserId,
    id: ChannelId,
) -> crate::Result<(CommunityId, crate::permissions::CommunityAccess)> {
    let access = crate::permissions::channel_access(state, conn, caller, id).await?;
    match access.community {
        Some(community) if !access.thread => Ok((community.community, community)),
        _ => Err(crate::Error::Diesel(diesel::result::Error::NotFound)),
    }
}

/// A community channel's name as given, trimmed and within `app::community::MAX_NAME_CHARS`.
fn channel_name(name: &str) -> crate::Result<String> {
    crate::community::trimmed_name(name, |max| t!("channelNameLength", max = max))
}

/// Renames, moves, or sets the mana of a community channel the caller may view, which takes
/// Manage channels; a deployment moderator may rename one. A channel stays in its community, and a category it moves into must be one
/// of that community's.
pub async fn update_channel(
    state: &GlobalServerContext,
    caller: UserId,
    id: ChannelId,
    mut command: ChannelUpdateRequest,
) -> crate::error::Result<Channel> {
    command.name = command.name.as_deref().map(channel_name).transpose()?;
    crate::mana::check_channel_settings(
        crate::mana::PoolSettings::deployment(&state.settings()),
        command.mana_recharge.flatten(),
        command.mana_max.flatten(),
    )?;
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let (community, access) = managed_channel(state, conn.as_mut(), caller, id).await?;
            let changes = ChannelChangeset {
                parent_category: command.parent_category,
                name: command.name.clone(),
                sort_index: command.sort_index,
                mana_recharge: command.mana_recharge.map(|n| n.map(stored)),
                mana_max: command.mana_max.map(|n| n.map(stored)),
            };
            let live = channel::id.eq(id).and(channel::deleted_at.is_null());
            if changes.is_empty() {
                return Ok(channel::table
                    .select(Channel::as_select())
                    .filter(live)
                    .first(conn.as_mut())
                    .await?);
            }
            // A deployment moderator may rename a channel, and do nothing else to it here.
            let rename_only = command.parent_category.is_none()
                && command.sort_index.is_none()
                && command.mana_recharge.is_none()
                && command.mana_max.is_none();
            if !access.has(Permissions::MANAGE_CHANNELS) {
                if !(access.moderator && rename_only) {
                    return Err(missing(Permissions::MANAGE_CHANNELS));
                }
                log_moderation(
                    conn.as_mut(),
                    caller,
                    ModerationAction::RenameChannel,
                    Some(community),
                    Some(id),
                    command.name.clone(),
                )
                .await?;
            }
            if let Some(Some(category)) = command.parent_category {
                ensure_category_of(conn.as_mut(), &access, category, community).await?;
            }
            let rows = diesel::update(channel::table)
                .set(changes)
                .filter(live)
                .returning(Channel::as_select())
                .load(conn.as_mut())
                .await?;
            if rows.is_empty() {
                return Err(crate::Error::Diesel(diesel::result::Error::NotFound));
            }
            publish_event(
                state,
                conn.as_mut(),
                EventScope::ChannelDefinition {
                    channel: id,
                    departed: None,
                },
                &ServerEvent::Channel(ChannelEvent::Update {
                    id,
                    parent_category: command.parent_category,
                    name: command.name,
                    sort_index: command.sort_index,
                    reply_count: None,
                    last_reply_at: None,
                    recipients: None,
                    mana_recharge: command.mana_recharge,
                    mana_max: command.mana_max,
                }),
            )
            .await?;
            Ok(rows.into_iter().next().unwrap())
        }
        .scope_boxed()
    })
    .await
}

/// Deletes a community channel the caller may view, which takes Manage channels or moderating the
/// deployment.
pub async fn delete_channel(
    state: &GlobalServerContext,
    caller: UserId,
    id: ChannelId,
) -> crate::error::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let (community, access) = managed_channel(state, conn.as_mut(), caller, id).await?;
            if !access.has(Permissions::MANAGE_CHANNELS) {
                if !access.moderator {
                    return Err(missing(Permissions::MANAGE_CHANNELS));
                }
                log_moderation(
                    conn.as_mut(),
                    caller,
                    ModerationAction::DeleteChannel,
                    Some(community),
                    Some(id),
                    None,
                )
                .await?;
            }
            let deleted = diesel::update(channel::table)
                .set(channel::deleted_at.eq(diesel::dsl::now))
                .filter(channel::id.eq(id).and(channel::deleted_at.is_null()))
                .execute(conn.as_mut())
                .await?;
            if deleted == 0 {
                return Err(crate::Error::Diesel(diesel::result::Error::NotFound));
            }
            // What plugins kept about it goes with it.
            crate::plugin::storage::forget(
                conn.as_mut(),
                crate::plugin::storage::Scope::Channel(id),
            )
            .await?;
            publish_event(
                state,
                conn.as_mut(),
                EventScope::ChannelDefinition {
                    channel: id,
                    departed: None,
                },
                &ServerEvent::Channel(ChannelEvent::Delete { id }),
            )
            .await?;
            crate::default_channel::channel_deleted(state, conn.as_mut(), community, id).await?;
            Ok(())
        }
        .scope_boxed()
    })
    .await
}

#[cfg(test)]
mod database_tests {
    use super::*;
    use diesel_async::SimpleAsyncConnection;

    const AUTHOR: &str = "c4a77000-0000-4000-8000-000000000001";
    const CHANNEL: &str = "c4a77000-0000-4000-8000-000000000002";

    fn message(n: u8) -> MessageId {
        MessageId(
            format!("c4a77000-0000-4000-8000-0000000001{n:02x}")
                .parse()
                .unwrap(),
        )
    }

    /// A connection to the database `DATABASE_URL` names, inside a transaction that is never
    /// committed, with a channel of `said` messages, the n-th after the one before, the
    /// `deleted` among them deleted; `None` without one, when the test checks nothing.
    async fn channel_of(said: u8, deleted: &[u8]) -> Option<AsyncPgConnection> {
        let url = crate::database::test_database_url()?;
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        conn.batch_execute(&format!(
            r#"INSERT INTO "user" (id, name, password_hash, created_at, last_seen_at)
                   VALUES ('{AUTHOR}', '{AUTHOR}', '', now(), now());
               INSERT INTO channel (id, name, ty, sort_index) VALUES ('{CHANNEL}', '', 'dm', 0);"#
        ))
        .await
        .unwrap();
        for n in 1..=said {
            let gone = if deleted.contains(&n) {
                "now()"
            } else {
                "NULL"
            };
            conn.batch_execute(&format!(
                r#"INSERT INTO message (id, channel, author, content, timestamp, deleted_at)
                   VALUES ('{}', '{CHANNEL}', '{AUTHOR}', 'm', now(), {gone});"#,
                message(n).0
            ))
            .await
            .unwrap();
        }
        Some(conn)
    }

    /// Which messages a window holds, by their numbers and in the order read, and whether
    /// there are older and newer ones.
    async fn read(conn: &mut AsyncPgConnection, window: MessageWindow) -> (Vec<u8>, bool, bool) {
        let (messages, more_before, more_after) =
            window_rows(conn, ChannelId(CHANNEL.parse().unwrap()), window)
                .await
                .unwrap();
        let numbers = messages
            .into_iter()
            .map(|m| (1..=u8::MAX).find(|n| message(*n) == m.id).unwrap())
            .collect();
        (numbers, more_before, more_after)
    }

    /// The latest window and a `before` read say there is more only when a message older than
    /// the page stands: a full page that reaches the channel's oldest does not, and a deleted
    /// message beyond it is none.
    #[tokio::test]
    async fn a_window_read_backwards_says_whether_older_messages_remain() {
        let Some(mut conn) = channel_of(6, &[1]).await else {
            return;
        };
        let latest = |limit| MessageWindow::Latest { limit };
        assert_eq!(
            read(&mut conn, latest(3)).await,
            (vec![6, 5, 4], true, false)
        );
        assert_eq!(
            read(&mut conn, latest(4)).await,
            (vec![6, 5, 4, 3], true, false)
        );
        // Exactly the limit, with only a deleted message beyond.
        assert_eq!(
            read(&mut conn, latest(5)).await,
            (vec![6, 5, 4, 3, 2], false, false)
        );
        assert_eq!(
            read(&mut conn, latest(9)).await,
            (vec![6, 5, 4, 3, 2], false, false)
        );
        let before = |n, limit| MessageWindow::Before {
            anchor: message(n),
            limit,
        };
        // Nothing newer than the anchor is read, so that side is answered as having more.
        assert_eq!(
            read(&mut conn, before(5, 2)).await,
            (vec![4, 3], true, true)
        );
        assert_eq!(
            read(&mut conn, before(5, 3)).await,
            (vec![4, 3, 2], false, true)
        );
        assert_eq!(
            read(&mut conn, before(5, 4)).await,
            (vec![4, 3, 2], false, true)
        );
        assert_eq!(read(&mut conn, before(2, 4)).await, (vec![], false, true));
    }

    #[tokio::test]
    async fn a_window_read_forwards_says_whether_newer_messages_remain() {
        let Some(mut conn) = channel_of(6, &[6]).await else {
            return;
        };
        let after = |n, limit| MessageWindow::After {
            anchor: message(n),
            limit,
        };
        assert_eq!(read(&mut conn, after(2, 2)).await, (vec![3, 4], true, true));
        // Exactly the limit, with only a deleted message beyond.
        assert_eq!(
            read(&mut conn, after(2, 3)).await,
            (vec![3, 4, 5], true, false)
        );
        assert_eq!(
            read(&mut conn, after(2, 4)).await,
            (vec![3, 4, 5], true, false)
        );
        assert_eq!(read(&mut conn, after(5, 4)).await, (vec![], true, false));
    }

    /// A window around a message says of each side whether more lies beyond it, each side
    /// read one message past its radius.
    #[tokio::test]
    async fn a_window_around_a_message_says_what_lies_beyond_each_side() {
        let Some(mut conn) = channel_of(9, &[]).await else {
            return;
        };
        let around = |n, radius| MessageWindow::Around {
            anchor: message(n),
            radius,
        };
        assert_eq!(
            read(&mut conn, around(5, 2)).await,
            (vec![3, 4, 5, 6, 7], true, true)
        );
        // Each side holds exactly its radius and nothing beyond.
        assert_eq!(
            read(&mut conn, around(5, 4)).await,
            (vec![1, 2, 3, 4, 5, 6, 7, 8, 9], false, false)
        );
        // Near the oldest: nothing older remains, and more is newer.
        assert_eq!(
            read(&mut conn, around(2, 2)).await,
            (vec![1, 2, 3, 4], false, true)
        );
        assert_eq!(
            read(&mut conn, around(3, 2)).await,
            (vec![1, 2, 3, 4, 5], false, true)
        );
        // Near the newest: more is older, and nothing newer remains.
        assert_eq!(
            read(&mut conn, around(8, 2)).await,
            (vec![6, 7, 8, 9], true, false)
        );
        assert_eq!(
            read(&mut conn, around(7, 2)).await,
            (vec![5, 6, 7, 8, 9], true, false)
        );
        assert_eq!(
            read(&mut conn, around(1, 1)).await,
            (vec![1, 2], false, true)
        );
        assert_eq!(
            read(&mut conn, around(9, 1)).await,
            (vec![8, 9], true, false)
        );
    }

    /// Channels of equal sort index read by name, compared by code point (capitals before small
    /// letters, accented letters after both), then by id, whatever order they were made in, and
    /// a lower sort index first whatever its name. Runs against the database `DATABASE_URL`
    /// names, inside a transaction that is never committed; without one it checks nothing.
    #[tokio::test]
    async fn channels_of_equal_sort_index_read_by_name_by_code_point_then_id() {
        let Some(url) = crate::database::test_database_url() else {
            return;
        };
        let mut conn = crate::database::connect(&url).await.unwrap();
        conn.begin_test_transaction().await.unwrap();
        let community = uuid::Uuid::now_v7();
        let ids: Vec<uuid::Uuid> = (0..6).map(|_| uuid::Uuid::now_v7()).collect();
        // Made last first, so the order they were made in is not the one read.
        let made = [
            (ids[5], "z", 0),
            (ids[4], "á", 1),
            (ids[3], "b", 1),
            (ids[2], "a", 1),
            (ids[1], "a", 1),
            (ids[0], "B", 1),
        ];
        let mut setup = format!("INSERT INTO community (id, name) VALUES ('{community}', 'c');");
        for (id, name, sort_index) in made {
            setup.push_str(&format!(
                "INSERT INTO channel (id, community, name, ty, sort_index)
                     VALUES ('{id}', '{community}', '{name}', 'text', {sort_index});"
            ));
        }
        conn.batch_execute(&setup).await.unwrap();
        let read: Vec<(String, uuid::Uuid)> =
            communities_channels(&mut conn, &[CommunityId::from(community)])
                .await
                .unwrap()
                .into_iter()
                .map(|channel| (channel.name, channel.id.0))
                .collect();
        let expected: Vec<(String, uuid::Uuid)> = [
            ("z", ids[5]),
            ("B", ids[0]),
            ("a", ids[1]),
            ("a", ids[2]),
            ("b", ids[3]),
            ("á", ids[4]),
        ]
        .into_iter()
        .map(|(name, id)| (name.to_owned(), id))
        .collect();
        assert_eq!(read, expected);
    }
}
