//! What scrolling past the end of a list does, decided once, for the system the app runs on, as
//! that system's own scroll views and browsers decide it (`message-list/scrolling.md`, Where the
//! browser scrolls). The web build draws its lists into a canvas, which the browser does not
//! scroll, so it does itself what browsers on that system do.

use gpui_kit::{App, OperatingSystem, Overscroll};

/// What a list scrolled past its end does on `system`: macOS's and iOS's scroll views and browsers
/// stretch like a rubber band, and those of Linux and Windows stop. Android's stretch, which
/// scales what is near the end, is not drawn: the list stops there.
pub const fn on(system: OperatingSystem) -> Overscroll {
    match system {
        OperatingSystem::Mac | OperatingSystem::Ios => Overscroll::Elastic,
        OperatingSystem::Android
        | OperatingSystem::Linux
        | OperatingSystem::FreeBsd
        | OperatingSystem::Windows
        | OperatingSystem::Unknown => Overscroll::Stops,
    }
}

/// What a list scrolled past its end does here: in a browser, on the system the browser says it
/// runs on.
pub fn here(cx: &App) -> Overscroll {
    on(cx.platform_info().os)
}

#[cfg(test)]
mod tests {
    use super::{OperatingSystem, Overscroll, on};

    #[test]
    fn apple_systems_stretch_and_the_rest_stop() {
        for system in [OperatingSystem::Mac, OperatingSystem::Ios] {
            assert_eq!(on(system), Overscroll::Elastic, "{system:?}");
        }
        for system in [
            OperatingSystem::Android,
            OperatingSystem::Linux,
            OperatingSystem::FreeBsd,
            OperatingSystem::Windows,
            OperatingSystem::Unknown,
        ] {
            assert_eq!(on(system), Overscroll::Stops, "{system:?}");
        }
    }
}
