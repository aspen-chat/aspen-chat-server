//! Server-side link preview generation.
//!
//! Aspen is the authoritative source of link-preview metadata and thumbnails
//! for every message body: URL extraction, outbound HTTP, HTML parsing, and
//! image storage all happen on the server (fetching and parsing pages in
//! `aspen_link_preview`) so the user's IP is never exposed to a
//! third-party origin just by rendering a chat message, and so every
//! connected client (across platforms) paints the same card from the same
//! metadata.
//!
//! 1. [`extract_preview_urls`] reads a markdown body as both clients do and
//!    collects the `http(s)` links they show, in order: addresses and bare
//!    domains in its text, and in the source of named links, pictures, and
//!    definitions, which are shown as they were written, but never in code.
//!    It dedupes and caps them at [`MAX_LINK_PREVIEWS_PER_MESSAGE`].
//! 2. [`spawn_preview_fetch`] fires off a `tokio::spawn` background task that
//!    (a) fetches each URL's HTML with `reqwest` under strict byte / time
//!    limits, (b) parses Open Graph / Twitter Card / `<title>` / `<meta
//!    name="description">` / `<meta name="theme-color">` via `html5ever`'s
//!    tokenizer, (c) downloads the referenced `og:image` and uploads the
//!    bytes to the S3 media store, (d) writes a fresh set of
//!    `message_link_preview` rows, if the message, locked, is not deleted and
//!    still says what the links were found in (otherwise it discards them and
//!    their pictures), and (e) broadcasts a message `Update`
//!    carrying the new `link_previews` so connected clients can swap the
//!    empty-preview card stack on the message for the populated one without
//!    reloading the channel. Reddit gives an unrecognised crawler a script
//!    challenge rather than its pages, so its posts are read from its oEmbed
//!    endpoint and embed page instead (`reddit`).
//! 3. [`load_previews`] batches preview rows back out for REST reads,
//!    templating each row's `image_id` into a public download URL via
//!    [`MediaStore::public_url`].
//! 4. [`delete_images_for_message`] deletes a message's previews and their
//!    pictures when an edit changes its content, which fetches them again.
//!    Deleting a message keeps its previews, for the warnings and report
//!    reviews that show it; [`note_deleted`] records when, and the recurring
//!    job `purgeEvidence` deletes their pictures once the deployment's
//!    `evidence_retention_days` have passed and no report case holds them
//!    ([`purge_kept_pictures`]).
//!
//! Every fetch, of a page, its picture, or a redirect either leads to, reaches only public
//! addresses (`app::outbound`), and only their ports 80 and 443 (`fetch::may_fetch`), so a
//! message cannot make the server reach a service inside its own network, nor another service
//! at a public address, its own among them.
//!
//! Fetching is bounded on each server: at most [`MAX_FETCHING_PER_AUTHOR`] of one author's
//! messages at once, and each page or picture fetched in a turn (`aspen_link_preview::turn`):
//! one of the server's places, taken once the link's site has budget left of the fetching time
//! it may spend, so a slow site cannot hold every place. Every link of a message has until
//! [`MESSAGE_DEADLINE`] after it was sent; a link whose turn or answer has not come by then goes
//! without a preview, and an author past their limit goes without any. Previews are a nicety,
//! and a queue that grew with every message sent would hold their text and the work of fetching
//! for as long as sending outpaced it.
//! A picture is stored only when it is a PNG, JPEG, WebP, or GIF (`app::icon::IMAGE_TYPES`),
//! with exactly that type, so nothing stored for a preview runs script when opened from storage;
//! a page whose picture is of another kind (an SVG) is previewed without one.
//!
//! Preview thumbnails are downloaded by clients directly from the
//! anonymous-read endpoint behind [`crate::media_store::MediaStore::public_url`];
//! the API never serves the bytes itself.
//!
//! The metadata side of (b) goes through a process-local LRU cache keyed by
//! URL so repeated mentions of the same link don't hammer the third-party
//! origin. Image bytes are intentionally *not* cached — every materialised
//! preview row owns a fresh S3 object, which keeps the delete lifecycle
//! trivial (no ref-counting, no orphan sweeps).

mod urls;

pub use urls::{extract_preview_urls, extract_urls};

