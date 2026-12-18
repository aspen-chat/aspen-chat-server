//! What the TypeScript client ships to draw what Aspen's own faces lack: Fontsource's slices of Noto
//! Sans and of the Noto faces `fallbackFonts.json` names, and the COLRv1 build of Noto Color Emoji
//! `scripts/noto_emoji.py` makes, listed from Fontsource's stylesheets. It names nothing of GPUI's,
//! since `build.rs` compiles it too, to list the faces into the web build, whose page has no
//! stylesheets to read.

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
use super::fontsource::{self, Slice};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ops::RangeInclusive;
#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
use std::path::Path;
use std::path::PathBuf;

/// The family the emoji face is registered under, as the TypeScript client's `EMOJI_FAMILY`.
pub const EMOJI_FAMILY: &str = "Aspen Noto Color Emoji";

/// The same face at its own size rather than `emojiScale` times it, for what is sized for the
/// glyph as drawn at its font size (the emoji picker, a reaction's emoji), as the TypeScript
/// client's `EMOJI_UNSCALED_FAMILY`.
pub const EMOJI_UNSCALED_FAMILY: &str = "Aspen Noto Color Emoji Unscaled";

/// What a Fontsource family's registered name has before Fontsource's own name for it, so that a
/// system's face of that name is never taken for it.
pub const REGISTERED: &str = "Aspen ";

/// The package Noto Sans's slices are in, whose upright and italic faces are both read.
pub const NOTO_SANS: &str = "@fontsource-variable/noto-sans";

/// A regional CJK face, by its Fontsource id, as `client/packages/app/fallbackFonts.json` names
/// them.
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Han {
    Sc,
    Tc,
    Hk,
    Jp,
    Kr,
}

impl Han {
    /// Its Fontsource id, after `noto-sans-`.
    pub fn id(self) -> &'static str {
        match self {
            Han::Sc => "sc",
            Han::Tc => "tc",
            Han::Hk => "hk",
            Han::Jp => "jp",
            Han::Kr => "kr",
        }
    }
}

/// The faces the TypeScript client falls back to, read from the file its stylesheets are written
/// from (`fallbackFonts.ts`), so both clients choose alike: see the file's own comment.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(
    dead_code,
    reason = "the build script reads no scale or language, and the phones no faces"
)]
pub struct FallbackFonts {
    pub variable: Vec<String>,
    pub r#static: Vec<String>,
    pub serif_variable: Vec<String>,
    pub han: Vec<Han>,
    pub han_languages: std::collections::BTreeMap<Han, Vec<String>>,
    pub shared_subsets: Vec<String>,
    pub emoji_scale: f32,
}

pub static FALLBACK_FONTS: std::sync::LazyLock<FallbackFonts> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../packages/app/fallbackFonts.json"))
        .expect("fallbackFonts.json names the faces")
});

/// One face a family is made of, cut to the characters of its ranges.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Face {
    /// The name its family is registered under.
    pub family: String,
    pub italic: bool,
    /// The lightest and heaviest weight it draws. The app reads them from the file itself.
    #[serde(skip)]
    pub weights: [u16; 2],
    pub ranges: Vec<RangeInclusive<u32>>,
    /// How many times the text's size it is drawn at.
    pub size_adjust: f32,
    /// The WOFF2 file it is read from.
    pub file: PathBuf,
}

/// The families the bundle registers, by their registered names.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Families {
    /// Noto Sans, the emoji face, and each script's face, in the order the TypeScript client's
    /// `--font-sans` tries them.
    pub before_han: Vec<String>,
    /// Each regional CJK face's family.
    pub han: BTreeMap<Han, String>,
}

