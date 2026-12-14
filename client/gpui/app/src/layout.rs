//! Where the window stands against the TypeScript client's one layout breakpoint
//! (`core::layout::medium_screen`).

use aspen_client_core::layout::medium_screen;
use gpui_kit::Window;

/// Whether the window lays out as a wide screen (`useMediaQuery(MEDIUM_SCREEN)`): a phone's
/// finger is the coarse pointer that makes a short window a phone's.
pub fn medium_window(window: &Window) -> bool {
    let viewport = window.viewport_size();
    let rem = f32::from(window.rem_size());
    let fine_pointer = !cfg!(any(target_os = "ios", target_os = "android"));
    medium_screen(
        f32::from(viewport.width) / rem,
        f32::from(viewport.height) / rem,
        fine_pointer,
    )
}