use crate::context::GlobalServerContext;
use crate::media_store::MediaStore;
use crate::{LinkPreviewImageId, MessageId, UserId};
use aspen_link_preview::fetch::{fetch_metadata, http_client, may_fetch};
use aspen_link_preview::html_meta::ParsedMetadata;
use aspen_link_preview::turn::turns;
use aspen_schema::{message, message_link_preview};
use aspen_wire::link_preview::{LinkPreview, VideoEmbed};
use aspen_wire::message_enum::server_event::{MessageEvent, ServerEvent};
use diesel::{ExpressionMethods, Insertable, OptionalExtension, QueryDsl, Queryable, Selectable};
use diesel_async::AsyncPgConnection;
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, RunQueryDsl};
use futures_util::stream::StreamExt;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::time::Instant;
use tracing::{debug, info, warn};
use url::Url;

pub fn image_storage_key(id: LinkPreviewImageId) -> String {
    crate::media_store::PublicPrefix::LinkPreviewImages.key(id.0)
}

/// Hard ceiling on how many preview cards a single message can carry.
///
/// Three is enough for a message that genuinely shares a handful of related
/// links (a comparison, a list of references) while keeping the per-message
/// outbound-fetch cost bounded. The limit is enforced at extraction time in
/// [`extract_preview_urls`], so downstream code — including the DB insert
/// and the client render path — can assume preview lists are already
/// small and free of duplicates.
pub const MAX_LINK_PREVIEWS_PER_MESSAGE: usize = 3;

/// Maximum number of image bytes we'll read from any single preview image.
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;

/// How long after it is sent a message's links may take to be previewed, waiting for their
/// turns and fetching their pages and pictures; a link not previewed by then goes without.
const MESSAGE_DEADLINE: Duration = Duration::from_secs(15);

/// The most of one author's messages whose previews one server fetches at once; their further
/// messages go without previews until one is done.
const MAX_FETCHING_PER_AUTHOR: usize = 2;

/// How many of each author's messages are having their previews fetched on this server.
static FETCHING_BY_AUTHOR: LazyLock<Mutex<HashMap<UserId, usize>>> =
    LazyLock::new(Default::default);

/// One of an author's [`MAX_FETCHING_PER_AUTHOR`] places, given back when dropped.
struct AuthorPlace(UserId);

impl AuthorPlace {
    fn take(author: UserId) -> Option<Self> {
        let mut fetching = FETCHING_BY_AUTHOR.lock().unwrap_or_else(|e| e.into_inner());
        let count = fetching.entry(author).or_default();
        if *count >= MAX_FETCHING_PER_AUTHOR {
            return None;
        }
        *count += 1;
        Some(Self(author))
    }
}

impl Drop for AuthorPlace {
    fn drop(&mut self) {
        let mut fetching = FETCHING_BY_AUTHOR.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = fetching.get_mut(&self.0) {
            *count -= 1;
            if *count == 0 {
                fetching.remove(&self.0);
            }
        }
    }
}

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = message_link_preview)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct LinkPreviewRow {
    pub message_id: MessageId,
    #[allow(dead_code)] // used only for the ORDER BY column selection
    pub position: i32,
    pub url: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub site_name: Option<String>,
    pub image_id: Option<LinkPreviewImageId>,
    // Stored on the row so an operator inspecting the database can match a
    // thumbnail back to its origin content type without round-tripping S3
    // metadata. Not surfaced on the wire DTO: clients learn the type from
    // the `Content-Type` header on the public download.
    #[allow(dead_code)]
    pub image_mime_type: Option<String>,
    pub theme_color: Option<String>,
    pub video_src: Option<String>,
    pub video_width: Option<i32>,
    pub video_height: Option<i32>,
    pub image_width: Option<i32>,
    pub image_height: Option<i32>,
}

impl LinkPreviewRow {
    fn into_wire(self, media_store: &MediaStore) -> LinkPreview {
        let image_url = self
            .image_id
            .map(|id| media_store.public_url(&image_storage_key(id)));
        let video = match (self.video_src, self.video_width, self.video_height) {
            (Some(src), Some(width), Some(height)) => Some(VideoEmbed {
                src,
                width: width.unsigned_abs(),
                height: height.unsigned_abs(),
            }),
            _ => None,
        };
        LinkPreview {
            url: self.url,
            title: self.title,
            description: self.description,
            site_name: self.site_name,
            image_url,
            image_width: self.image_width.map(i32::unsigned_abs),
            image_height: self.image_height.map(i32::unsigned_abs),
            theme_color: self.theme_color,
            video,
        }
    }
}

