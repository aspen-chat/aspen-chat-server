//! The faces text falls back to on the desktop, read from the files the TypeScript client ships:
//! Fontsource's slices of Noto Sans and of the Noto faces `fallbackFonts.json` names, each read
//! only once text needs a character in its `unicode-range` (`gpui_kit::LazyFont`), and the
//! COLRv1 build of Noto Color Emoji `scripts/noto_emoji.py` makes. None of it is built into the
//! app: the files are found at run time ([`Roots::find`]), and a build that cannot find them
//! does not start, rather than draw with whatever faces the system has.
//!
//! Each family is registered under a name of Aspen's own (`Aspen Noto Sans Arabic Variable`), so
//! a system face of the same name is never taken for it.

use super::fontsource::{self, Slice};
use super::{FALLBACK_FONTS, Han};
use gpui_kit::{FontBytes, LazyFont, SharedString};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

/// The environment variable naming a directory laid out as [`Roots::find`] says, which is looked
/// in first.
pub const FONTS_VARIABLE: &str = "ASPEN_FONTS";

/// The family the emoji face is registered under, as the TypeScript client's `EMOJI_FAMILY`.
pub const EMOJI_FAMILY: &str = "Aspen Noto Color Emoji";

/// The same face at its own size rather than `emojiScale` times it, for what is sized for the
/// glyph as drawn at its font size (the emoji picker, a reaction's emoji), as the TypeScript
/// client's `EMOJI_UNSCALED_FAMILY`.
pub const EMOJI_UNSCALED_FAMILY: &str = "Aspen Noto Color Emoji Unscaled";

/// The package Noto Sans's slices are in, whose upright and italic faces are both read.
const NOTO_SANS: &str = "@fontsource-variable/noto-sans";

/// Where the faces are read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots {
    /// The directory holding Fontsource's packages, `@fontsource-variable/…` and `@fontsource/…`.
    pub fontsource: PathBuf,
    /// The directory holding the emoji face and its `manifest.json`.
    pub emoji: PathBuf,
}

impl Roots {
    /// One directory holding both: `@fontsource-variable/`, `@fontsource/`, and
    /// `noto-color-emoji/`, as a package lays them out beside the executable.
    fn packaged(directory: &Path) -> Self {
        Self {
            fontsource: directory.to_owned(),
            emoji: directory.join("noto-color-emoji"),
        }
    }

    /// The checkout's own: the web client's `node_modules`, which `pnpm install` fills, and its
    /// `fonts/noto-color-emoji`.
    fn checkout() -> Self {
        let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/app");
        Self {
            fontsource: app.join("node_modules"),
            emoji: app.join("fonts/noto-color-emoji"),
        }
    }

    /// Whether both directories hold what is read from them first.
    fn holds_faces(&self) -> bool {
        self.fontsource.join(NOTO_SANS).join("index.css").is_file()
            && self.emoji.join("manifest.json").is_file()
    }

    /// The first place that holds the faces: the directory `ASPEN_FONTS` names where it is set
    /// (and nowhere else, so a wrong setting is not passed over), else the directory a package
    /// lays them out in ([`packaged_directory`]), else the checkout the build was made from.
    /// Where none does, the error names every place looked in.
    pub fn find() -> Result<Self, String> {
        let executable = std::env::current_exe().ok();
        Self::find_from(
            std::env::var_os(FONTS_VARIABLE).as_deref().map(Path::new),
            executable.as_deref(),
            std::env::consts::OS,
        )
    }

    /// [`Roots::find`] with `ASPEN_FONTS` as `named`, the executable at `executable`, on `os`.
    fn find_from(
        named: Option<&Path>,
        executable: Option<&Path>,
        os: &str,
    ) -> Result<Self, String> {
        if let Some(directory) = named {
            let roots = Self::packaged(directory);
            return if roots.holds_faces() {
                Ok(roots)
            } else {
                Err(format!(
                    "{FONTS_VARIABLE} names {}, which does not hold Aspen's fonts",
                    directory.display()
                ))
            };
        }
        let mut candidates = Vec::new();
        if let Some(directory) =
            executable.and_then(|executable| packaged_directory(executable, os))
        {
            candidates.push(Self::packaged(&directory));
        }
        candidates.push(Self::checkout());
        candidates
            .iter()
            .find(|roots| roots.holds_faces())
            .cloned()
            .ok_or_else(|| {
                let looked: Vec<String> = candidates
                    .iter()
                    .map(|roots| {
                        format!(
                            "{} and {}",
                            roots.fontsource.display(),
                            roots.emoji.display()
                        )
                    })
                    .collect();
                format!(
                    "Aspen's fonts are not where it looked: {}. Set {FONTS_VARIABLE} to the \
                     directory holding them, or run `pnpm install` in client/",
                    looked.join("; ")
                )
            })
    }
}

