//! The faces text falls back to on the desktop, read from the files the TypeScript client ships
//! (`shipped`), each only once text needs a character in its `unicode-range`
//! (`gpui_kit::LazyFont`). None of them is built into the app: the files are found at run time ([`Roots::find`]), and a build that cannot find them
//! does not start, rather than draw with whatever faces the system has.
//!
//! Each family is registered under a name of Aspen's own (`Aspen Noto Sans Arabic Variable`), so
//! a system face of the same name is never taken for it.

use super::shipped::{self, EMOJI_FAMILY, EMOJI_UNSCALED_FAMILY, Families, NOTO_SANS};
use gpui_kit::{FontBytes, LazyFont, LazyFontLoad};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::task::Poll;

/// The environment variable naming a directory laid out as [`Roots::find`] says, which is looked
/// in first.
pub const FONTS_VARIABLE: &str = "ASPEN_FONTS";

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

/// A face read from a WOFF2 file, decompressed, once text needs it.
fn woff2(path: PathBuf) -> LazyFontLoad {
    Arc::new(move || Poll::Ready(decompressed(&path)))
}

/// [`woff2`] for a face too large to decompress as text first needs it, without holding up the
/// frame: it is decompressed on a thread of its own from now on, and one needing it sooner waits
/// for what is left. The families sharing the load share the face's bytes.
fn woff2_ahead(path: PathBuf) -> LazyFontLoad {
    let face = Arc::new(LazyLock::new(move || decompressed(&path)));
    let ahead = face.clone();
    // Where no thread can be had, the first text needing the face decompresses it.
    let _ = std::thread::Builder::new()
        .name("emoji face".into())
        .spawn(move || {
            LazyLock::force(&ahead);
        });
    Arc::new(move || {
        Poll::Ready(match &**face {
            Ok(bytes) => Ok(bytes.clone()),
            Err(error) => Err(anyhow::anyhow!("{error:#}")),
        })
    })
}

fn decompressed(path: &Path) -> anyhow::Result<FontBytes> {
    let bytes =
        std::fs::read(path).map_err(|error| anyhow::anyhow!("{}: {error}", path.display()))?;
    let face = wuff::decompress_woff2(&bytes)
        .map_err(|error| anyhow::anyhow!("{}: {error:?}", path.display()))?;
    Ok(Arc::new(face))
}

/// The families of the faces in `roots` and their faces, once every file is found there.
pub fn read(roots: &Roots) -> Result<(Families, Vec<LazyFont>), String> {
    let shipped = shipped::read(&roots.fontsource, &roots.emoji)?;
    // Any character Noto Sans lacks asks for the emoji face, a letter of another script among
    // them, since it names no characters, and its 5 MB take tens of milliseconds to decompress.
    let mut emoji: Option<LazyFontLoad> = None;
    let faces = shipped
        .faces
        .into_iter()
        .map(|face| LazyFont {
            load: if [EMOJI_FAMILY, EMOJI_UNSCALED_FAMILY].contains(&face.family.as_str()) {
                emoji.get_or_insert_with(|| woff2_ahead(face.file)).clone()
            } else {
                woff2(face.file)
            },
            family: face.family.into(),
            italic: face.italic,
            ranges: face.ranges,
            size_adjust: face.size_adjust,
        })
        .collect();
    Ok((shipped.families, faces))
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
    fn the_two_sizes_of_emoji_share_one_faces_bytes() {
        let (_, faces) = read(&Roots::checkout()).expect("run `pnpm install` in client/");
        let emoji: Vec<_> = faces
            .iter()
            .filter(|face| [EMOJI_FAMILY, EMOJI_UNSCALED_FAMILY].contains(&&*face.family))
            .map(|face| match (face.load)() {
                Poll::Ready(bytes) => bytes.expect("the emoji face is read"),
                Poll::Pending => unreachable!("the desktop reads its faces at once"),
            })
            .collect();
        assert!(emoji.len() == 2 && Arc::ptr_eq(&emoji[0], &emoji[1]));
    }
}
