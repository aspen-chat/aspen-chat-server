//! What scrolling past the end of a list does, decided once, for the system the app runs on, as
//! that system's own scroll views and browsers decide it (`message-list/scrolling.md`, Where the
//! browser scrolls).

use gpui_kit::Overscroll;

/// The system the app is built for.
#[derive(Clone, Copy, Debug, Eq, PartialEq, strum::VariantArray)]
pub enum System {
    MacOs,
    Ios,
    Android,
    Linux,
    FreeBsd,
    Windows,
    /// The web build, drawn into a canvas, whose browser does not scroll what it draws.
    Web,
}

impl System {
    pub const CURRENT: Self = if cfg!(target_family = "wasm") {
        Self::Web
    } else if cfg!(target_os = "macos") {
        Self::MacOs
    } else if cfg!(target_os = "ios") {
        Self::Ios
    } else if cfg!(target_os = "android") {
        Self::Android
    } else if cfg!(target_os = "windows") {
        Self::Windows
    } else if cfg!(target_os = "freebsd") {
        Self::FreeBsd
    } else {
        Self::Linux
    };
}

/// What a list scrolled past its end does on `system`: macOS's and iOS's scroll views stretch
/// like a rubber band, and browsers on Linux and Windows stop. Android's stretch, which scales
/// what is near the end, is not drawn: the list stops there.
pub const fn on(system: System) -> Overscroll {
    match system {
        System::MacOs | System::Ios => Overscroll::Elastic,
        System::Android | System::Linux | System::FreeBsd | System::Windows | System::Web => {
            Overscroll::Stops
        }
    }
}

/// What a list scrolled past its end does here.
pub const fn here() -> Overscroll {
    on(System::CURRENT)
}

#[cfg(test)]
mod tests {
    use super::{Overscroll, System, on};
    use strum::VariantArray as _;

    #[test]
    fn apple_systems_stretch_and_the_rest_stop() {
        for system in System::VARIANTS {
            let expected = match system {
                System::MacOs | System::Ios => Overscroll::Elastic,
                System::Android
                | System::Linux
                | System::FreeBsd
                | System::Windows
                | System::Web => Overscroll::Stops,
            };
            assert_eq!(on(*system), expected, "{system:?}");
        }
    }
}