/// In-memory representation of a single fully-fetched preview, used to hand
/// the metadata + image-id pair from the concurrent fetchers into the DB
/// commit step.
struct Materialised {
    url: String,
    metadata: ParsedMetadata,
    image: Option<PreviewImage>,
}

/// A preview picture as stored: its id, its type, and its size in pixels when its header says.
struct PreviewImage {
    id: LinkPreviewImageId,
    mime_type: String,
    size: Option<(i32, i32)>,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = message_link_preview)]
struct NewLinkPreviewRow<'a> {
    message_id: MessageId,
    position: i32,
    url: &'a str,
    title: Option<&'a str>,
    description: Option<&'a str>,
    site_name: Option<&'a str>,
    image_id: Option<LinkPreviewImageId>,
    image_mime_type: Option<&'a str>,
    theme_color: Option<&'a str>,
    video_src: Option<&'a str>,
    video_width: Option<i32>,
    video_height: Option<i32>,
    image_width: Option<i32>,
    image_height: Option<i32>,
}

/// Download a preview image, in a turn of its own site's by `deadline`, and push it through the
/// media store.
///
/// Failures are intentionally swallowed (logged at `warn`): the text preview
/// is still worth showing without a thumbnail, and the cost of aborting the
/// whole preview because one image didn't come back in time would be strictly
/// worse.
async fn fetch_and_store_image(
    state: &GlobalServerContext,
    image_url: &str,
    deadline: Instant,
) -> Option<PreviewImage> {
    // A page names its picture, which may be at an address inside a network (`app::outbound`)
    // or another port.
    let Some(url) = Url::parse(image_url).ok().filter(may_fetch) else {
        debug!(url = image_url, "preview image URL refused");
        return None;
    };
    let Some(mut turn) = turns().take(&url, deadline).await else {
        debug!(
            url = image_url,
            "preview image skipped: its site's turn did not come in time"
        );
        return None;
    };
    let Ok(downloaded) = tokio::time::timeout_at(deadline, download_image(image_url)).await else {
        debug!(
            url = image_url,
            "preview image skipped: not fetched in time"
        );
        return None;
    };
    // Storing it waits on nothing of its site's, but holds its bytes, so it keeps the place.
    turn.fetched();
    let (bytes, mime_type) = downloaded?;
    // Its size, read from its header, lets readers make room for it before it loads. A
    // picture whose header gives none, or more pixels than an icon may have
    // (`app::icon::MAX_PIXELS`), which every reader would decode whole, is left out.
    let Some((width, height)) = crate::icon::size_within(&bytes, crate::icon::MAX_PIXELS) else {
        info!(
            url = image_url,
            "preview image refused: no size, or too many pixels"
        );
        return None;
    };
    let size = i32::try_from(width).ok().zip(i32::try_from(height).ok());
    let id = LinkPreviewImageId::new();
    let key = image_storage_key(id);
    if let Err(e) = state.media_store.put_bytes(&key, bytes, &mime_type).await {
        warn!(
            error = e.to_string(),
            "failed to upload preview image to media store"
        );
        debug!(url = image_url, "the preview image that was not stored");
        return None;
    }
    Some(PreviewImage {
        id,
        mime_type,
        size,
    })
}

/// A preview picture's bytes and type, when it answers with one a picture may be stored as and
/// is no larger than [`MAX_IMAGE_BYTES`].
async fn download_image(image_url: &str) -> Option<(Vec<u8>, String)> {
    let response = match http_client().get(image_url).send().await {
        Ok(r) => r,
        Err(e) => {
            debug!(
                url = image_url,
                error = e.to_string(),
                "preview image fetch failed"
            );
            return None;
        }
    };
    if !response.status().is_success() {
        return None;
    }
    let mime_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    // Only the kinds an icon may be (`app::icon::IMAGE_TYPES`), stored as exactly that type:
    // an SVG, or any other kind, served from storage could run what it holds. The card keeps
    // its text without a picture.
    let essence = mime_type.split(';').next().unwrap_or_default().trim();
    let mime_type = crate::icon::IMAGE_TYPES
        .iter()
        .find(|allowed| **allowed == essence)
        .map(|allowed| (*allowed).to_owned())?;
    let mut bytes: Vec<u8> = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            return None;
        };
        if bytes.len() + chunk.len() > MAX_IMAGE_BYTES {
            // Image too big; don't bother uploading a partial.
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() {
        return None;
    }
    Some((bytes, mime_type))
}

