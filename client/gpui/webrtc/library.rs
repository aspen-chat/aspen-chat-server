// Where Google's WebRTC for the desktop is, as `scripts/webrtc_build.py` packages it: included by
// this crate's build script, which links it, and the desktop app's, which lists what is built into
// it (`aspen_attributions::collect`), so the two find the same one.

use std::path::{Path, PathBuf};

/// Names the library in place of the one at the repository's root.
pub const DIRECTORY_VARIABLE: &str = "ASPEN_WEBRTC_DIR";
/// Set, as a release build sets it, makes the absence of the library or of its notices an error.
pub const REQUIRED_VARIABLE: &str = "ASPEN_WEBRTC_REQUIRED";

/// The library built for the target the build script runs for, if it is here: what
/// `scripts/webrtc_build.py` packs for Linux on x86-64 and macOS on arm64, the platforms it
/// builds. `workspace` is `client/gpui`.
pub fn library(workspace: &Path) -> Option<PathBuf> {
    println!("cargo::rerun-if-env-changed={DIRECTORY_VARIABLE}");
    println!("cargo::rerun-if-env-changed={REQUIRED_VARIABLE}");
    let target = |name| std::env::var(name).unwrap_or_default();
    let artifact = match (
        target("CARGO_CFG_TARGET_OS").as_str(),
        target("CARGO_CFG_TARGET_ARCH").as_str(),
    ) {
        ("linux", "x86_64") => "linux-x64",
        ("macos", "aarch64") => "macos-arm64",
        _ => return None,
    };
    let dir = match std::env::var_os(DIRECTORY_VARIABLE) {
        Some(dir) => PathBuf::from(dir),
        None => workspace.join("../../target/webrtc").join(artifact),
    };
    dir.join("build.json").is_file().then_some(dir)
}

/// Whether this build must have the library and its notices.
pub fn required() -> bool {
    std::env::var_os(REQUIRED_VARIABLE).is_some()
}
