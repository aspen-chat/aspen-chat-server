//! Previews of links in messages.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// An embeddable player for a link to a video on an allowlisted provider. `src` is the
/// provider's own player page, always `https`, on a host the server allowlists; clients frame
/// it only after the reader asks to play.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VideoEmbed {
    /// The provider's player page, which clients frame.
    pub src: String,
    /// The player's width in pixels, as the provider gives it; with `height`, its shape.
    pub width: u32,
    /// The player's height in pixels, as the provider gives it.
    pub height: u32,
}

/// Wire-level representation of a single link preview.
#[crate::sent]
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LinkPreview {
    /// The link previewed, as found in the message's text.
    pub url: String,
    /// The page's title, from its Open Graph or Twitter tags or its `<title>`; `null` when it
    /// has none.
    pub title: Option<String>,
    /// The page's description, from its Open Graph, Twitter, or `description` tags or its lead
    /// text; `null` when it has none.
    pub description: Option<String>,
    /// The site's name, from its `og:site_name`; `null` when it has none.
    pub site_name: Option<String>,
    /// The page's picture, a copy the server keeps, read without a session; `null` when it has
    /// none or the picture could not be fetched.
    pub image_url: Option<String>,
    /// The picture's width in pixels, given with `imageHeight` or not at all, so readers can
    /// make room for it before it loads; `null` when not known.
    pub image_width: Option<u32>,
    /// The picture's height in pixels, as `imageWidth` is.
    pub image_height: Option<u32>,
    /// The page's `theme-color`, a CSS colour (a hex colour, a colour keyword, or a colour
    /// function of numbers), a dark scheme's first; `null` when it gives none.
    pub theme_color: Option<String>,
    /// The player to embed when the link is a video on a provider the server embeds players
    /// from; `null` otherwise.
    pub video: Option<VideoEmbed>,
}
