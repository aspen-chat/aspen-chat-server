//! The packages a build of the GPUI client ships, each with its licence and licence texts, as the
//! Open Source Attributions page lists them (`client/docs/architecture/about.md`).
//!
//! Each binary's build script lists what that binary is built from ([`collect`]) and builds the
//! list into it compressed ([`Attributions::pack`]); the page
//! unpacks it when it opens ([`Attributions::unpack`]), since the texts together are megabytes.

pub mod build_info;
pub mod collect;
pub mod helpers;
mod license_files;

use serde::{Deserialize, Serialize};
use std::io::{Read as _, Write as _};

/// Whether a build for `target_os` (as Cargo names it: `CARGO_CFG_TARGET_OS` in a build script,
/// `std::env::consts::OS` in the build itself) draws what Aspen's faces lack from the faces the
/// TypeScript client ships, its Fontsource packages and Noto Color Emoji (`aspen_gpui::fonts`).
/// The app gives them to its text system, and the attributions list them ([`collect`]), where this
/// says so: Linux's, FreeBSD's, macOS's, and the browser's (`unknown`, as Cargo names the system of
/// `wasm32-unknown-unknown`) text systems read them as lazy faces; Windows' does not, and Android
/// and iOS ship no copy of them.
pub fn draws_fallback_fonts(target_os: &str) -> bool {
    matches!(target_os, "linux" | "freebsd" | "macos" | "unknown")
}

/// The file Chromium's notices ship as beside the desktop app, which the attributions page opens
/// in the system's browser since they are too long to list. It is CEF's `CREDITS.html` under the
/// name the Electron app ships Electron's copy as, which the catalogue's `about.chromiumNotices`
/// names to the reader.
pub const CHROMIUM_NOTICES: &str = "LICENSES.chromium.html";

/// What CEF's distribution calls [`CHROMIUM_NOTICES`], the name Cargo's build of the browser
/// helper leaves them under beside the executables it makes.
pub const CEF_NOTICES: &str = "CREDITS.html";

/// Where a build for `target_os` that ships the browser helper keeps [`CHROMIUM_NOTICES`], from
/// the directory of the app's executable: beside it, as the Linux packages lay it out
/// (`desktop/linux/package.py`), and on macOS among the app
/// bundle's resources (`desktop/macos/bundle.py`). `None` where no build ships the helper.
pub fn chromium_notices_from_executable(target_os: &str) -> Option<&'static str> {
    match target_os {
        "linux" | "freebsd" | "windows" => Some(CHROMIUM_NOTICES),
        "macos" => Some("../Resources/LICENSES.chromium.html"),
        _ => None,
    }
}

/// Every package of each part a build ships, and the licence texts they name, each kept once.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attributions {
    pub parts: Vec<Part>,
    /// Each distinct licence text once, named by its index from [`LicenseFile::text`].
    pub texts: Vec<String>,
}

/// A part of Aspen as the page groups packages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PartKind {
    /// The app the window draws: the client's own binary.
    App,
    /// What the desktop app ships beside it: its helpers ([`helpers`]) and, in the Linux
    /// Flatpak, zypak.
    Desktop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub kind: PartKind,
    /// In order of name, then version.
    pub packages: Vec<Package>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Package {
    pub name: String,
    /// `None` for what has no version of its own (a set of sounds).
    pub version: Option<String>,
    /// The licence as the package declares it, an SPDX expression; empty where it declares none
    /// and its texts say.
    pub license: String,
    pub url: Option<String>,
    pub texts: Vec<LicenseFile>,
    /// Whether the package publishes no licence file, so its texts are its licences' standard
    /// wording.
    pub standard_text: bool,
    /// Whether this is Chromium, whose notices ship beside the app ([`CHROMIUM_NOTICES`]) rather
    /// than among its texts.
    #[serde(default)]
    pub chromium: bool,
    /// The release whose files carry it (`OBS Studio 32.2.2`), for a library whose version is
    /// whatever that release carries, and so has no `version` of its own.
    #[serde(default)]
    pub bundled_in: Option<String>,
    /// Where Aspen offers its source, as a copyleft licence obliges it to: the archives the
    /// downloads site mirrors (`client/packages/desktop/sources.json`).
    #[serde(default)]
    pub sources: Vec<SourceArchive>,
}

/// An archive of a package's source the downloads site mirrors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceArchive {
    pub file: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicenseFile {
    /// The file's path within the package, or the SPDX id of a standard text.
    pub file: String,
    /// Its text's index in [`Attributions::texts`].
    pub text: usize,
}

impl Attributions {
    /// The list as a build keeps it: JSON, deflated.
    pub fn pack(&self) -> Vec<u8> {
        let json = serde_json::to_vec(self).expect("the list serializes");
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        encoder
            .write_all(&json)
            .expect("writing to memory cannot fail");
        encoder.finish().expect("writing to memory cannot fail")
    }

    /// The list a build kept with [`Attributions::pack`].
    pub fn unpack(packed: &[u8]) -> Result<Attributions, String> {
        let mut json = Vec::new();
        flate2::read::DeflateDecoder::new(packed)
            .read_to_end(&mut json)
            .map_err(|error| format!("the attributions do not inflate: {error}"))?;
        serde_json::from_slice(&json)
            .map_err(|error| format!("the attributions do not read: {error}"))
    }

    /// The package count of every part together.
    pub fn package_count(&self) -> usize {
        self.parts.iter().map(|part| part.packages.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packed_list_unpacks_whole() {
        let list = Attributions {
            parts: vec![Part {
                kind: PartKind::App,
                packages: vec![Package {
                    name: "serde".to_owned(),
                    version: Some("1.0.0".to_owned()),
                    license: "MIT OR Apache-2.0".to_owned(),
                    url: Some("https://github.com/serde-rs/serde".to_owned()),
                    texts: vec![LicenseFile {
                        file: "LICENSE-MIT".to_owned(),
                        text: 0,
                    }],
                    standard_text: false,
                    chromium: false,
                    bundled_in: Some("OBS Studio 32.2.2".to_owned()),
                    sources: vec![SourceArchive {
                        file: "serde-1.0.0.tar.gz".to_owned(),
                        url: "https://downloads.aspen-chat.com/sources/serde-1.0.0.tar.gz"
                            .to_owned(),
                    }],
                }],
            }],
            texts: vec!["Permission is hereby granted".repeat(100)],
        };
        let packed = list.pack();
        assert!(packed.len() < list.texts[0].len());
        assert_eq!(Attributions::unpack(&packed), Ok(list));
    }

    #[test]
    fn the_notices_are_found_where_each_system_ships_them() {
        assert_eq!(
            chromium_notices_from_executable("linux"),
            Some(CHROMIUM_NOTICES)
        );
        let mac = chromium_notices_from_executable("macos").expect("macOS ships them");
        assert_eq!(
            std::path::Path::new("Aspen GPUI.app/Contents/MacOS").join(mac),
            std::path::Path::new("Aspen GPUI.app/Contents/MacOS/../Resources")
                .join(CHROMIUM_NOTICES)
        );
        for os in ["android", "ios"] {
            assert_eq!(chromium_notices_from_executable(os), None);
        }
    }

    #[test]
    fn a_damaged_list_is_refused() {
        assert!(Attributions::unpack(b"not deflated").is_err());
    }
}
