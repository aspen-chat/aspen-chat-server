//! Aspen fork: a family the app adds (`add_fonts`) hides the system's faces of the same name, as
//! an `@font-face` rule hides a browser's, so text in it is drawn in the release the app ships.
//!
//! The system's fonts here are the directory of Inclusive Sans's upright and italic files, read
//! as the system's are, from their paths; the app adds the upright file's bytes alone.

use gpui::{Font, FontStyle, PlatformTextSystem, font};
use gpui_renderer_wgpu::CosmicTextSystem;
use std::borrow::Cow;
use std::path::Path;

const FAMILY: &str = "Inclusive Sans";
const FACE: &[u8] = include_bytes!("../../../fonts/inclusivesans/InclusiveSans[wght].ttf");

fn system_fonts() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fonts/inclusivesans")
}

#[test]
fn the_systems_faces_of_a_family_draw_until_the_app_adds_it() {
    let text_system = CosmicTextSystem::new_with_font_dirs(FAMILY, "en".into(), &[system_fonts()]);
    let id = text_system.font_id(&font(FAMILY)).unwrap();
    assert!(
        text_system.face_source(id).unwrap().path.is_some(),
        "the system's face draws a family the app has not added"
    );
}

#[test]
fn a_family_the_app_adds_hides_the_systems_faces_of_it() {
    let text_system = CosmicTextSystem::new_with_font_dirs(FAMILY, "en".into(), &[system_fonts()]);
    text_system.add_fonts(vec![Cow::Borrowed(FACE)]).unwrap();
    for style in [FontStyle::Normal, FontStyle::Italic] {
        let id = text_system
            .font_id(&Font {
                style,
                ..font(FAMILY)
            })
            .unwrap();
        let source = text_system.face_source(id).unwrap();
        assert_eq!(source.family, FAMILY);
        assert_eq!(
            source.path, None,
            "{style:?} is drawn from the system's file, not the face the app added"
        );
    }
}