/// Every family and its faces.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Shipped {
    pub families: Families,
    pub faces: Vec<Face>,
}

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
/// A package's slices, each with its file.
struct Package {
    slices: Vec<(Slice, PathBuf)>,
}

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
impl Package {
    /// The slices of `package`'s `stylesheets`, those `shared` names left out.
    fn read(
        fontsource: &Path,
        package: &str,
        stylesheets: &[&str],
        shared: &[String],
    ) -> Result<Self, String> {
        let directory = fontsource.join(package);
        let id = package.rsplit('/').next().unwrap_or(package);
        let mut slices = Vec::new();
        for stylesheet in stylesheets {
            let path = directory.join(stylesheet);
            let css = std::fs::read_to_string(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            for slice in
                fontsource::slices(&css).map_err(|error| format!("{}: {error}", path.display()))?
            {
                let file = directory.join(&slice.url);
                if shared
                    .iter()
                    .any(|subset| Some(subset.as_str()) == subset_of(id, &file))
                {
                    continue;
                }
                slices.push((slice, file));
            }
        }
        if slices.is_empty() {
            return Err(format!("{package} has no slices of its own"));
        }
        Ok(Self { slices })
    }

    /// The family its slices are registered under.
    fn family(&self) -> String {
        format!("{REGISTERED}{}", self.slices[0].0.family)
    }
}

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
/// The subset a Fontsource file of package `id` holds, as `fallbackFonts.ts` reads it from the
/// slice's name: `noto-sans-arabic-arabic-wght-normal` holds `arabic`, and
/// `noto-sans-jp-12-wght-normal` and `noto-sans-mongolian-100-400-normal` numbered slices.
fn subset_of<'a>(id: &str, file: &'a Path) -> Option<&'a str> {
    let stem = file
        .file_stem()?
        .to_str()?
        .strip_prefix(id)?
        .strip_prefix('-')?;
    let mut parts = stem.rsplitn(3, '-');
    let (_style, _weight, subset) = (parts.next()?, parts.next()?, parts.next()?);
    Some(subset)
}

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
/// What `scripts/noto_emoji.py` writes beside the emoji faces.
#[derive(Deserialize)]
pub struct EmojiManifest {
    pub colrv1: String,
    /// The same glyphs as pictures, for the browsers that draw no COLRv1.
    #[allow(dead_code, reason = "only the stylesheet `build.rs` writes names it")]
    pub sbix: String,
    #[allow(dead_code, reason = "only the stylesheet `build.rs` writes has them")]
    pub metrics: EmojiMetrics,
}

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
/// Both emoji faces' vertical metrics, as fractions of the em.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code, reason = "only the stylesheet `build.rs` writes has them")]
pub struct EmojiMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
}

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
impl EmojiManifest {
    /// The manifest in `emoji`, the directory of the faces.
    pub fn read(emoji: &Path) -> Result<Self, String> {
        let path = emoji.join("manifest.json");
        std::fs::read_to_string(&path)
            .map_err(|error| error.to_string())
            .and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()))
            .map_err(|error| format!("{}: {error}", path.display()))
    }
}

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
/// Reads every package's stylesheets and checks every file is there, so a bundle missing a file
/// fails here rather than when text first needs it. `fontsource` holds Fontsource's packages, and
/// `emoji` the emoji face and its `manifest.json`.
pub fn read(fontsource: &Path, emoji: &Path) -> Result<Shipped, String> {
    let fonts = &*FALLBACK_FONTS;
    let mut faces = Vec::new();
    let mut register = |package: &Package| {
        let family = package.family();
        for (slice, file) in &package.slices {
            faces.push(Face {
                family: family.clone(),
                italic: slice.italic,
                weights: slice.weights,
                ranges: slice.ranges.clone(),
                size_adjust: 1.,
                file: file.clone(),
            });
        }
    };

    let noto_sans = Package::read(
        fontsource,
        NOTO_SANS,
        &["index.css", "wght-italic.css"],
        &[],
    )?;
    register(&noto_sans);
    let mut before_han = vec![noto_sans.family(), EMOJI_FAMILY.to_owned()];

    let emoji_file = emoji.join(EmojiManifest::read(emoji)?.colrv1);
    // One face with no `unicode-range`, as the TypeScript client's: WebKit draws a sequence (a
    // family, a skin tone, a flag) apart when its characters come from different slices.
    let emoji_face = Face {
        family: EMOJI_FAMILY.to_owned(),
        italic: false,
        weights: [400, 400],
        ranges: vec![fontsource::EVERY_CODE_POINT],
        size_adjust: fonts.emoji_scale,
        file: emoji_file,
    };

    let scripts = fonts
        .variable
        .iter()
        .map(|id| format!("@fontsource-variable/noto-sans-{id}"))
        .chain(
            fonts
                .r#static
                .iter()
                .map(|id| format!("@fontsource/noto-sans-{id}")),
        )
        .chain(
            fonts
                .serif_variable
                .iter()
                .map(|id| format!("@fontsource-variable/noto-serif-{id}")),
        );
    for package in scripts {
        let package = Package::read(fontsource, &package, &["index.css"], &fonts.shared_subsets)?;
        register(&package);
        before_han.push(package.family());
    }
    let mut han = BTreeMap::new();
    for region in &fonts.han {
        let package = Package::read(
            fontsource,
            &format!("@fontsource-variable/noto-sans-{}", region.id()),
            &["index.css"],
            &fonts.shared_subsets,
        )?;
        register(&package);
        han.insert(*region, package.family());
    }
    faces.push(Face {
        family: EMOJI_UNSCALED_FAMILY.to_owned(),
        size_adjust: 1.,
        ..emoji_face.clone()
    });
    faces.push(emoji_face);

    let missing: Vec<String> = faces
        .iter()
        .filter(|face| !face.file.is_file())
        .map(|face| face.file.display().to_string())
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "{} of Aspen's font files are missing, among them {}",
            missing.len(),
            missing
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Ok(Shipped {
        families: Families { before_han, han },
        faces,
    })
}

