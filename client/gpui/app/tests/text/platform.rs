//! The text system the checks run over: the one the app draws with on the platform they run on,
//! with the system's fonts. Every platform shapes with the cosmic-text text system; on macOS it
//! shapes for Core Text, which draws its glyphs (`gpui_platform_apple`, held by `seam`).

use std::sync::Arc;

pub use gpui_renderer_wgpu::FaceSource;

#[cfg(target_os = "macos")]
pub use gpui_platform_apple::AppleTextSystem as Platform;
#[cfg(not(target_os = "macos"))]
pub use gpui_renderer_wgpu::CosmicTextSystem as Platform;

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
