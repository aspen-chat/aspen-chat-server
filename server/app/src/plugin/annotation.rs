//! What plugins say about messages and people: one annotation of each kind per plugin and
//! subject, set again to replace it. A message's annotations are published in its channel and
//! sideloaded with its reads, so whoever may read the message sees them and nobody else does; a
//! person's are shown only in the communities where the plugin runs ([`shown_in`]): they reach
//! the person and whoever shares one of those with them, and are read with
//! `GET /users/{user}/annotations`. Clients draw both from the plugin's catalogue, needing no
//! code of the plugin's.

use super::PluginText;
use super::host::wit;
use crate::context::GlobalServerContext;
use crate::{AnnotationId, CommunityId, EventScope, MessageId, UserId, publish_event};
use aspen_schema::{community_user, message_annotation, user, user_annotation};
use aspen_wire::message_enum::server_event::{
    MessageAnnotationEvent, ServerEvent, UserAnnotationEvent,
};
use aspen_wire::message_enum::{MessageAnnotation, UserAnnotation};
pub use aspen_wire::plugin::annotation::Severity;
use diesel::pg::Pg;
use diesel::prelude::*;
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};

/// The most arguments a plugin's text may fill in.
const MAX_ARGS: usize = 16;
/// The longest an argument may be, in characters.
const MAX_ARG_CHARS: usize = 500;
/// The longest a link may be, in bytes: an annotation's, or a card's.
pub(super) const MAX_LINK: usize = 2000;

/// An annotation a plugin set, checked.
#[derive(Debug, Clone)]
pub struct Annotation {
    pub kind: String,
    pub severity: Severity,
    pub label: PluginText,
    pub detail: Option<PluginText>,
    pub link: Option<String>,
}

/// Checks a plugin's text: an annotation's, a notice's, or a card's. Clients and the server
/// render it from the plugin's catalogue with its arguments filled in, so its size is bounded by
/// its arguments'.
pub(super) fn check_text(text: &PluginText) -> Result<(), wit::Error> {
    if text.key.is_empty() || text.key.len() > 64 {
        return Err(wit::Error::Invalid("a text's key is 1 to 64 bytes".into()));
    }
    if text.args.len() > MAX_ARGS
        || text
            .args
            .iter()
            .any(|(k, v)| k.len() > 64 || v.chars().count() > MAX_ARG_CHARS)
    {
        return Err(wit::Error::Invalid(format!(
            "a text has at most {MAX_ARGS} arguments of at most {MAX_ARG_CHARS} characters"
        )));
    }
    Ok(())
}

impl TryFrom<wit::Annotation> for Annotation {
    type Error = wit::Error;

    fn try_from(annotation: wit::Annotation) -> Result<Self, wit::Error> {
        let kind = annotation.kind;
        if kind.is_empty()
            || kind.len() > 64
            || !kind
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            return Err(wit::Error::Invalid(
                "an annotation's kind is 1 to 64 letters, digits, dots, hyphens, and \
                 underscores"
                    .into(),
            ));
        }
        let label = PluginText::from(annotation.label);
        check_text(&label)?;
        let detail = annotation.detail.map(PluginText::from);
        if let Some(detail) = &detail {
            check_text(detail)?;
        }
        if let Some(link) = &annotation.link {
            let https = url::Url::parse(link).is_ok_and(|u| u.scheme() == "https");
            if !https || link.len() > MAX_LINK {
                return Err(wit::Error::Invalid(format!(
                    "a link is an https URL of at most {MAX_LINK} bytes"
                )));
            }
        }
        Ok(Annotation {
            kind,
            severity: match annotation.severity {
                wit::Severity::Info => Severity::Info,
                wit::Severity::Notice => Severity::Notice,
                wit::Severity::Warning => Severity::Warning,
            },
            label,
            detail,
            link: annotation.link,
        })
    }
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = message_annotation)]
struct MessageAnnotationRow {
    id: AnnotationId,
    plugin: String,
    message: MessageId,
    kind: String,
    #[diesel(deserialize_as = String)]
    severity: SeverityText,
    label: PluginText,
    detail: Option<PluginText>,
    link: Option<String>,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = user_annotation)]
struct UserAnnotationRow {
    id: AnnotationId,
    plugin: String,
    user: UserId,
    kind: String,
    #[diesel(deserialize_as = String)]
    severity: SeverityText,
    label: PluginText,
    detail: Option<PluginText>,
    link: Option<String>,
}

/// A severity as stored, read through its wire name.
struct SeverityText(Severity);

impl From<String> for SeverityText {
    fn from(text: String) -> Self {
        SeverityText(text.parse().unwrap_or(Severity::Info))
    }
}

