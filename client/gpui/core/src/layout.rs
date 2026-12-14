//! Layout choices made by the window's size, as the TypeScript client makes them by its `md`
//! breakpoint (`MEDIUM_SCREEN` in `src/features/layout/useMediaQuery.ts`, and the `md` variant in
//! `src/styles.css`, which agree).

/// The narrowest window, in rems, that is medium: one where a list and a conversation share the
/// screen, and the signed-out screens show icons at full size.
pub const MEDIUM_MIN_WIDTH_REM: f32 = 48.;
/// The shortest window, in rems, that is medium under a coarse pointer (a finger). A phone held
/// sideways is wide but short, and stays a phone; under a fine pointer height does not count.
pub const MEDIUM_MIN_HEIGHT_REM: f32 = 30.;

/// Whether a window `width` by `height` rems, under a fine pointer (a mouse) or a coarse one, is
/// medium or larger.
pub fn medium_screen(width: f32, height: f32, fine_pointer: bool) -> bool {
    width >= MEDIUM_MIN_WIDTH_REM && (height >= MEDIUM_MIN_HEIGHT_REM || fine_pointer)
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
    fn a_short_window_is_medium_only_under_a_fine_pointer() {
        assert!(medium_screen(48., 30., false));
        assert!(!medium_screen(47.9, 60., true));
        assert!(!medium_screen(60., 29.9, false));
        assert!(medium_screen(60., 20., true));
    }
}
