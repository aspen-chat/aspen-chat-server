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
/// says so: Linux's, FreeBSD's, and macOS's text systems read them as lazy faces; Windows' does
/// not, and Android, iOS, and the web build ship no copy of them.
pub fn draws_fallback_fonts(target_os: &str) -> bool {
    matches!(target_os, "linux" | "freebsd" | "macos")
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
                }],
            }],
            texts: vec!["Permission is hereby granted".repeat(100)],
        };
        let packed = list.pack();
        assert!(packed.len() < list.texts[0].len());
        assert_eq!(Attributions::unpack(&packed), Ok(list));
    }

    #[test]
    fn a_damaged_list_is_refused() {
        assert!(Attributions::unpack(b"not deflated").is_err());
    }
}
