//! Lists what the web build ships for the Open Source Attributions page, and what the build says of
//! itself in About Aspen (`aspen_attributions`), into `shipped.rs`, which the app includes. The list
//! is served beside the app (`served.rs`), since its texts would weigh on every page load. A build
//! that cannot list everything fails.

#[path = "../app/build/served.rs"]
#[allow(dead_code, reason = "the app's fonts alone are served from the root")]
mod served;

use aspen_attributions::Attributions;
use aspen_attributions::collect::{self, Shipped};
use served::Served;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../app/build/served.rs");
    let family = std::env::var("CARGO_CFG_TARGET_FAMILY").unwrap_or_default();
    if !family.split(',').any(|family| family == "wasm") {
        // The crate is empty but in a browser.
        return;
    }
    let workspace = PathBuf::from(env("CARGO_MANIFEST_DIR")).join("..");
    let repository = workspace.join("../..");
    let out = PathBuf::from(env("OUT_DIR"));
    let listed = collect::list(
        &PathBuf::from(env("CARGO")),
        &workspace,
        &env("TARGET"),
        &Shipped {
            app: &env("CARGO_PKG_NAME"),
            // Every recording is in the module (`aspen_gpui::sounds`), whichever it plays.
            sounds: true,
            target_os: &env("CARGO_CFG_TARGET_OS"),
            openh264: false,
            beside: &[],
            zypak: false,
            obs: false,
            webrtc: None,
        },
    )
    .unwrap_or_else(|error| panic!("listing what the app ships: {error}"));
    holds_the_workers(&listed.attributions, &workspace);
    let info = aspen_attributions::build_info::read(&repository)
        .unwrap_or_else(|error| panic!("reading the commit the build is of: {error}"));
    let gpui = listed
        .versions
        .get("gpui")
        .expect("the app is built on GPUI");
    let packed = out.join("attributions.deflate");
    std::fs::write(&packed, listed.attributions.pack()).expect("OUT_DIR is writable");
    let mut served = Served::default();
    let name = served
        .add("", &packed)
        .and_then(|name| served.write(&out).map(|()| name))
        .unwrap_or_else(|error| panic!("{error}"));
    let shipped = format!(
        "/// What this build is and ships, for About Aspen and the attributions page.\n\
         pub static SHIPPED: aspen_gpui::about::Shipped = aspen_gpui::about::Shipped {{\n\
         \x20   commit: {commit:?},\n\
         \x20   modified: {modified},\n\
         \x20   source: {source:?},\n\
         \x20   issues: {issues:?},\n\
         \x20   gpui: {gpui:?},\n\
         \x20   attributions: {served:?},\n\
         \x20   chromium_notices: None,\n\
         }};\n",
        commit = info.commit,
        modified = info.modified,
        source = info.source,
        issues = info.issues,
        served = format!("/assets/{name}"),
    );
    std::fs::write(out.join("shipped.rs"), shipped).expect("OUT_DIR is writable");
    for path in listed.read.iter().chain(&info.read) {
        println!("cargo::rerun-if-changed={}", path.display());
    }
    for variable in [
        aspen_attributions::build_info::COMMIT_VARIABLE,
        aspen_attributions::build_info::MODIFIED_VARIABLE,
    ] {
        println!("cargo::rerun-if-env-changed={variable}");
    }
}

/// Fails where the worker the page starts (`client/gpui/worker`) ships what `page`, the page's own
/// list, leaves out.
fn holds_the_workers(page: &Attributions, workspace: &Path) {
    let worker = collect::list(
        &PathBuf::from(env("CARGO")),
        workspace,
        &env("TARGET"),
        &Shipped {
            app: "aspen-worker",
            sounds: false,
            target_os: &env("CARGO_CFG_TARGET_OS"),
            openh264: false,
            beside: &[],
            zypak: false,
            obs: false,
            webrtc: None,
        },
    )
    .unwrap_or_else(|error| panic!("listing what the worker ships: {error}"));
    let packages = |attributions: &Attributions| -> BTreeSet<_> {
        let parts = attributions.parts.iter();
        parts
            .flat_map(|part| &part.packages)
            .map(|package| (package.name.clone(), package.version.clone()))
            .collect()
    };
    let missing: Vec<_> = packages(&worker.attributions)
        .difference(&packages(page))
        .cloned()
        .collect();
    assert!(
        missing.is_empty(),
        "the worker ships {missing:?}, which the page does not list"
    );
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("Cargo sets {name} for build scripts"))
}
