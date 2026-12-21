//! Layout choices made by the window's size, as the TypeScript client makes them by its `md`
//! breakpoint (`MEDIUM_SCREEN` in `src/features/layout/useMediaQuery.ts`, and the `md` variant in
//! `src/styles.css`, which agree), and by its large one (`LARGE_SCREEN`), from which the member
//! list is a pane beside the channel rather than a drawer over it.

/// The narrowest window, in rems, that is medium: one where a list and a conversation share the
/// screen, and the signed-out screens show icons at full size.
pub const MEDIUM_MIN_WIDTH_REM: f32 = 48.;
/// The shortest window, in rems, that is medium under a coarse pointer (a finger). A phone held
/// sideways is wide but short, and stays a phone; under a fine pointer height does not count.
pub const MEDIUM_MIN_HEIGHT_REM: f32 = 30.;

/// The narrowest window, in rems, that is large, under the same height rule as medium.
pub const LARGE_MIN_WIDTH_REM: f32 = 64.;

/// Whether a window `width` by `height` rems, under a fine pointer (a mouse) or a coarse one, is
/// medium or larger.
pub fn medium_screen(width: f32, height: f32, fine_pointer: bool) -> bool {
    width >= MEDIUM_MIN_WIDTH_REM && (height >= MEDIUM_MIN_HEIGHT_REM || fine_pointer)
}

/// Whether a window `width` rems wide is as wide as a medium one, however short it is
/// (`MEDIUM_WIDTH`): a phone held upright is narrower, and held sideways is not.
pub fn medium_width(width: f32) -> bool {
    width >= MEDIUM_MIN_WIDTH_REM
}

/// Whether a window `width` by `height` rems, under a fine pointer or a coarse one, is large.
pub fn large_screen(width: f32, height: f32, fine_pointer: bool) -> bool {
    width >= LARGE_MIN_WIDTH_REM && (height >= MEDIUM_MIN_HEIGHT_REM || fine_pointer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_breakpoint_is_the_typescript_clients() {
        let source = include_str!("../../../packages/app/src/features/layout/useMediaQuery.ts");
        let declaration = format!(
            "export const MEDIUM_SCREEN = \"(min-width: {MEDIUM_MIN_WIDTH_REM}rem) and \
             ((min-height: {MEDIUM_MIN_HEIGHT_REM}rem) or (pointer: fine))\";"
        );
        assert!(
            source.lines().any(|line| line == declaration),
            "useMediaQuery.ts no longer declares {declaration}"
        );
    }

    #[test]
    fn the_medium_width_is_the_typescript_clients() {
        let source = include_str!("../../../packages/app/src/features/layout/useMediaQuery.ts");
        let declaration =
            format!("export const MEDIUM_WIDTH = \"(min-width: {MEDIUM_MIN_WIDTH_REM}rem)\";");
        assert!(
            source.lines().any(|line| line == declaration),
            "useMediaQuery.ts no longer declares {declaration}"
        );
        assert!(medium_width(48.) && !medium_width(47.9));
    }

    #[test]
    fn the_large_breakpoint_is_the_typescript_clients() {
        let source = include_str!("../../../packages/app/src/features/layout/useMediaQuery.ts");
        let declaration = format!(
            "export const LARGE_SCREEN = \"(min-width: {LARGE_MIN_WIDTH_REM}rem) and \
             ((min-height: {MEDIUM_MIN_HEIGHT_REM}rem) or (pointer: fine))\";"
        );
        assert!(
            source.lines().any(|line| line == declaration),
            "useMediaQuery.ts no longer declares {declaration}"
        );
    }

    #[test]
    fn a_large_window_is_wider_than_a_medium_one() {
        assert!(large_screen(64., 30., false));
        assert!(!large_screen(63.9, 60., true));
        assert!(!large_screen(80., 29.9, false));
        assert!(large_screen(80., 20., true));
    }

    #[test]
    fn a_short_window_is_medium_only_under_a_fine_pointer() {
        assert!(medium_screen(48., 30., false));
        assert!(!medium_screen(47.9, 60., true));
        assert!(!medium_screen(60., 29.9, false));
        assert!(medium_screen(60., 20., true));
    }
}
