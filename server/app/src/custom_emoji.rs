//! A community's own emoji (`custom_emoji`): named pictures its members use in messages, as
//! `<:id>` in the text, and as reactions. Holders of Manage custom emoji add, rename, and
//! remove them, up to the deployment setting `custom_emoji_limit` per community. The picture is an icon
//! uploaded first (`app::icon`), which goes with the emoji.

use crate::context::GlobalServerContext;
use crate::events::{EventScope, publish_event};
use crate::permissions::{Permissions, require_member};
use crate::t;
use crate::{CommunityId, CustomEmojiId, IconId, UserId};
use aspen_schema::custom_emoji;
use aspen_wire::message_enum::server_event::{CustomEmojiEvent, ServerEvent};
use aspen_wire::message_enum::{self, request::CustomEmojiUpdateRequest};
use chrono::{DateTime, Utc};
use diesel::{
    ExpressionMethods, Insertable, OptionalExtension, QueryDsl, Queryable, Selectable,
    SelectableHelper,
};
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};

/// How long a name may be, in characters.
pub const NAME_MIN_CHARS: usize = aspen_wire::limits::LIMITS.custom_emoji_name_min_chars as usize;
pub const NAME_MAX_CHARS: usize = aspen_wire::limits::LIMITS.custom_emoji_name_max_chars as usize;

/// The largest picture an emoji may be, in bytes, as small as it is shown.
pub const MAX_BYTES: u64 = aspen_wire::limits::LIMITS.custom_emoji_bytes as u64;

/// The most pixels an emoji's picture may have, four times on a side what clients scale one to.
pub const MAX_PIXELS: u64 = aspen_wire::limits::LIMITS.custom_emoji_pixels as u64;

#[derive(Debug, Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = custom_emoji)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct CustomEmojiRow {
    pub id: CustomEmojiId,
    pub community: CommunityId,
    pub name: String,
    pub icon: IconId,
    pub created_by: Option<UserId>,
    pub created_at: DateTime<Utc>,
}

impl From<&CustomEmojiRow> for message_enum::CustomEmoji {
    fn from(row: &CustomEmojiRow) -> Self {
        message_enum::CustomEmoji {
            id: row.id,
            community: row.community,
            name: row.name.clone(),
            icon: row.icon,
            created_by: row.created_by,
        }
    }
}

/// The emoji's reference, as a message's text and a reaction name it.
pub fn reference(id: CustomEmojiId) -> String {
    format!("<:{}>", id.0)
}

/// The emoji a reference names, if `s` is one.
pub fn referenced(s: &str) -> Option<CustomEmojiId> {
    let inner = s.strip_prefix("<:")?.strip_suffix('>')?;
    uuid::Uuid::parse_str(inner).ok().map(CustomEmojiId)
}

/// `name` trimmed, when it is a name: 2 to 32 characters of any script, none of them
/// whitespace or a colon, which the message box's `:name:` could not hold.
pub fn validate_name(name: &str) -> crate::Result<String> {
    let name = name.trim();
    let chars = name.chars().count();
    if !(NAME_MIN_CHARS..=NAME_MAX_CHARS).contains(&chars) {
        return Err(crate::Error::Validation(t!(
            "customEmojiNameLength",
            min = NAME_MIN_CHARS,
            max = NAME_MAX_CHARS
        )));
    }
    if name
        .chars()
        .any(|c| c.is_whitespace() || c == ':' || c.is_control())
    {
        return Err(crate::Error::Validation(t!("customEmojiNameChars")));
    }
    Ok(name.to_string())
}

/// Every emoji of each of `communities`, by community and then by name.
pub async fn read_communities_emoji(
    state: &GlobalServerContext,
    communities: &[CommunityId],
) -> crate::Result<Vec<message_enum::CustomEmoji>> {
    if communities.is_empty() {
        return Ok(Vec::new());
    }
    let mut conn = state.connection_pool.get().await?;
    let rows: Vec<CustomEmojiRow> = custom_emoji::table
        .select(CustomEmojiRow::as_select())
        .filter(custom_emoji::community.eq_any(communities.to_vec()))
        .filter(custom_emoji::deleted_at.is_null())
        .order((
            custom_emoji::community,
            custom_emoji::name,
            custom_emoji::id,
        ))
        .load(conn.as_mut())
        .await?;
    Ok(rows.iter().map(message_enum::CustomEmoji::from).collect())
}

/// A community's emoji, by name, for a member of it.
pub async fn read_emoji(
    state: &GlobalServerContext,
    caller: UserId,
    community_id: CommunityId,
) -> crate::Result<Vec<message_enum::CustomEmoji>> {
    let mut conn = state.connection_pool.get().await?;
    require_member(conn.as_mut(), caller, community_id).await?;
    read_communities_emoji(state, &[community_id]).await
}

