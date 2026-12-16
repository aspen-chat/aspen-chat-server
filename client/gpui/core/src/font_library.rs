//! What the user's font library holds and how it is listed, as the TypeScript client's
//! `theme/fontLibrary.ts` keeps it: each file a face, grouped with the others of its family by
//! the name it gives itself (`font_file`), a face of a family, weight, and style already kept
//! replaced by the newer, and what each face says of itself kept apart from its file, so listing
//! the library reads no font data. Where the files are kept is the app's.

use crate::font_file::{FontInfo, FontStyle};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The roles a font is chosen for, as the TypeScript client's `FONT_ROLES`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontRole {
    Text,
    Code,
}

impl FontRole {
    pub const ALL: [FontRole; 2] = [FontRole::Text, FontRole::Code];

    /// Where the install remembers the family chosen for the role, under the TypeScript client's
    /// keys (`aspen.font.text`, `aspen.font.code`).
    pub fn storage_key(self) -> &'static str {
        match self {
            FontRole::Text => "aspen.font.text",
            FontRole::Code => "aspen.font.code",
        }
    }
}

/// A face the library keeps: what it says of itself, under an id its file is kept by.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredFace {
    /// Names the face's file, unique within the library.
    pub id: String,
    /// The name of the file it was added from, as the person chose it.
    pub file_name: String,
    #[serde(flatten)]
    pub info: FontInfo,
}

/// A family of the library and its faces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontFamily {
    pub name: String,
    /// Lightest first, and of each weight upright before slanted.
    pub faces: Vec<StoredFace>,
}

/// Whether two faces are the same face of their family, so that the newer replaces the older.
pub fn same_face(a: &FontInfo, b: &FontInfo) -> bool {
    a.family == b.family && a.style == b.style && a.weight == b.weight
}

/// The families `faces` make, by name, each face lightest first and upright before slanted.
/// Names are ordered by their code units.
pub fn families(faces: &[StoredFace]) -> Vec<FontFamily> {
    let mut grouped: BTreeMap<&str, Vec<StoredFace>> = BTreeMap::new();
    for face in faces {
        grouped
            .entry(face.info.family.as_str())
            .or_default()
            .push(face.clone());
    }
    grouped
        .into_iter()
        .map(|(name, mut faces)| {
            faces.sort_by_key(|face| {
                (
                    face.info.weight.lightest(),
                    face.info.style != FontStyle::Normal,
                )
            });
            FontFamily {
                name: name.to_owned(),
                faces,
            }
        })
        .collect()
}

/// What adding `adding` to a library holding `kept` leaves it holding, and the ids of the faces
/// it no longer holds: each face added replaces any face of the same family, weight, and style,
/// one added earlier among `adding` included, as the TypeScript client's `addFontFiles` does.
pub fn add(kept: &[StoredFace], adding: Vec<StoredFace>) -> (Vec<StoredFace>, Vec<String>) {
    let mut holding = kept.to_vec();
    let mut gone = Vec::new();
    for face in adding {
        holding.retain(|old| {
            let replaced = same_face(&old.info, &face.info);
            if replaced {
                gone.push(old.id.clone());
            }
            !replaced
        });
        holding.push(face);
    }
    (holding, gone)
}

/// The family name a family of the user's is registered with the text system under, the `n`th
/// registered, as the TypeScript client's `AspenFont<n>`: a name no system face has, so a system
/// font of the family's own name is never drawn in its place.
pub fn alias(n: u32) -> String {
    format!("AspenFont{n}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font_file::FontWeight;

    fn face(id: &str, family: &str, weight: FontWeight, style: FontStyle) -> StoredFace {
        StoredFace {
            id: id.to_owned(),
            file_name: format!("{id}.ttf"),
            info: FontInfo {
                family: family.to_owned(),
                weight,
                style,
            },
        }
    }

    #[test]
    fn faces_group_by_family_lightest_first_and_upright_before_slanted() {
        let faces = [
            face("b", "Zeta", FontWeight::One(700), FontStyle::Normal),
            face("ri", "Zeta", FontWeight::One(400), FontStyle::Italic),
            face("r", "Zeta", FontWeight::One(400), FontStyle::Normal),
            face("v", "Alpha", FontWeight::Range(100, 900), FontStyle::Normal),
            face("lower", "alpha", FontWeight::One(400), FontStyle::Normal),
        ];
        let listed = families(&faces);
        let names: Vec<_> = listed.iter().map(|family| family.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "Zeta", "alpha"]);
        let zeta: Vec<_> = listed[1]
            .faces
            .iter()
            .map(|face| face.id.as_str())
            .collect();
        assert_eq!(zeta, ["r", "ri", "b"]);
    }

    /// The same family, weight, and style replaces; another weight, style, or family does not,
    /// and a variable face's range is its weight.
    #[test]
    fn a_face_of_the_same_family_weight_and_style_replaces_the_old() {
        let kept = [
            face("old", "Flex", FontWeight::One(400), FontStyle::Normal),
            face("italic", "Flex", FontWeight::One(400), FontStyle::Italic),
            face(
                "variable",
                "Flex",
                FontWeight::Range(100, 900),
                FontStyle::Normal,
            ),
            face("other", "Other", FontWeight::One(400), FontStyle::Normal),
        ];
        let adding = vec![
            face("first", "Flex", FontWeight::One(400), FontStyle::Normal),
            face("second", "Flex", FontWeight::One(400), FontStyle::Normal),
            face("bold", "Flex", FontWeight::One(700), FontStyle::Normal),
        ];
        let (holding, gone) = add(&kept, adding);
        let ids: Vec<_> = holding.iter().map(|face| face.id.as_str()).collect();
        assert_eq!(ids, ["italic", "variable", "other", "second", "bold"]);
        assert_eq!(gone, ["old", "first"]);
    }

    #[test]
    fn faces_are_kept_in_the_typescript_clients_shape() {
        let stored = face(
            "id",
            "Flex",
            FontWeight::Range(200, 800),
            FontStyle::Oblique,
        );
        let written = serde_json::to_value(&stored).unwrap();
        assert_eq!(
            written,
            serde_json::json!({
                "id": "id",
                "fileName": "id.ttf",
                "family": "Flex",
                "weight": [200, 800],
                "style": "oblique",
            })
        );
        assert_eq!(
            serde_json::from_value::<StoredFace>(written).unwrap(),
            stored
        );
    }
}