impl From<MessageAnnotationRow> for MessageAnnotation {
    fn from(row: MessageAnnotationRow) -> Self {
        MessageAnnotation {
            id: row.id,
            message: row.message,
            plugin: row.plugin,
            kind: row.kind,
            severity: row.severity.0,
            label: row.label,
            detail: row.detail,
            link: row.link,
        }
    }
}

impl From<UserAnnotationRow> for UserAnnotation {
    fn from(row: UserAnnotationRow) -> Self {
        UserAnnotation {
            id: row.id,
            user: row.user,
            plugin: row.plugin,
            kind: row.kind,
            severity: row.severity.0,
            label: row.label,
            detail: row.detail,
            link: row.link,
        }
    }
}

/// The most kinds of annotation one plugin keeps on one message, or on one person.
pub const MAX_KINDS: i64 = 8;

fn too_many_kinds() -> crate::Error {
    crate::Error::Validation(
        format!("a plugin keeps at most {MAX_KINDS} kinds of annotation on one message or person")
            .into(),
    )
}

/// Whether the row an `INSERT … ON CONFLICT DO UPDATE` returns was made by it rather than
/// updated: a row it made has no deleting transaction (`xmax`) yet.
fn created_now() -> diesel::expression::SqlLiteral<diesel::sql_types::Bool> {
    diesel::dsl::sql::<diesel::sql_types::Bool>("xmax = 0")
}

/// Sets `plugin`'s annotation of its kind on `message`, replacing one it set before, and
/// announces it in the message's channel.
pub async fn set_on_message(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    plugin: &str,
    message: MessageId,
    annotation: Annotation,
) -> crate::Result<()> {
    conn.transaction(|conn| {
        async move {
            // A plugin says a few kinds of thing about one message, not without end.
            let others: i64 = message_annotation::table
                .filter(
                    message_annotation::message
                        .eq(message)
                        .and(message_annotation::plugin.eq(plugin))
                        .and(message_annotation::kind.ne(&annotation.kind)),
                )
                .count()
                .get_result(conn)
                .await?;
            if others >= MAX_KINDS {
                return Err(too_many_kinds());
            }
            let severity = annotation.severity.to_string();
            // One statement makes it or replaces it, and says which, so two plugins' calls at
            // once for the same kind never both try to make it.
            let (id, created): (AnnotationId, bool) =
                diesel::insert_into(message_annotation::table)
                    .values((
                        message_annotation::id.eq(AnnotationId::new()),
                        message_annotation::plugin.eq(plugin),
                        message_annotation::message.eq(message),
                        message_annotation::kind.eq(&annotation.kind),
                        message_annotation::severity.eq(&severity),
                        message_annotation::label.eq(&annotation.label),
                        message_annotation::detail.eq(&annotation.detail),
                        message_annotation::link.eq(&annotation.link),
                    ))
                    .on_conflict((
                        message_annotation::message,
                        message_annotation::plugin,
                        message_annotation::kind,
                    ))
                    .do_update()
                    .set((
                        message_annotation::severity.eq(&severity),
                        message_annotation::label.eq(&annotation.label),
                        message_annotation::detail.eq(&annotation.detail),
                        message_annotation::link.eq(&annotation.link),
                        message_annotation::updated_at.eq(diesel::dsl::now),
                    ))
                    .returning((message_annotation::id, created_now()))
                    .get_result(conn)
                    .await?;
            let event = if created {
                MessageAnnotationEvent::Create(MessageAnnotation {
                    id,
                    message,
                    plugin: plugin.to_string(),
                    kind: annotation.kind,
                    severity: annotation.severity,
                    label: annotation.label,
                    detail: annotation.detail,
                    link: annotation.link,
                })
            } else {
                MessageAnnotationEvent::Update {
                    id,
                    severity: Some(annotation.severity),
                    label: Some(annotation.label),
                    detail: Some(annotation.detail),
                    link: Some(annotation.link),
                }
            };
            publish_event(
                state,
                conn,
                EventScope::Message(message),
                &ServerEvent::MessageAnnotation(event),
            )
            .await
        }
        .scope_boxed()
    })
    .await
}

/// Takes away `plugin`'s annotation of `kind` on `message`, if it set one.
pub async fn clear_on_message(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    plugin: &str,
    message: MessageId,
    kind: &str,
) -> crate::Result<()> {
    conn.transaction(|conn| {
        async move {
            let deleted: Option<AnnotationId> = diesel::delete(
                message_annotation::table.filter(
                    message_annotation::message
                        .eq(message)
                        .and(message_annotation::plugin.eq(plugin))
                        .and(message_annotation::kind.eq(kind)),
                ),
            )
            .returning(message_annotation::id)
            .get_result(conn)
            .await
            .optional()?;
            if let Some(id) = deleted {
                publish_event(
                    state,
                    conn,
                    EventScope::Message(message),
                    &ServerEvent::MessageAnnotation(MessageAnnotationEvent::Delete { id }),
                )
                .await?;
            }
            Ok(())
        }
        .scope_boxed()
    })
    .await
}

