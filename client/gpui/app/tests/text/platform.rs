//! The text system the checks run over: the one the app draws with on the platform they run on,
//! Core Text on macOS and cosmic-text everywhere else, each with the system's fonts.

use std::sync::Arc;

#[cfg(target_os = "macos")]
pub use gpui_platform_apple::{AppleTextSystem as Platform, FaceSource};
#[cfg(not(target_os = "macos"))]
pub use gpui_renderer_wgpu::{CosmicTextSystem as Platform, FaceSource};

#[cfg(target_os = "macos")]
pub fn new() -> Arc<Platform> {
    Arc::new(Platform::new())
}

#[cfg(not(target_os = "macos"))]
pub fn new() -> Arc<Platform> {
    // The family GPUI's Linux platform falls back to when one is missing; the app never asks for
    // one that is.
    Arc::new(Platform::new("IBM Plex Sans"))
}
