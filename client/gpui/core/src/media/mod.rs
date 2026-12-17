//! What a message carries besides its text, sorted for drawing: its attachments as pictures,
//! videos, sounds, text files, and other files (`MessageMedia` in `Attachments.tsx`), the
//! pictures and cards its link previews make (`linkPictures.ts`), and where each is read from
//! (`images.ts`). Every address a deployment sent passes [`crate::safe_url`] first.

pub mod fit;
pub mod h264;
pub mod playing;
pub mod text;
pub mod video;

use crate::safe_url::media_url;
use aspen_client_markup::normalized_url;
use aspen_client_markup::pictures::{image_urls, only_image_links};
use aspen_wire::AttachmentId;
use aspen_wire::link_preview::LinkPreview;
use aspen_wire::message_enum::Attachment;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

/// How many of a message's pictures show inline; the rest are behind a `+N` tile that opens
/// the gallery.
pub const INLINE_IMAGE_LIMIT: usize = 3;

/// The tallest a picture is drawn inline, in logical pixels (`max-h-80`).
pub const MAX_PICTURE_HEIGHT: f32 = 320.;

/// A picture a message shows: where its bytes are and what to call it.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    /// The original: what is saved and opened, and shown at full size unless `shown` says
    /// otherwise.
    pub src: String,
    pub name: String,
    /// The attachment it is, when it is one rather than a link's picture.
    pub attachment: Option<AttachmentId>,
    /// Its size in pixels, when known before it loads, so its room is kept for it.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// What it shows, in its uploader's words; never blank.
    pub description: Option<String>,
    /// The smaller copy the server made for showing it inline, when it made one worth having.
    pub preview: Option<InlinePreview>,
    /// What is shown of it at full size and copied as a picture, when that is not `src`: the
    /// preview of an attachment whose original is served to be saved (`Attachment.inline`).
    pub shown: Option<String>,
    /// Whether its uploader marked it a spoiler, covered until the reader reveals it.
    pub spoiler: bool,
}

impl Picture {
    /// What is shown of it at full size (`shownSrc`).
    pub fn shown(&self) -> &str {
        self.shown.as_deref().unwrap_or(&self.src)
    }

    /// The text that stands for it where it cannot be seen: its description, or else `unnamed`,
    /// the name it goes by worded as a picture's (`pictureAlt`).
    pub fn alt(&self, unnamed: impl FnOnce(&str) -> String) -> String {
        self.description
            .clone()
            .unwrap_or_else(|| unnamed(&self.name))
    }
}

/// A smaller copy of a picture, or a video's poster, and its size in pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct InlinePreview {
    pub src: String,
    pub width: u32,
    pub height: u32,
}

/// The inline copy an attachment's record names, when it is at an address a deployment may
/// serve.
pub fn inline_preview(attachment: &Attachment, loopback: bool) -> Option<InlinePreview> {
    let preview = attachment.preview.as_ref()?;
    Some(InlinePreview {
        src: media_url(&preview.url, loopback)?,
        width: preview.width,
        height: preview.height,
    })
}

/// The media type's essence, lower case: what it is before any parameter.
pub(crate) fn essence(mime_type: &str) -> String {
    mime_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

pub fn is_image_type(mime_type: &str) -> bool {
    mime_type.to_ascii_lowercase().starts_with("image/")
}

pub fn is_video_type(mime_type: &str) -> bool {
    mime_type.to_ascii_lowercase().starts_with("video/")
}

pub fn is_audio_type(mime_type: &str) -> bool {
    mime_type.to_ascii_lowercase().starts_with("audio/")
}

/// Whether a file is one a description is offered for: a picture or a video.
pub fn describable(mime_type: &str) -> bool {
    mime_type.starts_with("image/") || mime_type.starts_with("video/")
}

/// Where a picture attachment can be seen: its original or the server's smaller copy where
/// there is one, as `prefer_preview` says, and only the copy when the original is served to be
/// saved (an SVG). `None` for one that is not a picture, that has nothing to see yet, or whose
/// address is not one a deployment may serve (`pictureSrc`). Every view that shows a picture
/// attachment outside a message (the message box's thumbnails, a pending message's chips)
/// takes its address from here.
pub fn picture_src(
    attachment: &Attachment,
    prefer_preview: bool,
    loopback: bool,
) -> Option<String> {
    if !is_image_type(&attachment.mime_type) {
        return None;
    }
    let preview = attachment.preview.as_ref().map(|preview| &preview.url);
    if !attachment.inline {
        return media_url(preview?, loopback);
    }
    let src = match preview {
        Some(preview) if prefer_preview => preview,
        _ => &attachment.download_url,
    };
    media_url(src, loopback)
}

/// Characters a file name is shown without: format characters (the bidirectional overrides
/// and isolates, zero-width spaces and joiners), which can make `gpj.exe` read as `exe.jpg` or
/// hide part of a name, and control characters, which have no place in one.
static HIDDEN: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"[\p{Cf}\p{Cc}]").expect("a valid pattern"));

