//! Where the window stands against the TypeScript client's one layout breakpoint
//! (`core::layout::medium_screen`).

use aspen_client_core::layout::medium_screen;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{App, Div, IntoElement, Length, ParentElement as _, Styled as _, Window, div};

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

/// A list, `width` wide, and beside it what was picked in it; on one pane the list is above, each
/// the whole width (`flex flex-col gap-4 md:flex-row`).
pub fn list_and_pick(
    list: impl IntoElement,
    width: Length,
    pick: Option<impl IntoElement>,
    window: &Window,
    cx: &App,
) -> Div {
    let beside = medium_window(window);
    div()
        .flex()
        .w_full()
        .gap_4()
        .map(|panes| match beside {
            true => panes.flex_row_dir(cx).items_start(),
            false => panes.flex_col(),
        })
        .child(
            div()
                .flex_none()
                .map(|pane| match beside {
                    true => pane.w(width),
                    false => pane.w_full(),
                })
                .child(list),
        )
        .children(pick.map(|pick| {
            div()
                .min_w_0()
                .map(|pane| match beside {
                    true => pane.flex_1(),
                    false => pane.w_full(),
                })
                .child(pick)
        }))
}

/// Whether the device's one pointer is a finger (`(pointer: coarse)` with no fine pointer, the
/// TypeScript client's `touchOnly`): a phone's or a tablet's, whatever the window's size. A
/// browser says it of the device it runs on.
#[cfg(not(target_family = "wasm"))]
pub fn touch_only() -> bool {
    #[cfg(test)]
    if testing::TOUCH_ONLY.get() {
        return true;
    }
    cfg!(any(target_os = "ios", target_os = "android"))
}

#[cfg(test)]
pub mod testing {
    use std::cell::Cell;

    thread_local! {
        pub(super) static TOUCH_ONLY: Cell<bool> = const { Cell::new(false) };
    }

    /// Has this thread's test run as on a device whose one pointer is a finger, until dropped.
    pub struct TouchOnly(());

    impl TouchOnly {
        pub fn new() -> TouchOnly {
            TOUCH_ONLY.set(true);
            TouchOnly(())
        }
    }

    impl Drop for TouchOnly {
        fn drop(&mut self) {
            TOUCH_ONLY.set(false);
        }
    }
}

#[cfg(target_family = "wasm")]
pub use browser::{follow_pointer, touch_only};

#[cfg(target_family = "wasm")]
mod browser {
    use crate::web_page::MediaQuery;
    use futures::StreamExt as _;
    use gpui_kit::{App, Task};

    const TOUCH_ONLY: &str = "(hover: none) and (pointer: coarse)";

    thread_local! {
        static QUERY: Option<MediaQuery> = MediaQuery::new(TOUCH_ONLY);
    }

    pub fn touch_only() -> bool {
        QUERY.with(|query| query.as_ref().is_some_and(MediaQuery::matches))
    }

    /// Draws every window again when the answer changes, as when a tablet is given a keyboard
    /// with a touchpad, for as long as the task is held.
    pub fn follow_pointer(cx: &App) -> Task<()> {
        let changes = QUERY.with(|query| query.as_ref().map(MediaQuery::changes));
        cx.spawn(async move |cx| {
            let Some(mut changes) = changes else {
                return;
            };
            while changes.next().await.is_some() {
                cx.update(|cx| cx.refresh_windows());
            }
        })
    }
}