/// The directory a package lays the faces out in for the executable at `executable` on `os` (as
/// Cargo names it), as [`Roots::find`] looks for them: in a macOS app bundle, whose executable is
/// `Contents/MacOS/<name>`, the bundle's resources, `Contents/Resources/fonts`, where code signing
/// seals them as resources (`desktop/macos/bundle.py`); elsewhere `fonts/` beside the executable
/// (`desktop/linux/package.py`). `None` where the executable has no directory.
pub fn packaged_directory(executable: &Path, os: &str) -> Option<PathBuf> {
    let directory = executable.parent()?;
    let bundle_contents = directory.parent().filter(|contents| {
        os == "macos"
            && directory.file_name() == Some("MacOS".as_ref())
            && contents.file_name() == Some("Contents".as_ref())
    });
    Some(match bundle_contents {
        Some(contents) => contents.join("Resources").join("fonts"),
        None => directory.join("fonts"),
    })
}

/// The families the bundle registers, by their registered names.
#[derive(Debug, Clone)]
pub struct Bundle {
    /// Noto Sans, the emoji face, and each script's face, in the order the TypeScript client's
    /// `--font-sans` tries them.
    pub before_han: Vec<String>,
    /// Each regional CJK face's family.
    pub han: BTreeMap<Han, String>,
}

/// A package's slices, each with its file.
struct Package {
    slices: Vec<(Slice, PathBuf)>,
}