/// A file name someone else chose, as it is shown and saved: without the characters that change
/// how the rest reads (`plainFileName`).
pub fn plain_file_name(name: &str) -> String {
    HIDDEN.replace_all(name, "").into_owned()
}

/// An attachment as a message shows it: its record with its name made plain and its address
/// checked.
#[derive(Debug, Clone)]
pub struct Shown {
    pub id: AttachmentId,
    pub file_name: String,
    pub mime_type: String,
    /// Where the original is read and saved from, checked ([`media_url`]).
    pub download_url: String,
    pub description: Option<String>,
    pub preview: Option<InlinePreview>,
    pub spoiler: bool,
}

/// A text or code file, and how its lines are drawn: as written (`None`), or highlighted as
/// the language named.
#[derive(Debug, Clone)]
pub struct TextFile {
    pub file: Shown,
    pub language: Option<String>,
}

/// What a message's attachments are drawn as, each kind in the order the message names them.
#[derive(Debug, Clone, Default)]
pub struct Sorted {
    /// Its pictures, then the pictures its link previews found.
    pub pictures: Vec<Picture>,
    pub files: Vec<Shown>,
    pub texts: Vec<TextFile>,
    /// Videos the server took a poster of.
    pub videos: Vec<Shown>,
    pub sounds: Vec<Shown>,
    /// Attachments whose record the deployment refused, or names at an address it may not
    /// serve.
    pub unavailable: Vec<AttachmentId>,
    /// Attachments whose record is on its way.
    pub coming: Vec<AttachmentId>,
}

/// How the store holds one of a message's attachments.
pub enum Held<'a> {
    Record(&'a Attachment),
    /// The deployment said it is not there.
    Missing,
    /// Not read yet.
    Coming,
}

