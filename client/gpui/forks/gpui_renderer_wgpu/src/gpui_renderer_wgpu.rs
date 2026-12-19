// Aspen fork: COLRv1 colour glyphs, which the cosmic-text text system draws through it.
mod colr;
mod cosmic_text_system;
// Aspen fork: the textures of pictures read from a page's `<video>`.
#[cfg(all(feature = "renderer", target_family = "wasm"))]
mod live_images;
// Aspen fork: the renderer, behind the `renderer` feature, so the text system builds without
// wgpu for a platform that draws with another renderer (`Cargo.toml`).
#[cfg(feature = "renderer")]
mod wgpu_atlas;
#[cfg(feature = "renderer")]
mod wgpu_context;
#[cfg(feature = "renderer")]
mod wgpu_renderer;

pub use cosmic_text_system::*;
#[cfg(feature = "renderer")]
pub use wgpu;
#[cfg(feature = "renderer")]
pub use wgpu_atlas::*;
#[cfg(feature = "renderer")]
pub use wgpu_context::*;
#[cfg(all(
    feature = "renderer",
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
pub use wgpu_renderer::WgpuHeadlessRenderer;
#[cfg(feature = "renderer")]
pub use wgpu_renderer::{GpuContext, WgpuRenderer, WgpuSurfaceConfig};
