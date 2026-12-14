//! Aspen's text and code faces, bundled into every build (`build.rs`), and the theme set to them,
//! as the TypeScript client sets `--font-sans` and `--font-mono`.

use gpui_kit::App;
use gpui_kit::component::Theme;
use std::borrow::Cow;

/// The family of Aspen's text face.
pub const TEXT_FAMILY: &str = "Inclusive Sans";
/// The family of Aspen's code face, as the variable face names itself: for its default instance,
/// the lightest, though it draws every weight.
pub const CODE_FAMILY: &str = "Intel One Mono Light";

/// Every slice of both faces, upright and italic, as TrueType.
const FACES: &[&[u8]] = &include!(concat!(env!("OUT_DIR"), "/faces.rs"));

/// Adds the faces to the text system and sets the theme's families to them. Called before any
/// window opens: GPUI panics on the first line it lays out in a family it cannot find.
pub fn install(cx: &mut App) -> Result<(), String> {
    cx.text_system()
        .add_fonts(FACES.iter().map(|face| Cow::Borrowed(*face)).collect())
        .map_err(|error| format!("Aspen's fonts did not load: {error}"))?;
    Theme::update(cx, |theme| {
        theme.font_family = TEXT_FAMILY.into();
        theme.mono_font_family = CODE_FAMILY.into();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{PlatformTextSystem, font};
    use gpui_renderer_wgpu::CosmicTextSystem;

    /// Without the system's fonts, as on the web, where a missing family is a panic.
    #[test]
    fn both_families_resolve_from_the_bundled_faces_alone() {
        let text_system = CosmicTextSystem::new_without_system_fonts(TEXT_FAMILY);
        text_system
            .add_fonts(FACES.iter().map(|face| Cow::Borrowed(*face)).collect())
            .unwrap();
        let names = text_system.all_font_names();
        for family in [TEXT_FAMILY, CODE_FAMILY] {
            assert!(
                names.iter().any(|name| name == family),
                "{family} in {names:?}"
            );
            text_system.font_id(&font(family)).unwrap();
        }
    }
}