/// The communities of `subject`'s where `plugin` runs (installed, and on everywhere or turned on
/// there), which are where its annotations of them are shown: a query of their ids, or `None`
/// when the plugin is not installed and they are shown nowhere. A person is in at most
/// `[limits] max_communities_per_user`; a bot in any number, so whoever reads this for one
/// bounds it (`profile_fanout` walks it a batch at a time).
pub(crate) async fn shown_in(
    conn: &mut AsyncPgConnection,
    plugin: &str,
    subject: UserId,
) -> crate::Result<Option<community_user::BoxedQuery<'static, Pg, diesel::sql_types::Uuid>>> {
    use aspen_schema::community_plugin;
    let mode: Option<String> = aspen_schema::plugin::table
        .select(aspen_schema::plugin::mode)
        .filter(aspen_schema::plugin::id.eq(plugin))
        .filter(aspen_schema::plugin::removed_at.is_null())
        .first(conn)
        .await
        .optional()?;
    let Some(mode) = mode else {
        return Ok(None);
    };
    let mut shown = community_user::table
        .select(community_user::community)
        .filter(community_user::user.eq(subject))
        .filter(community_user::community.eq_any(crate::community::live()))
        .into_boxed();
    if mode != super::Mode::Everywhere.to_string() {
        shown = shown.filter(
            community_user::community.eq_any(
                community_plugin::table
                    .select(community_plugin::community)
                    .filter(community_plugin::plugin.eq(plugin.to_string()))
                    .filter(community_plugin::enabled),
            ),
        );
    }
    Ok(Some(shown))
}

/// Sets `plugin`'s annotation of its kind on `subject`'s profile, replacing one it set before,
/// and announces it to the subject and in the communities where it is shown ([`shown_in`]).
/// `NotFound` when the plugin runs in none of the subject's communities, where it would be
/// shown to no one.
pub async fn set_on_user(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    plugin: &str,
    subject: UserId,
    annotation: Annotation,
) -> crate::Result<()> {
    conn.transaction(|conn| {
        async move {
            // The person must be there to be spoken of.
            user::table
                .select(user::id)
                .filter(user::id.eq(subject).and(user::deleted_at.is_null()))
                .first::<UserId>(conn)
                .await?;
            let Some(shown) = shown_in(conn, plugin, subject).await? else {
                return Err(diesel::result::Error::NotFound.into());
            };
            let shown_somewhere: Vec<CommunityId> = shown.limit(1).load(conn).await?;
            if shown_somewhere.is_empty() {
                return Err(diesel::result::Error::NotFound.into());
            }
            let others: i64 = user_annotation::table
                .filter(
                    user_annotation::user
                        .eq(subject)
                        .and(user_annotation::plugin.eq(plugin))
                        .and(user_annotation::kind.ne(&annotation.kind)),
                )
                .count()
                .get_result(conn)
                .await?;
            if others >= MAX_KINDS {
                return Err(too_many_kinds());
            }
            let severity = annotation.severity.to_string();
            let (id, created): (AnnotationId, bool) = diesel::insert_into(user_annotation::table)
                .values((
                    user_annotation::id.eq(AnnotationId::new()),
                    user_annotation::plugin.eq(plugin),
                    user_annotation::user.eq(subject),
                    user_annotation::kind.eq(&annotation.kind),
                    user_annotation::severity.eq(&severity),
                    user_annotation::label.eq(&annotation.label),
                    user_annotation::detail.eq(&annotation.detail),
                    user_annotation::link.eq(&annotation.link),
                ))
                .on_conflict((
                    user_annotation::user,
                    user_annotation::plugin,
                    user_annotation::kind,
                ))
                .do_update()
                .set((
                    user_annotation::severity.eq(&severity),
                    user_annotation::label.eq(&annotation.label),
                    user_annotation::detail.eq(&annotation.detail),
                    user_annotation::link.eq(&annotation.link),
                    user_annotation::updated_at.eq(diesel::dsl::now),
                ))
                .returning((user_annotation::id, created_now()))
                .get_result(conn)
                .await?;
            let event = if created {
                UserAnnotationEvent::Create(UserAnnotation {
                    id,
                    user: subject,
                    plugin: plugin.to_string(),
                    kind: annotation.kind,
                    severity: annotation.severity,
                    label: annotation.label,
                    detail: annotation.detail,
                    link: annotation.link,
                })
            } else {
                UserAnnotationEvent::Update {
                    id,
                    severity: Some(annotation.severity),
                    label: Some(annotation.label),
                    detail: Some(annotation.detail),
                    link: Some(annotation.link),
                }
            };
            publish_event(
                state,
                conn,
                EventScope::PluginNote {
                    user: subject,
                    plugin: plugin.to_string(),
                },
                &ServerEvent::UserAnnotation(event),
            )
            .await
        }
        .scope_boxed()
    })
    .await
}