/// Adds an emoji to a community from an icon the caller uploaded, which must be a picture format
/// of at most [`MAX_BYTES`] and [`MAX_PIXELS`] and in use nowhere else, under the community's limit. Takes
/// Manage custom emoji.
pub async fn create_emoji(
    state: &GlobalServerContext,
    caller: UserId,
    community_id: CommunityId,
    name: &str,
    icon_id: IconId,
) -> crate::Result<message_enum::CustomEmoji> {
    let name = validate_name(name)?;
    let limit = i64::from(state.settings().custom_emoji_limit);
    match state
        .media_store
        .head_object(&crate::icon::storage_key(icon_id))
        .await?
    {
        None => return Err(crate::Error::Validation(t!("customEmojiIconMissing"))),
        Some(bytes) if bytes > MAX_BYTES => return Err(too_large()),
        Some(_) => {}
    }
    match state
        .media_store
        .get_bytes(&crate::icon::storage_key(icon_id), MAX_BYTES)
        .await?
    {
        Some(bytes) => crate::icon::require_pixels(&bytes, MAX_PIXELS)?,
        None => return Err(too_large()),
    }
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let access = require_member(conn.as_mut(), caller, community_id).await?;
            access.require(Permissions::MANAGE_CUSTOM_EMOJI)?;
            // The icon must be the caller's, uploaded and confirmed, and in use nowhere else
            // (another emoji, a profile, a community, a report): it is deleted with the
            // emoji when nothing else has taken it up since.
            crate::icon::require_own(conn.as_mut(), caller, icon_id, t!("customEmojiIconMissing"))
                .await?;
            if crate::icon::in_use(conn.as_mut(), icon_id).await? {
                return Err(crate::Error::Validation(t!("customEmojiIconUsed")));
            }
            // Additions at once take turns, so none passes the limit beside another.
            crate::community::hold_for_count(conn.as_mut(), community_id).await?;
            let count: i64 = custom_emoji::table
                .filter(custom_emoji::community.eq(community_id))
                .filter(custom_emoji::deleted_at.is_null())
                .count()
                .get_result(conn.as_mut())
                .await?;
            if count >= limit {
                return Err(crate::Error::Validation(t!(
                    "customEmojiLimit",
                    limit = limit
                )));
            }
            let row = CustomEmojiRow {
                id: CustomEmojiId::new(),
                community: community_id,
                name,
                icon: icon_id,
                created_by: Some(caller),
                created_at: Utc::now(),
            };
            diesel::insert_into(custom_emoji::table)
                .values(&row)
                .execute(conn.as_mut())
                .await?;
            let record = message_enum::CustomEmoji::from(&row);
            publish_event(
                state,
                conn.as_mut(),
                EventScope::Community(community_id),
                &ServerEvent::CustomEmoji(CustomEmojiEvent::Create(record.clone())),
            )
            .await?;
            Ok(record)
        }
        .scope_boxed()
    })
    .await
}

fn too_large() -> crate::Error {
    crate::Error::Validation(t!(
        "customEmojiTooLarge",
        max = crate::attachment::size_text(MAX_BYTES)
    ))
}

/// Renames an emoji. Takes Manage custom emoji in its community.
pub async fn update_emoji(
    state: &GlobalServerContext,
    caller: UserId,
    id: CustomEmojiId,
    request: &CustomEmojiUpdateRequest,
) -> crate::Result<message_enum::CustomEmoji> {
    let name = request.name.as_deref().map(validate_name).transpose()?;
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let mut row = load_for_update(conn.as_mut(), id).await?;
            let access = require_member(conn.as_mut(), caller, row.community).await?;
            access.require(Permissions::MANAGE_CUSTOM_EMOJI)?;
            let Some(name) = name else {
                return Ok(message_enum::CustomEmoji::from(&row));
            };
            if name != row.name {
                diesel::update(custom_emoji::table.filter(custom_emoji::id.eq(id)))
                    .set(custom_emoji::name.eq(&name))
                    .execute(conn.as_mut())
                    .await?;
                row.name = name.clone();
                publish_event(
                    state,
                    conn.as_mut(),
                    EventScope::Community(row.community),
                    &ServerEvent::CustomEmoji(CustomEmojiEvent::Update {
                        id,
                        name: Some(name),
                    }),
                )
                .await?;
            }
            Ok(message_enum::CustomEmoji::from(&row))
        }
        .scope_boxed()
    })
    .await
}

