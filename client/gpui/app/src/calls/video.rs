//! The pictures of a call's videos as the call screen draws them: those wanted are watched, each
//! for as long as it is, and [`Videos`] gives the newest picture of each. A desktop makes an image
//! of each frame WebRTC hands it; a page's browser plays each video, and the renderer reads it.

use voice_client::peer_connection::TrackId;

#[cfg(native_media)]
mod native;
#[cfg(native_media)]
pub use native::{Picture, Videos};
#[cfg(target_family = "wasm")]
mod web;
#[cfg(target_family = "wasm")]
pub use web::{Picture, Videos};

/// The most of a picture its place draws, in device pixels: a desktop's frame is scaled down to
/// fit within it before it leaves WebRTC, so a small place does not pay for a large frame. A
/// browser's is drawn from its own size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound {
    /// A camera, in its tile or full screen. A camera's picture is never shown wider than the
    /// call screen's four columns, nor taller than most of the window, so this is room enough
    /// for it on a dense display; a camera asked for gives 1920×1080 at most.
    Camera,
    /// A shared screen shown large or full screen: its own size, so its text is as sharp as
    /// the screen it was shared from.
    Whole,
    /// A shared screen's thumbnail, twice its logical size for a dense display.
    Thumbnail,
}

/// A video to watch: its track, whether it is mirrored (the user's own camera), and its bound.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    pub track: TrackId,
    pub mirror: bool,
    pub bound: Bound,
}
