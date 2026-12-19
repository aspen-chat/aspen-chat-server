//! Generates the palettes from the TypeScript client's `styles.css` (see `build/palettes.rs`), and
//! the icons from `client/gpui/icons/manifest.json` (see `build/icons.rs`), lists the fonts the web
//! build fetches and plugins' views may (see `build/web_fonts.rs`), sets `calls` on the builds that
//! have calls and play sounds and videos, the desktops and the web, and `native_media` on those
//! whose media is Google's WebRTC library, the media players, and the capture helper, the desktops
//! alone, as `Cargo.toml` gives them each (a build where the two differ does not compile), and sets
//! `ASPEN_CLIENT_VERSION` to the client's version, which every package of `client/` carries in its `package.json` and
//! `client/packages/desktop/src/release/version.ts` sets in one commit, refusing one the client is
//! not released as (see `build/version.rs`). The GPUI crates' own
//! versions in their manifests are not it.

#[path = "src/fonts/fontsource.rs"]
mod fontsource;
#[path = "build/icons.rs"]
mod icons;
#[path = "build/palettes.rs"]
mod palettes;
#[path = "build/served.rs"]
mod served;
#[path = "src/fonts/shipped.rs"]
#[allow(dead_code, reason = "the order of the families is the app's alone")]
mod shipped;
#[path = "build/version.rs"]
mod version;
#[path = "build/view_fonts.rs"]
mod view_fonts;
#[path = "build/web_fonts.rs"]
mod web_fonts;

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo::rustc-check-cfg=cfg(calls, native_media)");
    let family = std::env::var("CARGO_CFG_TARGET_FAMILY").unwrap_or_default();
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let web = family.split(',').any(|family| family == "wasm");
    let desktop = !web && os != "android" && os != "ios";
    if web || desktop {
        println!("cargo::rustc-cfg=calls");
    }
    if desktop {
        println!("cargo::rustc-cfg=native_media");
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

    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../package.json");
    println!("cargo::rerun-if-changed={}", package.display());
    let text = std::fs::read_to_string(&package)
        .unwrap_or_else(|error| panic!("reading {}: {error}", package.display()));
    let json: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("{}: {error}", package.display()));
    let version = json
        .get("version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| panic!("{} names no version", package.display()));
    println!("cargo::rerun-if-changed=build/version.rs");
    assert!(
        version::is_release(version),
        "{} names {version:?}, which is not a release version (X.Y.Z or X.Y.Z-beta.N); set one \
         with `node src/release/version.ts set` in client/packages/desktop",
        package.display()
    );
    println!("cargo::rustc-env=ASPEN_CLIENT_VERSION={version}");

    let icons = Path::new(env!("CARGO_MANIFEST_DIR")).join("../icons");
    println!("cargo::rerun-if-changed={}", icons.display());
    println!("cargo::rerun-if-changed=build/icons.rs");
    let rust = icons::rust(&icons).unwrap_or_else(|error| panic!("{error}"));
    std::fs::write(out.join("icons.rs"), rust).expect("writing the icons");

    if web {
        let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/app");
        let bridge =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../spec/plugin_view_bridge.json");
        println!("cargo::rerun-if-changed={}", bridge.display());
        let bridge: serde_json::Value = std::fs::read_to_string(&bridge)
            .map_err(|error| error.to_string())
            .and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()))
            .unwrap_or_else(|error| panic!("{}: {error}", bridge.display()));
        let stylesheet = bridge["viewFonts"]
            .as_str()
            .expect("plugin_view_bridge.json names where the view fonts are served");
        web_fonts::write(&app, stylesheet, &out).unwrap_or_else(|error| panic!("{error}"));
    }
}
