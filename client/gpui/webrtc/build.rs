//! Compiles the C shim against the WebRTC library `scripts/webrtc_build.py build --platform linux`
//! made, and links both, when that library is here: `ASPEN_WEBRTC_DIR`, or `target/webrtc/linux-x64`
//! at the repository's root. Without it the crate builds without WebRTC (`webrtc_linked` unset), so
//! the workspace builds on any machine, and the app says calls are not in this build; set
//! `ASPEN_WEBRTC_REQUIRED` to make the library's absence an error, as a release build must.
//!
//! The library is compiled with Chromium's clang against Chromium's libc++ (`std::__Cr`), which the
//! archive carries with its ABI library, so the shim is compiled against the same libc++ headers,
//! with the definitions the library's own sources were (`build.json`), by the system's clang.
//! Nothing of libstdc++ is linked: the shim speaks C to Rust.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo::rustc-check-cfg=cfg(webrtc_linked)");
    println!("cargo::rerun-if-env-changed=ASPEN_WEBRTC_DIR");
    println!("cargo::rerun-if-env-changed=ASPEN_WEBRTC_REQUIRED");
    println!("cargo::rerun-if-changed=shim/shim.h");
    println!("cargo::rerun-if-changed=shim/shim.cc");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    // The browser is the web build's WebRTC; this crate is empty there (`lib.rs`).
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32") {
        return;
    }
    let required = std::env::var_os("ASPEN_WEBRTC_REQUIRED").is_some();
    let Some(library) = library(&target_os) else {
        if required {
            panic!(
                "no WebRTC library for {target_os}: build it with `scripts/webrtc_build.py build --platform linux`, or name it with ASPEN_WEBRTC_DIR"
            );
        }
        println!(
            "cargo::warning=no WebRTC library for {target_os}; this build has no calls (scripts/webrtc_build.py build --platform linux)"
        );
        return;
    };
    let build: serde_json::Value = serde_json::from_slice(
        &std::fs::read(library.join("build.json")).expect("the library's build.json reads"),
    )
    .expect("the library's build.json is JSON");
    println!(
        "cargo::rerun-if-changed={}",
        library.join("build.json").display()
    );
    println!(
        "cargo::rerun-if-changed={}",
        library.join("lib/libwebrtc.a").display()
    );
    let include = library.join("include");
    let mut shim = cc::Build::new();
    shim.cpp(true)
        // The shim's C++ standard library is the one the archive carries.
        .cpp_link_stdlib(None)
        .compiler("clang++")
        .file("shim/shim.cc")
        .std("c++20")
        // `_FORTIFY_SOURCE`, among the library's definitions, needs an optimized build.
        .opt_level(2)
        .flag("-fno-exceptions")
        .flag("-fvisibility=hidden")
        .flag("-nostdinc++")
        .flag("-Wno-nullability-completeness")
        .flag("-Wno-unused-parameter")
        .flag(format!(
            "-isystem{}",
            include.join("third_party/libc++/src/include").display()
        ))
        .flag(format!(
            "-isystem{}",
            include.join("third_party/libc++abi/src/include").display()
        ))
        .include(include.join("buildtools/third_party/libc++"))
        .include(&include)
        .include(include.join("third_party/abseil-cpp"))
        .include(include.join("third_party/libyuv/include"));
    // The portal's capturer is declared over GIO's types, and the shim drives GLib's main context.
    let gio = pkg_config::Config::new()
        .cargo_metadata(false)
        .probe("gio-2.0")
        .expect("GIO's development files (glib2) are installed");
    // The compiler's own system directory stays where libc++'s `#include_next` expects it.
    for path in gio
        .include_paths
        .iter()
        .filter(|path| path.as_path() != Path::new("/usr/include"))
    {
        shim.flag(format!("-isystem{}", path.display()));
    }
    // The library's definitions, and those the capture modules were compiled with, whose classes
    // the shim makes.
    for define in ["defines", "captureDefines"].into_iter().flat_map(|key| {
        build[key]
            .as_array()
            .unwrap_or_else(|| panic!("build.json names its {key}"))
    }) {
        let define = define.as_str().expect("a definition is text");
        // The revisions of Chromium's clang and libc++ say which made the library, nothing a
        // header reads.
        if define.starts_with("CR_") {
            continue;
        }
        match define.split_once('=') {
            Some((name, value)) => shim.define(name, value),
            None => shim.define(define, None),
        };
    }
    shim.compile("aspen_webrtc_shim");
    println!(
        "cargo::rustc-link-search=native={}",
        library.join("lib").display()
    );
    println!("cargo::rustc-link-lib=static=webrtc");
    // WebRTC's typing detection asks X11 whether a key is down. A shared screen comes through the
    // desktop portal, reached over D-Bus by GIO, and its frames over PipeWire, which WebRTC loads
    // itself when a share starts, in shared memory or as DMA-BUFs it imports through GBM and DRM.
    for system in [
        "dl",
        "pthread",
        "m",
        "rt",
        "X11",
        "gio-2.0",
        "gobject-2.0",
        "glib-2.0",
        "gbm",
        "drm",
    ] {
        println!("cargo::rustc-link-lib=dylib={system}");
    }
    println!("cargo::rustc-cfg=webrtc_linked");
}

/// The library built for `target_os`, if it is here.
fn library(target_os: &str) -> Option<PathBuf> {
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if target_os != "linux" || target_arch != "x86_64" {
        return None;
    }
    let dir = match std::env::var_os("ASPEN_WEBRTC_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/webrtc/linux-x64"),
    };
    dir.join("build.json").is_file().then_some(dir)
}
