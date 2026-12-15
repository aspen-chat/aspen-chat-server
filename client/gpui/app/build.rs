//! Generates the palettes from the TypeScript client's `styles.css` (see `build/palettes.rs`), and
//! the icons from `client/gpui/icons/manifest.json` (see `build/icons.rs`), and sets `calls` on
//! the builds that have calls: the desktops, as `Cargo.toml` gives them the call engine and
//! WebRTC (a build where the two differ does not compile).

#[path = "build/icons.rs"]
mod icons;
#[path = "build/palettes.rs"]
mod palettes;

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo::rustc-check-cfg=cfg(calls)");
    let family = std::env::var("CARGO_CFG_TARGET_FAMILY").unwrap_or_default();
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if !family.split(',').any(|family| family == "wasm") && os != "android" && os != "ios" {
        println!("cargo::rustc-cfg=calls");
    }

    let styles = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/app/src/styles.css");
    println!("cargo::rerun-if-changed={}", styles.display());
    println!("cargo::rerun-if-changed=build/palettes.rs");
    let css = std::fs::read_to_string(&styles)
        .unwrap_or_else(|error| panic!("reading {}: {error}", styles.display()));
    let rust = palettes::read(&css)
        .and_then(|sheet| palettes::rust(&sheet))
        .unwrap_or_else(|error| panic!("{}: {error}", styles.display()));
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    std::fs::write(out.join("palettes.rs"), rust).expect("writing the palettes");

    let icons = Path::new(env!("CARGO_MANIFEST_DIR")).join("../icons");
    println!("cargo::rerun-if-changed={}", icons.display());
    println!("cargo::rerun-if-changed=build/icons.rs");
    let rust = icons::rust(&icons).unwrap_or_else(|error| panic!("{error}"));
    std::fs::write(out.join("icons.rs"), rust).expect("writing the icons");
}