/// Deletes an emoji, which takes Manage custom emoji. At once it is marked deleted and
/// announced, and is read nowhere after (not listed, not resolved, its reactions left out of
/// every reading), its name free again; a job (`purgeCustomEmoji`, [`purge_step`]) takes its
/// reactions off a batch at a time, then deletes it and its picture, unless something took the
/// picture up since. A client drops its reactions on the deletion event.
pub async fn delete_emoji(
    state: &GlobalServerContext,
    caller: UserId,
    id: CustomEmojiId,
) -> crate::Result<()> {
    let mut conn = state.connection_pool.get().await?;
    conn.transaction(|conn| {
        async move {
            let row = load_for_update(conn.as_mut(), id).await?;
            let access = require_member(conn.as_mut(), caller, row.community).await?;
            access.require(Permissions::MANAGE_CUSTOM_EMOJI)?;
            diesel::update(custom_emoji::table.filter(custom_emoji::id.eq(id)))
                .set(custom_emoji::deleted_at.eq(diesel::dsl::now))
                .execute(conn.as_mut())
                .await?;
            crate::jobs::enqueue(
                conn.as_mut(),
                crate::jobs::NewJob::new(
                    crate::jobs::JobKind::PurgeCustomEmoji,
                    crate::jobs::JobClass::Normal,
                    &ToPurge { emoji: id },
                )?
                .keyed(id.0.to_string()),
            )
            .await?;
            publish_event(
                state,
                conn.as_mut(),
                EventScope::Community(row.community),
                &ServerEvent::CustomEmoji(CustomEmojiEvent::Delete { id }),
            )
            .await
        }
        .scope_boxed()
    })
    .await
}

/// What purging a deleted emoji is given (`jobs::JobKind::PurgeCustomEmoji`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToPurge {
    pub emoji: CustomEmojiId,
}

/// How many of a deleted emoji's reactions one step takes off.
const PURGE_BATCH: i64 = 1000;

/// One step of purging a deleted emoji: a batch of its reactions, through
/// `react_by_custom_emoji`; once none is left, the emoji, and its picture unless something has
/// taken it up since the emoji was added (its uploader's profile, a report keeping that profile
/// as it was). Nothing is announced: the emoji's deletion already told everyone it is gone.
pub async fn purge_step(
    state: &GlobalServerContext,
    job: &crate::jobs::Claimed,
) -> crate::Result<crate::jobs::Outcome> {
    let ToPurge { emoji } = job.payload()?;
    let mut conn = state.connection_pool.get().await?;
    let taken = diesel::sql_query(
        "DELETE FROM react WHERE ctid IN \
         (SELECT ctid FROM react WHERE custom_emoji = $1 LIMIT $2)",
    )
    .bind::<diesel::sql_types::Uuid, _>(emoji.0)
    .bind::<diesel::sql_types::BigInt, _>(PURGE_BATCH)
    .execute(conn.as_mut())
    .await?;
    if taken as i64 >= PURGE_BATCH {
        return Ok(crate::jobs::Outcome::Progress(serde_json::Value::Null));
    }
    let icon: Option<IconId> = diesel::delete(custom_emoji::table.filter(
        diesel::BoolExpressionMethods::and(
            custom_emoji::id.eq(emoji),
            custom_emoji::deleted_at.is_not_null(),
        ),
    ))
    .returning(custom_emoji::icon)
    .get_result(conn.as_mut())
    .await
    .optional()?;
    drop(conn);
    if let Some(icon) = icon {
        crate::icon::delete_if_unused(state, icon).await?;
    }
    Ok(crate::jobs::Outcome::Done)
}

/// The emoji's row, locked for the rest of the transaction.
async fn load_for_update(
    conn: &mut AsyncPgConnection,
    id: CustomEmojiId,
) -> crate::Result<CustomEmojiRow> {
    custom_emoji::table
        .select(CustomEmojiRow::as_select())
        .filter(custom_emoji::id.eq(id))
        .filter(custom_emoji::deleted_at.is_null())
        .for_update()
        .first(conn)
        .await
        .map_err(Into::into)
}

/// The id of the emoji `reference` names, if it belongs to `community`.
pub async fn resolve_in_community(
    conn: &mut AsyncPgConnection,
    community: CommunityId,
    reference: &str,
) -> crate::Result<Option<CustomEmojiId>> {
    let Some(id) = referenced(reference) else {
        return Ok(None);
    };
    let found: Option<CustomEmojiId> = custom_emoji::table
        .select(custom_emoji::id)
        .filter(custom_emoji::id.eq(id))
        .filter(custom_emoji::community.eq(community))
        .filter(custom_emoji::deleted_at.is_null())
        .first(conn)
        .await
        .optional()?;
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_round_trip() {
        let id = CustomEmojiId::new();
        assert_eq!(referenced(&reference(id)), Some(id));
        assert_eq!(referenced("<:nope>"), None);
        assert_eq!(referenced("👍"), None);
    }

    #[test]
    fn names_are_short_words_of_any_script() {
        assert_eq!(validate_name(" partyparrot ").unwrap(), "partyparrot");
        assert!(validate_name("笑顔").is_ok());
        assert!(validate_name("a").is_err());
        assert!(validate_name("two words").is_err());
        assert!(validate_name("colon:here").is_err());
        assert!(validate_name(&"x".repeat(33)).is_err());
    }
}