impl Package {
    /// The slices of `package`'s `stylesheets`, those `shared` names left out.
    fn read(
        roots: &Roots,
        package: &str,
        stylesheets: &[&str],
        shared: &[String],
    ) -> Result<Self, String> {
        let directory = roots.fontsource.join(package);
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

    /// The family its slices are registered under: `Aspen` and the family Fontsource names.
    fn family(&self) -> String {
        format!("Aspen {}", self.slices[0].0.family)
    }
}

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

/// Reads a face ([`LazyFont::load`]).
type Load = Arc<dyn Fn() -> anyhow::Result<FontBytes> + Send + Sync>;

/// A face read from a WOFF2 file, decompressed, once text needs it.
fn woff2(path: PathBuf) -> Load {
    Arc::new(move || decompressed(&path))
}

/// [`woff2`] for a face too large to decompress as text first needs it, without holding up the
/// frame: it is decompressed on a thread of its own from now on, and one needing it sooner waits
/// for what is left. The families sharing the face share its bytes.
fn woff2_ahead(path: PathBuf) -> Load {
    let face = Arc::new(LazyLock::new(move || decompressed(&path)));
    let ahead = face.clone();
    // Where no thread can be had, the first text needing the face decompresses it.
    let _ = std::thread::Builder::new()
        .name("emoji face".into())
        .spawn(move || {
            LazyLock::force(&ahead);
        });
    Arc::new(move || match &**face {
        Ok(bytes) => Ok(bytes.clone()),
        Err(error) => Err(anyhow::anyhow!("{error:#}")),
    })
}

fn decompressed(path: &Path) -> anyhow::Result<FontBytes> {
    let bytes =
        std::fs::read(path).map_err(|error| anyhow::anyhow!("{}: {error}", path.display()))?;
    let face = wuff::decompress_woff2(&bytes)
        .map_err(|error| anyhow::anyhow!("{}: {error:?}", path.display()))?;
    Ok(Arc::new(face))
}

/// What `scripts/noto_emoji.py` writes beside the emoji faces.
#[derive(serde::Deserialize)]
struct EmojiManifest {
    colrv1: String,
}

/// Reads every package's stylesheets and checks every file is there, so a bundle missing a file
/// fails here rather than when text first needs it. Returns the families and their faces.
pub fn read(roots: &Roots) -> Result<(Bundle, Vec<LazyFont>), String> {
    let fonts = &*FALLBACK_FONTS;
    let mut lazy = Vec::new();
    let mut files = Vec::new();
    let mut register = |package: &Package, size_adjust: f32| {
        let family = SharedString::from(package.family());
        for (slice, file) in &package.slices {
            files.push(file.clone());
            lazy.push(LazyFont {
                family: family.clone(),
                italic: slice.italic,
                ranges: slice.ranges.clone(),
                size_adjust,
                load: woff2(file.clone()),
            });
        }
    };

    let noto_sans = Package::read(roots, NOTO_SANS, &["index.css", "wght-italic.css"], &[])?;
    register(&noto_sans, 1.);
    let mut before_han = vec![noto_sans.family(), EMOJI_FAMILY.to_owned()];

    let manifest_path = roots.emoji.join("manifest.json");
    let manifest: EmojiManifest = std::fs::read_to_string(&manifest_path)
        .map_err(|error| error.to_string())
        .and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()))
        .map_err(|error| format!("{}: {error}", manifest_path.display()))?;
    let emoji = roots.emoji.join(manifest.colrv1);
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
        let package = Package::read(roots, &package, &["index.css"], &fonts.shared_subsets)?;
        register(&package, 1.);
        before_han.push(package.family());
    }
    let mut han = BTreeMap::new();
    for region in &fonts.han {
        let package = Package::read(
            roots,
            &format!("@fontsource-variable/noto-sans-{}", region.id()),
            &["index.css"],
            &fonts.shared_subsets,
        )?;
        register(&package, 1.);
        han.insert(*region, package.family());
    }
    files.push(emoji.clone());

    let missing: Vec<String> = files
        .iter()
        .filter(|path| !path.is_file())
        .map(|path| path.display().to_string())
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
    // One face with no `unicode-range`, as the TypeScript client's: WebKit draws a sequence (a
    // family, a skin tone, a flag) apart when its characters come from different slices. So any
    // character Noto Sans lacks asks for it, a letter of another script among them, and its 5 MB
    // take tens of milliseconds to decompress.
    let emoji_face = LazyFont {
        family: EMOJI_FAMILY.into(),
        italic: false,
        ranges: vec![fontsource::EVERY_CODE_POINT],
        size_adjust: fonts.emoji_scale,
        load: woff2_ahead(emoji),
    };
    lazy.push(LazyFont {
        family: EMOJI_UNSCALED_FAMILY.into(),
        size_adjust: 1.,
        ..emoji_face.clone()
    });
    lazy.push(emoji_face);
    Ok((Bundle { before_han, han }, lazy))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_directory_without_the_fonts_is_refused_by_name() {
        let nowhere = Path::new(env!("CARGO_MANIFEST_DIR")).join("no-fonts-here");
        let error = Roots::find_from(Some(&nowhere), None, std::env::consts::OS).unwrap_err();
        assert!(error.contains(&nowhere.display().to_string()), "{error}");
    }

    #[test]
    fn the_checkout_is_found_where_the_executable_has_none() {
        let executable = Path::new(env!("CARGO_MANIFEST_DIR")).join("no-fonts-here/aspen");
        assert_eq!(
            Roots::find_from(None, Some(&executable), std::env::consts::OS),
            Ok(Roots::checkout()),
            "run `pnpm install` in client/"
        );
    }

    /// A macOS app's executable finds the faces in its bundle's resources, and the same path on
    /// another system, or an executable outside a bundle, beside itself.
    #[test]
    fn the_faces_are_packaged_in_a_macos_bundles_resources() {
        let bundled = Path::new("/Applications/Aspen GPUI.app/Contents/MacOS/aspen-desktop");
        assert_eq!(
            packaged_directory(bundled, "macos"),
            Some(PathBuf::from(
                "/Applications/Aspen GPUI.app/Contents/Resources/fonts"
            ))
        );
        assert_eq!(
            packaged_directory(bundled, "linux"),
            Some(PathBuf::from(
                "/Applications/Aspen GPUI.app/Contents/MacOS/fonts"
            ))
        );
        for (executable, os) in [
            ("/opt/aspen-gpui/aspen-gpui", "linux"),
            ("/Users/someone/target/debug/aspen-desktop", "macos"),
            ("/Users/someone/MacOS/aspen-desktop", "macos"),
        ] {
            let executable = Path::new(executable);
            assert_eq!(
                packaged_directory(executable, os),
                Some(executable.parent().unwrap().join("fonts")),
                "{} on {os}",
                executable.display()
            );
        }
    }

    /// A macOS bundle holding the faces is read from them, ahead of the checkout's.
    #[test]
    fn a_bundle_holding_the_faces_is_read_from_them() {
        let bundle = std::env::temp_dir().join(format!(
            "aspen-fonts-bundle-{}/Aspen GPUI.app/Contents",
            std::process::id()
        ));
        let fonts = bundle.join("Resources/fonts");
        let noto_sans = fonts.join(NOTO_SANS);
        std::fs::create_dir_all(&noto_sans).unwrap();
        std::fs::create_dir_all(fonts.join("noto-color-emoji")).unwrap();
        std::fs::write(noto_sans.join("index.css"), "").unwrap();
        std::fs::write(fonts.join("noto-color-emoji/manifest.json"), "{}").unwrap();
        let found = Roots::find_from(None, Some(&bundle.join("MacOS/aspen-desktop")), "macos");
        std::fs::remove_dir_all(bundle.parent().unwrap().parent().unwrap()).unwrap();
        assert_eq!(found, Ok(Roots::packaged(&fonts)));
    }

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
        let (bundle, faces) = read(&Roots::checkout()).expect("run `pnpm install` in client/");
        assert_eq!(
            bundle.before_han[..2],
            ["Aspen Noto Sans Variable", EMOJI_FAMILY]
        );
        let fonts = &*FALLBACK_FONTS;
        assert_eq!(
            bundle.before_han.len(),
            2 + fonts.variable.len() + fonts.r#static.len() + fonts.serif_variable.len()
        );
        assert_eq!(bundle.han.len(), fonts.han.len());
        for face in &faces {
            assert!(face.family.starts_with("Aspen "), "{}", face.family);
        }
        let arabic: Vec<&LazyFont> = faces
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
        let emoji: Vec<_> = faces
            .iter()
            .filter(|face| [EMOJI_FAMILY, EMOJI_UNSCALED_FAMILY].contains(&&*face.family))
            .map(|face| (face.load)().expect("the emoji face is read"))
            .collect();
        assert!(
            emoji.len() == 2 && Arc::ptr_eq(&emoji[0], &emoji[1]),
            "the two sizes of emoji share one face's bytes"
        );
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