/// Spawn a background task to materialise previews for a message.
///
/// This is fire-and-forget: callers publish the `Create` event with an empty
/// `link_previews` list and immediately return to the client. When the task
/// finishes it (atomically) replaces the existing preview rows and publishes
/// a message `Update` carrying the new `link_previews` so subscribers can
/// update their rendered messages in place. Past the limits on fetching (see the module docs),
/// the message goes without some of its previews, or all of them.
pub fn spawn_preview_fetch(
    state: GlobalServerContext,
    author: UserId,
    message_id: MessageId,
    content: &str,
) {
    let urls = extract_preview_urls(content);
    let content = content.to_owned();
    if urls.is_empty() {
        // Nothing to do; any previously-attached previews (e.g. from a prior version of this
        // message) have already been cleared by the edit path, and the caller has already
        // published the "empty previews" event on the transition that got us here.
        return;
    }
    let Some(place) = AuthorPlace::take(author) else {
        info!(
            message_id = message_id.0.to_string(),
            "link previews skipped: its author's other messages are still being previewed"
        );
        return;
    };
    let deadline = Instant::now() + MESSAGE_DEADLINE;
    tokio::spawn(async move {
        let _place = place;
        if let Err(e) = run_preview_fetch(&state, message_id, &content, urls, deadline).await {
            warn!(
                message_id = message_id.0.to_string(),
                error = e.to_string(),
                "link preview background task failed"
            );
        }
    });
}

