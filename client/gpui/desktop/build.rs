//! Lists what this binary ships for the Open Source Attributions page, and what the build says of
//! itself in About Aspen (`aspen_attributions`), into `shipped.rs` beside the list, which
//! `main.rs` includes. A build that cannot list everything fails.

#[path = "../webrtc/library.rs"]
mod webrtc;

use aspen_attributions::collect::{self, Shipped};
use std::path::{Path, PathBuf};

fn main() {
    let manifest = PathBuf::from(env("CARGO_MANIFEST_DIR"));
    let workspace = manifest.join("..");
    let repository = workspace.join("../..");
    let out = PathBuf::from(env("OUT_DIR"));
    let target = env("TARGET");
    let os = env("CARGO_CFG_TARGET_OS");
    // Calls, whose cues are the sound pack's, are the desktop's alone.
    let desktop = matches!(os.as_str(), "linux" | "macos" | "windows" | "freebsd");
    let beside = aspen_attributions::helpers::read(&repository, &os)
        .unwrap_or_else(|error| panic!("reading the helpers the app ships: {error}"));
    let webrtc = webrtc_notices(&workspace);
    let listed = collect::list(
        &PathBuf::from(env("CARGO")),
        &workspace,
        &target,
        &Shipped {
            app: &env("CARGO_PKG_NAME"),
            sounds: desktop,
            target_os: &os,
            // Only Linux's build offers Cisco's OpenH264 (`aspen_gpui::h264`).
            openh264: os == "linux",
            webrtc: webrtc.as_deref(),
            beside: &beside,
            // The Linux Flatpak runs the browser helper through it (`desktop/linux`).
            zypak: os == "linux",
            // The macOS bundle carries OBS Studio's release beside its capture helper
            // (`desktop/macos/bundle.py`).
            obs: os == "macos",
        },
    )
    .unwrap_or_else(|error| panic!("listing what the app ships: {error}"));
    let info = aspen_attributions::build_info::read(&repository)
        .unwrap_or_else(|error| panic!("reading the commit the build is of: {error}"));
    let gpui = listed
        .versions
        .get("gpui")
        .expect("the app is built on GPUI")
        .clone();
    let ships_chromium = listed
        .attributions
        .parts
        .iter()
        .flat_map(|part| &part.packages)
        .any(|package| package.chromium);
    let chromium_notices = ships_chromium
        .then(|| aspen_attributions::chromium_notices_from_executable(&os))
        .flatten();
    std::fs::write(out.join("attributions.deflate"), listed.attributions.pack())
        .expect("OUT_DIR is writable");
    let shipped = format!(
        "/// What this build is and ships, for About Aspen and the attributions page.\n\
         pub static SHIPPED: aspen_gpui::about::Shipped = aspen_gpui::about::Shipped {{\n\
         \x20   commit: {commit:?},\n\
         \x20   modified: {modified},\n\
         \x20   source: {source:?},\n\
         \x20   issues: {issues:?},\n\
         \x20   gpui: {gpui:?},\n\
         \x20   attributions: include_bytes!(concat!(env!(\"OUT_DIR\"), \"/attributions.deflate\")),\n\
         \x20   chromium_notices: {chromium_notices:?},\n\
         }};\n",
        commit = info.commit,
        modified = info.modified,
        source = info.source,
        issues = info.issues,
    );
    std::fs::write(out.join("shipped.rs"), shipped).expect("OUT_DIR is writable");
    println!(
        "cargo::rerun-if-changed={}",
        repository.join(aspen_attributions::helpers::LIST).display()
    );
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

/// The notices of the WebRTC library the app links, if it links one. A library packaged without
/// them is refused where the library is required, and leaves the list short of them otherwise.
fn webrtc_notices(workspace: &Path) -> Option<PathBuf> {
    let notices = webrtc::library(workspace)?.join("notices.json");
    if notices.is_file() {
        return Some(notices);
    }
    println!("cargo::rerun-if-changed={}", notices.display());
    let missing = format!(
        "{} is missing, so the attributions would list nothing of WebRTC; write it with \
         `scripts/webrtc_build.py notices`",
        notices.display()
    );
    if webrtc::required() {
        panic!("{missing}");
    }
    println!("cargo::warning={missing}");
    None
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("Cargo sets {name} for build scripts"))
}