/// Sorts a message's attachments for drawing, then adds `link_pictures`, the pictures its links'
/// previews found. A picture served for showing in place is a picture; one served to be saved
/// is a picture only through its preview, until which an SVG shows as text and any other as a
/// file. A video is drawn by its poster, and without one is a file.
pub fn sort(
    attachments: &[(AttachmentId, Held<'_>)],
    link_pictures: Vec<Picture>,
    loopback: bool,
) -> Sorted {
    let mut sorted = Sorted::default();
    for (id, held) in attachments {
        let record = match held {
            Held::Record(record) => record,
            Held::Missing => {
                sorted.unavailable.push(*id);
                continue;
            }
            Held::Coming => {
                sorted.coming.push(*id);
                continue;
            }
        };
        let Some(download_url) = media_url(&record.download_url, loopback) else {
            sorted.unavailable.push(*id);
            continue;
        };
        let preview = inline_preview(record, loopback);
        let shown = Shown {
            id: *id,
            file_name: plain_file_name(&record.file_name),
            mime_type: record.mime_type.clone(),
            download_url,
            description: record
                .description
                .clone()
                .filter(|description| !description.trim().is_empty()),
            preview: preview.clone(),
            spoiler: record.spoiler,
        };
        let picture = |preview: Option<InlinePreview>, shown_src: Option<String>| Picture {
            src: shown.download_url.clone(),
            name: shown.file_name.clone(),
            attachment: Some(*id),
            width: preview
                .as_ref()
                .filter(|_| shown_src.is_some())
                .map(|preview| preview.width)
                .or(record.width),
            height: preview
                .as_ref()
                .filter(|_| shown_src.is_some())
                .map(|preview| preview.height)
                .or(record.height),
            description: shown.description.clone(),
            preview,
            shown: shown_src,
            spoiler: shown.spoiler,
        };
        if is_image_type(&record.mime_type) && record.inline {
            sorted.pictures.push(picture(preview, None));
        } else if is_image_type(&record.mime_type)
            && let Some(preview) = preview
        {
            // Its original is served to be saved, so its preview is all that is shown of it.
            let src = preview.src.clone();
            sorted.pictures.push(picture(Some(preview), Some(src)));
        } else if is_video_type(&record.mime_type) && record.preview.is_some() {
            sorted.videos.push(shown);
        } else if is_audio_type(&record.mime_type) {
            sorted.sounds.push(shown);
        } else {
            match text::text_language(&shown.file_name, &shown.mime_type) {
                None => sorted.files.push(shown),
                Some(language) => sorted.texts.push(TextFile {
                    file: shown,
                    language,
                }),
            }
        }
    }
    sorted.pictures.extend(link_pictures);
    sorted
}

/// The pictures to show inline, and how many more the `+N` tile accounts for.
pub fn split_inline(pictures: &[Picture]) -> (&[Picture], usize) {
    if pictures.len() <= INLINE_IMAGE_LIMIT {
        (pictures, 0)
    } else {
        (
            &pictures[..INLINE_IMAGE_LIMIT],
            pictures.len() - INLINE_IMAGE_LIMIT,
        )
    }
}

/// The room a picture of known size takes, in logical pixels, before and after it loads: as
/// wide as it is, or as `MAX_PICTURE_HEIGHT` allows, and no wider than `column`, at its own
/// proportions (`keptRoom`, under `max-w-full`).
pub fn kept_room(width: u32, height: u32, column: f32) -> (f32, f32) {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let shown = width
        .min(MAX_PICTURE_HEIGHT * width / height)
        .min(column.max(0.));
    (shown, shown * height / width)
}

/// What a message's link previews are drawn as (`linkPictures`).
#[derive(Debug, Clone, Default)]
pub struct LinkPictures {
    /// The previews drawn as pictures among the message's own.
    pub pictures: Vec<Picture>,
    /// The previews drawn as cards, each with whether it is of a link inside a spoiler and so
    /// drawn covered.
    pub cards: Vec<(LinkPreview, bool)>,
    /// Whether the message is nothing but links drawn as pictures, so its text is left out.
    pub picture_only: bool,
}

/// The form two addresses are compared in: a link as the message's text writes it against a
/// preview's `url`, which the server writes as a WHATWG URL serializes it. The text itself
/// where it is no URL.
fn comparable(url: &str) -> String {
    normalized_url(url).unwrap_or_else(|| url.to_owned())
}

/// A preview the server made from a link that is itself a picture: a picture, no text.
fn is_picture_only(preview: &LinkPreview) -> bool {
    preview.image_url.is_some() && preview.title.is_none() && preview.description.is_none()
}

/// Sorts `previews`, the link previews of a message whose text is `content`, into pictures and
/// cards. A preview's picture at an address a deployment may not serve is taken as none.
///
/// Every picture is the server's copy of what it found behind a link, never the link itself:
/// loading a picture from wherever a message points would tell whoever serves it the address of
/// everyone who reads the message. So a link to a picture stays a link until its preview comes
/// with a picture, and stays one when the preview has none. A preview of a link inside a
/// spoiler would give the spoiler away, so it is always a card, drawn covered.
pub fn link_pictures(content: &str, previews: &[LinkPreview], loopback: bool) -> LinkPictures {
    let previews: Vec<LinkPreview> = previews
        .iter()
        .map(|preview| LinkPreview {
            image_url: preview
                .image_url
                .as_deref()
                .and_then(|url| media_url(url, loopback)),
            ..preview.clone()
        })
        .collect();
    let spoilered: BTreeSet<String> = if previews.is_empty() {
        BTreeSet::new()
    } else {
        aspen_client_markup::spoilered_links(content)
    };
    let is_spoilered = |preview: &LinkPreview| spoilered.contains(&comparable(&preview.url));
    // A link that looks like a picture by its extension is drawn from the preview's picture: a
    // share page named like a gif is a page, and only its preview's picture is the gif.
    // Of two previews of one address, the later is the one taken.
    let found: HashMap<String, &LinkPreview> = previews
        .iter()
        .filter(|preview| preview.image_url.is_some() && !is_spoilered(preview))
        .map(|preview| (comparable(&preview.url), preview))
        .collect();
    let as_picture = |preview: &LinkPreview, name: &str| Picture {
        src: preview.image_url.clone().unwrap_or_default(),
        name: name.to_owned(),
        attachment: None,
        width: preview.image_width,
        height: preview.image_height,
        description: None,
        preview: None,
        shown: None,
        spoiler: false,
    };
    // Two links that differ only as written are one address, and one picture.
    let mut shown: HashSet<String> = HashSet::new();
    let mut pictures = Vec::new();
    for url in image_urls(content) {
        let address = comparable(&url);
        if shown.contains(&address) {
            continue;
        }
        if let Some(preview) = found.get(&address) {
            shown.insert(address);
            pictures.push(as_picture(preview, &url));
        }
    }
    // A link already shown as a picture needs no card for the same address; the links the
    // server found to be pictures themselves join the message's pictures, and the rest are cards.
    let rest: Vec<&LinkPreview> = previews
        .iter()
        .filter(|preview| !shown.contains(&comparable(&preview.url)))
        .collect();
    for preview in &rest {
        if is_picture_only(preview) && !is_spoilered(preview) {
            pictures.push(as_picture(preview, &preview.url));
        }
    }
    let drawn: HashSet<String> = pictures
        .iter()
        .map(|picture| comparable(&picture.name))
        .collect();
    let cards = rest
        .into_iter()
        .filter(|preview| !is_picture_only(preview) || is_spoilered(preview))
        .map(|preview| (preview.clone(), is_spoilered(preview)))
        .collect();
    LinkPictures {
        picture_only: only_image_links(content, |url| drawn.contains(&comparable(url))),
        pictures,
        cards,
    }
}

#[cfg(test)]
mod tests;
