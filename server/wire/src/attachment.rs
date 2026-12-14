//! An attachment's preview, and what its record assumes of a deployment that predates a field.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// A smaller copy of an attachment for showing it inline: a picture fitted within the preview
/// box and encoded for the web, the same of an SVG drawn at its own size, or of a video's
/// poster.
// The box is `aspen_previews::BOX`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentPreview {
    /// Where the preview is read from, without a session.
    pub url: String,
    /// The preview's media type, which may differ from the original's.
    pub mime_type: String,
    /// Its width in pixels, as it is shown upright.
    pub width: u32,
    /// Its height in pixels, as it is shown upright.
    pub height: u32,
}

/// What `Attachment::inline` is when a deployment that predates it leaves it out: those served
/// every picture's original for showing in place.
pub fn shown_inline_by_default() -> bool {
    true
}
