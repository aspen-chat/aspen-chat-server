//! Decodes Aspen's text and code faces from the WOFF2 slices the TypeScript client bundles
//! (Fontsource's variable packages under `client/packages/app/node_modules`), so both clients draw
//! with the same releases of the same faces. GPUI's text systems read TrueType and OpenType alone.
//! Writes each face into `OUT_DIR` and `faces.rs`, the list `fonts::FACES` includes.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// The Fontsource packages whose every slice, upright and italic, is bundled: Aspen's text face
/// and its code face (`client/docs/architecture/fonts.md`).
const PACKAGES: [&str; 2] = ["inclusive-sans", "intel-one-mono"];

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let fontsource = manifest.join("../../packages/app/node_modules/@fontsource-variable");
    let mut list = String::from("[\n");
    for package in PACKAGES {
        let files = fontsource.join(package).join("files");
        println!("cargo::rerun-if-changed={}", files.display());
        for woff2 in slices(&files) {
            let bytes = std::fs::read(&woff2).unwrap();
            let face = wuff::decompress_woff2(&bytes)
                .unwrap_or_else(|e| panic!("{}: {e:?}", woff2.display()));
            let name = woff2.file_stem().unwrap().to_str().unwrap();
            std::fs::write(out.join(format!("{name}.ttf")), face).unwrap();
            writeln!(
                list,
                "    include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{name}.ttf\")),"
            )
            .unwrap();
        }
    }
    list.push(']');
    std::fs::write(out.join("faces.rs"), list).unwrap();
}

/// The package's WOFF2 files, in name order so the build is the same on every machine.
fn slices(files: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(files).unwrap_or_else(|e| {
        panic!(
            "{}: {e}. Install the client's packages first: `pnpm install` in client/.",
            files.display()
        )
    });
    let mut slices: Vec<PathBuf> = entries
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "woff2")
        })
        .collect();
    slices.sort();
    assert!(!slices.is_empty(), "{} holds no WOFF2", files.display());
    slices
}