#[cfg(all(
    test,
    not(any(target_family = "wasm", target_os = "android", target_os = "ios"))
))]
mod tests {
    use super::*;

    #[test]
    fn subsets_are_read_from_the_slice_names() {
        let subset = |id: &str, file: &str| subset_of(id, Path::new(file)).map(str::to_owned);
        assert_eq!(
            subset(
                "noto-sans-arabic",
                "files/noto-sans-arabic-arabic-wght-normal.woff2"
            ),
            Some("arabic".into())
        );
        assert_eq!(
            subset(
                "noto-sans-arabic",
                "files/noto-sans-arabic-latin-ext-wght-normal.woff2"
            ),
            Some("latin-ext".into())
        );
        assert_eq!(
            subset("noto-sans-jp", "files/noto-sans-jp-12-wght-normal.woff2"),
            Some("12".into())
        );
        assert_eq!(
            subset(
                "noto-sans-mongolian",
                "files/noto-sans-mongolian-100-400-normal.woff2"
            ),
            Some("100".into())
        );
        assert_eq!(
            subset(
                "noto-sans-thai",
                "files/noto-sans-lao-lao-wght-normal.woff2"
            ),
            None
        );
    }

    /// Every face the TypeScript client falls back to is read, under Aspen's own names, with none
    /// of the slices `sharedSubsets` leaves out.
    #[test]
    fn every_face_is_registered_under_aspens_names() {
        let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/app");
        let Shipped { families, faces } = read(
            &app.join("node_modules"),
            &app.join("fonts/noto-color-emoji"),
        )
        .expect("run `pnpm install` in client/");
        assert_eq!(
            families.before_han[..2],
            ["Aspen Noto Sans Variable", EMOJI_FAMILY]
        );
        let fonts = &*FALLBACK_FONTS;
        assert_eq!(
            families.before_han.len(),
            2 + fonts.variable.len() + fonts.r#static.len() + fonts.serif_variable.len()
        );
        assert_eq!(families.han.len(), fonts.han.len());
        for face in &faces {
            assert!(face.family.starts_with("Aspen "), "{}", face.family);
        }
        let arabic: Vec<&Face> = faces
            .iter()
            .filter(|face| face.family == "Aspen Noto Sans Arabic Variable")
            .collect();
        assert!(!arabic.is_empty());
        for face in arabic {
            // Arabic's own slice, and nothing Inclusive Sans or Noto Sans draws before it.
            assert!(
                !face
                    .ranges
                    .iter()
                    .any(|range| range.contains(&u32::from('A')))
            );
        }
        let noto_sans_italic = faces
            .iter()
            .filter(|face| face.family == "Aspen Noto Sans Variable" && face.italic)
            .count();
        assert!(
            noto_sans_italic > 0,
            "Noto Sans's italic slices are read too"
        );
    }
}
