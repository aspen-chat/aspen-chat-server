//! The desktop window's title bar in the community rail's colour (`client/docs/architecture/
//! title-bar.md`): a strip across the top in the rail's surface, ruled off by a line in the
//! channel list's divider colour, the window's title centred in muted text beside the window's
//! buttons. The strip drags the window, and every overlay starts below it, so a dialog leaves it
//! undimmed as the system's own title bar is.
//!
//! On Windows and macOS the strip is always drawn: macOS keeps its traffic lights, and on Windows
//! the buttons answer the system's hit test as its own (Snap Layouts on maximise). On Linux the
//! reader may keep the title bar the desktop draws instead ([`TITLE_BAR_KEY`]), which takes
//! effect at once, the window asking the desktop for its decorations again. Where the desktop
//! draws none (GNOME, or a window manager that leaves decorating to the app), the strip is drawn
//! whatever the choice, since the window would otherwise have no title bar at all.

use crate::theme::ActiveTokens as _;
use aspen_client_core::net::Storage;
use gpui_kit::component::TitleBar;
use gpui_kit::*;

/// Where this install keeps whether Linux's window draws Aspen's title bar: `"system"` to keep
/// the desktop's, anything else (or nothing) for Aspen's.
pub const TITLE_BAR_KEY: &str = "aspen.titleBar";
const KEPT_SYSTEM: &str = "system";

/// The strip's height at the normal zoom; it grows with the zoom, as its title does.
const STRIP_HEIGHT: f32 = 32.;
/// The least the strip is drawn on screen, whatever the zoom, so its buttons stay large enough to
/// hit.
const MIN_HEIGHT: f32 = 28.;

/// Whether this platform lets the reader keep the system's title bar: Linux alone.
pub const CHOOSABLE: bool = cfg!(any(target_os = "linux", target_os = "freebsd"));

/// Whether the reader asked for Aspen's title bar, which is what an install that never chose has.
pub fn chosen(storage: &dyn Storage) -> bool {
    !CHOOSABLE || storage.get(TITLE_BAR_KEY).as_deref() != Some(KEPT_SYSTEM)
}

/// Keeps the reader's choice and asks the window for decorations to match.
pub fn choose(drawn: bool, storage: &dyn Storage, window: &Window) {
    if drawn {
        storage.remove(TITLE_BAR_KEY);
    } else {
        storage.set(TITLE_BAR_KEY, KEPT_SYSTEM);
    }
    window.request_decorations(decorations(drawn));
}

fn decorations(drawn: bool) -> WindowDecorations {
    if drawn {
        WindowDecorations::Client
    } else {
        WindowDecorations::Server
    }
}

/// Whether this platform's windows have title bars at all: not a phone's, nor a web page's.
const TITLED: bool = cfg!(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "macos",
    target_os = "windows"
));

/// The options a desktop window opens with, for the title bar its install chose: the system's
/// title bar hidden and the app owning the drag, and on Linux the decorations asked for. A
/// window without a title bar opens with the defaults.
pub fn window_options(storage: &dyn Storage) -> WindowOptions {
    if !TITLED {
        return WindowOptions::default();
    }
    WindowOptions {
        window_decorations: Some(decorations(chosen(storage))),
        ..TitleBar::window_options()
    }
}

/// Whether `window` shows Aspen's strip: always on Windows and macOS, and on Linux wherever the
/// app decorates the window, which is wherever the desktop does not.
pub fn shown(window: &Window) -> bool {
    if cfg!(any(target_os = "windows", target_os = "macos")) {
        return true;
    }
    CHOOSABLE && matches!(window.window_decorations(), Decorations::Client { .. })
}

/// The strip's height at `zoom`, in the window's units (which the zoom scales): 32 px at the
/// normal zoom, never under 28 px on screen.
pub fn height(zoom: f32) -> Pixels {
    px(STRIP_HEIGHT.max(MIN_HEIGHT / zoom))
}

/// The strip, holding `title`, where [`shown`] says it is drawn. It is hidden from assistive
/// technology, window buttons and all, as the TypeScript client's strip is: the window's title,
/// which a screen reader reads, already says what it shows, and the window manager offers what
/// its buttons do (the window menu, and its keys).
pub fn strip(title: &str, zoom: f32, window: &Window, cx: &App) -> Option<AnyElement> {
    if !shown(window) {
        return None;
    }
    let tokens = cx.tokens();
    let bar = TitleBar::new()
        // Its X asks as the system's close does, so it may hide the window in the tray.
        .on_close_window(|_, window, cx| {
            if crate::background::close_requested(window, cx) {
                window.remove_window();
            }
        })
        .h(height(zoom))
        .bg(tokens.surface_rail)
        .border_color(tokens.line)
        .text_color(tokens.ink)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .px_2()
                .text_sm()
                .text_color(tokens.ink_muted)
                .truncate()
                .child(title.to_owned()),
        );
    Some(
        div()
            .id(STRIP_ID)
            .test_support()
            .aria_hidden(true)
            .flex_shrink_0()
            .child(bar)
            .into_any_element(),
    )
}

/// The strip's element id, by which a driver finds it.
pub const STRIP_ID: &str = "title-strip";

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_client_core::net::MemoryStorage;

    #[::core::prelude::v1::test]
    fn the_strip_grows_with_the_zoom_but_never_below_its_floor() {
        let on_screen = |zoom: f32| f32::from(height(zoom)) * zoom;
        assert_eq!(height(1.), px(32.));
        assert_eq!(on_screen(2.), 64.);
        assert_eq!(on_screen(0.9), 32. * 0.9);
        // At these sizes 32 units would be under 28 pixels on screen.
        assert!((on_screen(0.8) - 28.).abs() < 0.001);
        assert!((on_screen(0.5) - 28.).abs() < 0.001);
    }

    #[::core::prelude::v1::test]
    fn an_install_that_never_chose_draws_aspen_s_title_bar() {
        let storage = MemoryStorage::default();
        assert!(chosen(&storage));
        storage.set(TITLE_BAR_KEY, KEPT_SYSTEM);
        assert_eq!(chosen(&storage), !CHOOSABLE);
        storage.set(TITLE_BAR_KEY, "something else");
        assert!(chosen(&storage));
    }
}