/// Takes away `plugin`'s annotation of `kind` on `subject`'s profile, if it set one.
pub async fn clear_on_user(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    plugin: &str,
    subject: UserId,
    kind: &str,
) -> crate::Result<()> {
    conn.transaction(|conn| {
        async move {
            let deleted: Option<AnnotationId> = diesel::delete(
                user_annotation::table.filter(
                    user_annotation::user
                        .eq(subject)
                        .and(user_annotation::plugin.eq(plugin))
                        .and(user_annotation::kind.eq(kind)),
                ),
            )
            .returning(user_annotation::id)
            .get_result(conn)
            .await
            .optional()?;
            if let Some(id) = deleted {
                publish_event(
                    state,
                    conn,
                    EventScope::PluginNote {
                        user: subject,
                        plugin: plugin.to_string(),
                    },
                    &ServerEvent::UserAnnotation(UserAnnotationEvent::Delete { id }),
                )
                .await?;
            }
            Ok(())
        }
        .scope_boxed()
    })
    .await
}

/// The plugins installed and not removed, whose notes are shown.
fn installed_plugins()
-> aspen_schema::plugin::BoxedQuery<'static, diesel::pg::Pg, diesel::sql_types::Text> {
    aspen_schema::plugin::table
        .select(aspen_schema::plugin::id)
        .filter(aspen_schema::plugin::removed_at.is_null())
        .into_boxed()
}

/// The annotations of `messages`, which the caller has already been allowed to read.
pub async fn of_messages(
    state: &GlobalServerContext,
    messages: &[MessageId],
) -> crate::Result<Vec<MessageAnnotation>> {
    if messages.is_empty() {
        return Ok(Vec::new());
    }
    let mut conn = state.connection_pool.get().await?;
    Ok(message_annotation::table
        .select(MessageAnnotationRow::as_select())
        .filter(message_annotation::message.eq_any(messages))
        // A removed plugin's notes are read nowhere while a job takes them away.
        .filter(message_annotation::plugin.eq_any(installed_plugins()))
        .order(message_annotation::id.asc())
        .load(conn.as_mut())
        .await?
        .into_iter()
        .map(MessageAnnotation::from)
        .collect())
}

/// The annotations of `subject`'s profile as `viewer` may see them: those of the plugins that
/// run in a community the two share (for the subject, one of their own), the communities their
/// events reach ([`shown_in`]), and none for anyone else.
pub async fn of_user(
    state: &GlobalServerContext,
    viewer: UserId,
    subject: UserId,
) -> crate::Result<Vec<UserAnnotation>> {
    use aspen_schema::{community_plugin, plugin};
    let mut conn = state.connection_pool.get().await?;
    let viewers = diesel::alias!(community_user as viewers);
    let shared: Vec<CommunityId> = community_user::table
        .select(community_user::community)
        .filter(community_user::user.eq(subject))
        .filter(
            community_user::community.eq_any(
                viewers
                    .select(viewers.field(community_user::community))
                    .filter(viewers.field(community_user::user).eq(viewer)),
            ),
        )
        .filter(community_user::community.eq_any(crate::community::live()))
        .load(conn.as_mut())
        .await?;
    if shared.is_empty() {
        return Ok(Vec::new());
    }
    let shown_here = community_plugin::table
        .select(community_plugin::plugin)
        .filter(community_plugin::community.eq_any(shared))
        .filter(community_plugin::enabled);
    Ok(user_annotation::table
        .inner_join(plugin::table.on(plugin::id.eq(user_annotation::plugin)))
        .select(UserAnnotationRow::as_select())
        .filter(user_annotation::user.eq(subject))
        // A removed plugin's notes are read nowhere while a job takes them away.
        .filter(plugin::removed_at.is_null())
        // Nor those of a plugin no longer granted to note people, so the catalogue's
        // `annotatesUsers` says whose notes this read can answer.
        .filter(plugin::granted.contains(vec![Some(
            super::PluginPermission::UsersAnnotate.to_string(),
        )]))
        .filter(
            plugin::mode
                .eq(super::Mode::Everywhere.to_string())
                .or(user_annotation::plugin.eq_any(shown_here)),
        )
        .order(user_annotation::id.asc())
        .load(conn.as_mut())
        .await?
        .into_iter()
        .map(UserAnnotation::from)
        .collect())
}
