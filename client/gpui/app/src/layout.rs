//! Where the window stands against the TypeScript client's one layout breakpoint
//! (`core::layout::medium_screen`).

use aspen_client_core::layout::medium_screen;
use gpui_kit::Window;

/// Whether the window lays out as a wide screen (`useMediaQuery(MEDIUM_SCREEN)`): a phone's
/// finger is the coarse pointer that makes a short window a phone's.
pub fn medium_window(window: &Window) -> bool {
    let viewport = window.viewport_size();
    let rem = f32::from(window.rem_size());
    let fine_pointer = !touch_only();
    medium_screen(
        f32::from(viewport.width) / rem,
        f32::from(viewport.height) / rem,
        fine_pointer,
    )
}

/// The level of the heading that titles a pane of the conversation (a channel's, a DM's, a
/// thread's): 1 on one pane, where the pane is the page alone and its title the page's, and 2
/// beside the sidebar, whose title is the page's.
pub fn pane_heading_level(window: &Window) -> usize {
    if medium_window(window) { 2 } else { 1 }
}

/// Whether the device's one pointer is a finger (`(pointer: coarse)` with no fine pointer, the
/// TypeScript client's `touchOnly`): a phone's or a tablet's.
pub fn touch_only() -> bool {
    cfg!(any(target_os = "ios", target_os = "android"))
}