/// Fetches the previews of `urls`, found in `content`, by `deadline`, and gives them to the
/// message, if it still says `content` and is not deleted when they are ready; an edit or a
/// deletion in the meantime discards them (an edit's own fetch brings the new set).
async fn run_preview_fetch(
    state: &GlobalServerContext,
    message_id: MessageId,
    content: &str,
    urls: Vec<Url>,
    deadline: Instant,
) -> crate::Result<()> {
    let metadata_results: Vec<(Url, Option<ParsedMetadata>)> =
        futures_util::future::join_all(urls.into_iter().map(|url| async move {
            let meta = fetch_metadata(&url, deadline).await;
            (url, meta)
        }))
        .await;

    // Each preview owns its image, so each row gets a fresh `LinkPreviewImageId`.
    let with_images = futures_util::future::join_all(metadata_results.into_iter().map(
        |(url, metadata)| async move {
            let metadata = metadata?;
            let image = match &metadata.image_url {
                Some(image_url) => fetch_and_store_image(state, image_url, deadline).await,
                None => None,
            };
            Some(Materialised {
                url: url.to_string(),
                metadata,
                image,
            })
        },
    ))
    .await;
    let materialised: Vec<Materialised> = with_images.into_iter().flatten().collect();
    let new_image_ids: Vec<LinkPreviewImageId> = materialised
        .iter()
        .filter_map(|m| m.image.as_ref().map(|image| image.id))
        .collect();

    let media_store = state.media_store.as_ref();
    let wire_previews: Vec<LinkPreview> = materialised
        .iter()
        .map(|m| LinkPreview {
            url: m.url.clone(),
            title: m.metadata.title.clone(),
            description: m.metadata.description.clone(),
            site_name: m.metadata.site_name.clone(),
            image_url: m
                .image
                .as_ref()
                .map(|image| media_store.public_url(&image_storage_key(image.id))),
            image_width: m
                .image
                .as_ref()
                .and_then(|image| image.size)
                .map(|(w, _)| w.unsigned_abs()),
            image_height: m
                .image
                .as_ref()
                .and_then(|image| image.size)
                .map(|(_, h)| h.unsigned_abs()),
            theme_color: m.metadata.theme_color.clone(),
            video: m.metadata.video.clone(),
        })
        .collect();

    let mut conn = state.connection_pool.get().await?;
    let txn_result: crate::Result<Option<Vec<LinkPreviewImageId>>> = conn
        .transaction::<_, crate::Error, _>(|conn| {
            let wire_previews = wire_previews.clone();
            let materialised_ref = &materialised;
            async move {
                // The message, locked against an edit or a deletion until this commits, must
                // still say what the previews were fetched for.
                let current: Option<String> = message::table
                    .select(message::content)
                    .filter(message::id.eq(message_id))
                    .filter(message::deleted_at.is_null())
                    .for_update()
                    .first(conn.as_mut())
                    .await
                    .optional()?;
                if current.as_deref() != Some(content) {
                    return Ok(None);
                }
                // Collect the image ids currently attached to this message so
                // we can drop them from S3 after the new generation commits.
                let stale_ids: Vec<Option<LinkPreviewImageId>> = message_link_preview::table
                    .select(message_link_preview::image_id)
                    .filter(message_link_preview::message_id.eq(message_id))
                    .load(conn.as_mut())
                    .await?;
                diesel::delete(message_link_preview::table)
                    .filter(message_link_preview::message_id.eq(message_id))
                    .execute(conn.as_mut())
                    .await?;
                for (i, m) in materialised_ref.iter().enumerate() {
                    let image_id = m.image.as_ref().map(|image| image.id);
                    let image_mime_type = m.image.as_ref().map(|image| image.mime_type.as_str());
                    let image_size = m.image.as_ref().and_then(|image| image.size);
                    let row = NewLinkPreviewRow {
                        message_id,
                        position: i as i32,
                        url: m.url.as_str(),
                        title: m.metadata.title.as_deref(),
                        description: m.metadata.description.as_deref(),
                        site_name: m.metadata.site_name.as_deref(),
                        image_id,
                        image_mime_type,
                        theme_color: m.metadata.theme_color.as_deref(),
                        video_src: m.metadata.video.as_ref().map(|v| v.src.as_str()),
                        video_width: m
                            .metadata
                            .video
                            .as_ref()
                            .and_then(|v| i32::try_from(v.width).ok()),
                        video_height: m
                            .metadata
                            .video
                            .as_ref()
                            .and_then(|v| i32::try_from(v.height).ok()),
                        image_width: image_size.map(|(w, _)| w),
                        image_height: image_size.map(|(_, h)| h),
                    };
                    diesel::insert_into(message_link_preview::table)
                        .values(&row)
                        .execute(conn.as_mut())
                        .await?;
                }
                // NATS-then-commit: publish before the transaction commits so
                // a transient NATS failure rolls back the row writes too.
                // This mirrors the ordering rule in AGENTS.md.
                let event = ServerEvent::Message(MessageEvent::Update {
                    id: message_id,
                    content: None,
                    attachments: None,
                    edited_at: None,
                    link_previews: Some(wire_previews),
                    thread: None,
                    mentions: None,
                    linked_messages: None,
                    altered_by: None,
                    card: None,
                    echo: None,
                });
                crate::publish_event(
                    state,
                    conn.as_mut(),
                    crate::EventScope::Message(message_id),
                    &event,
                )
                .await?;
                Ok(Some(stale_ids.into_iter().flatten().collect::<Vec<_>>()))
            }
            .scope_boxed()
        })
        .await;

    match txn_result {
        Ok(Some(stale_image_ids)) => {
            // Best-effort delete of the old generation's S3 objects. If the
            // deletion fails we leak an orphan; a future sweep job can clean
            // them up — same trade-off as `attachment::delete_attachment`.
            for id in stale_image_ids {
                if let Err(e) = state.media_store.delete(&image_storage_key(id)).await {
                    warn!(
                        error = e.to_string(),
                        id = id.0.to_string(),
                        "failed to delete stale preview image from media store"
                    );
                }
            }
            Ok(())
        }
        Ok(None) => {
            info!(
                message_id = message_id.0.to_string(),
                "link previews discarded: the message was edited or deleted while they were fetched"
            );
            delete_new_images(state, new_image_ids).await;
            Ok(())
        }
        Err(e) => {
            // Transaction failed (message was hard-deleted between the send
            // and now, NATS publish failed, etc). Drop any S3 uploads we
            // made so we don't leak orphaned preview bytes.
            delete_new_images(state, new_image_ids).await;
            Err(e)
        }
    }
}

/// Deletes the pictures stored for previews that were never given to their message.
async fn delete_new_images(state: &GlobalServerContext, new_image_ids: Vec<LinkPreviewImageId>) {
    for id in new_image_ids {
        if let Err(del_err) = state.media_store.delete(&image_storage_key(id)).await {
            warn!(
                error = del_err.to_string(),
                id = id.0.to_string(),
                "failed to clean up orphaned preview image after commit failure"
            );
        }
    }
}

/// Load all previews for `message_ids` in a single query and bucket them by
/// message id preserving the on-disk `position` order.
///
/// The `media_store` argument is the same one threaded through the rest of
/// the app; it's used here to template each row's `image_id` into a public
/// download URL so the wire DTO is what clients actually paint.
pub async fn load_previews(
    conn: &mut AsyncPgConnection,
    media_store: &MediaStore,
    message_ids: &[MessageId],
) -> crate::Result<HashMap<MessageId, Vec<LinkPreview>>> {
    if message_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<LinkPreviewRow> = message_link_preview::table
        .select(<LinkPreviewRow as diesel::SelectableHelper<
            diesel::pg::Pg,
        >>::as_select())
        .filter(message_link_preview::message_id.eq_any(message_ids))
        .order_by((
            message_link_preview::message_id.asc(),
            message_link_preview::position.asc(),
        ))
        .load(conn)
        .await?;
    let mut out: HashMap<MessageId, Vec<LinkPreview>> = HashMap::new();
    for row in rows {
        out.entry(row.message_id)
            .or_default()
            .push(row.into_wire(media_store));
    }
    Ok(out)
}

/// Deletes the previews of `message_id` and their pictures, inside the transaction of the edit
/// that changed its content. Deleting a picture is best-effort: one storage fails to delete is
/// logged, not retried.
pub async fn delete_images_for_message(
    state: &GlobalServerContext,
    conn: &mut AsyncPgConnection,
    message_id: MessageId,
) -> crate::Result<()> {
    let image_ids: Vec<Option<LinkPreviewImageId>> = message_link_preview::table
        .select(message_link_preview::image_id)
        .filter(message_link_preview::message_id.eq(message_id))
        .load(conn)
        .await?;
    diesel::delete(message_link_preview::table)
        .filter(message_link_preview::message_id.eq(message_id))
        .execute(conn)
        .await?;
    for id in image_ids.into_iter().flatten() {
        if let Err(e) = state.media_store.delete(&image_storage_key(id)).await {
            warn!(
                error = e.to_string(),
                id = id.0.to_string(),
                "failed to delete link preview image from media store"
            );
        }
    }
    Ok(())
}

/// Records that `messages` were deleted, inside the transaction that deletes them, on those of
/// their previews that have a picture, which `purgeEvidence` then finds through
/// `message_link_preview_kept`.
pub async fn note_deleted(
    conn: &mut AsyncPgConnection,
    messages: &[MessageId],
) -> crate::Result<()> {
    diesel::update(message_link_preview::table)
        .filter(message_link_preview::message_id.eq_any(messages))
        .filter(message_link_preview::image_id.is_not_null())
        .set(message_link_preview::message_deleted_at.eq(diesel::dsl::now))
        .execute(conn)
        .await?;
    Ok(())
}

/// Deletes up to `limit` pictures of the previews of messages deleted before `before` that no
/// report case holds (`attachment::evidence::HELD_SQL`), oldest first, keeping the previews'
/// text: each preview loses its picture in the database before its object is deleted, so none
/// is ever shown without one. Answers how many went.
pub async fn purge_kept_pictures(
    state: &GlobalServerContext,
    before: chrono::DateTime<chrono::Utc>,
    limit: i64,
) -> crate::Result<usize> {
    #[derive(diesel::QueryableByName)]
    struct Taken {
        #[diesel(sql_type = diesel::sql_types::Uuid)]
        image_id: LinkPreviewImageId,
    }
    let mut conn = state.connection_pool.get().await?;
    let taken: Vec<Taken> = diesel::sql_query(format!(
        r#"
        WITH due AS (
            SELECT p.message_id, p.position, p.image_id FROM message_link_preview p
            WHERE p.message_deleted_at < $1 AND p.image_id IS NOT NULL
              AND NOT EXISTS (SELECT 1 FROM report_case c
                              WHERE c.message = p.message_id AND ({held}))
            ORDER BY p.message_deleted_at
            LIMIT $2
            FOR UPDATE SKIP LOCKED
        )
        UPDATE message_link_preview p
        SET image_id = NULL, image_mime_type = NULL, image_width = NULL, image_height = NULL
        FROM due WHERE p.message_id = due.message_id AND p.position = due.position
        RETURNING due.image_id
        "#,
        held = crate::attachment::evidence::HELD_SQL,
    ))
    .bind::<diesel::sql_types::Timestamptz, _>(before)
    .bind::<diesel::sql_types::BigInt, _>(limit)
    .load(conn.as_mut())
    .await?;
    drop(conn);
    for Taken { image_id } in &taken {
        if let Err(e) = state
            .media_store
            .delete(&image_storage_key(*image_id))
            .await
        {
            warn!(
                error = e.to_string(),
                id = image_id.0.to_string(),
                "could not delete a deleted message's link preview picture"
            );
        }
    }
    Ok(taken.len())
}
