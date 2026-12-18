//! Compiles the C shim against the WebRTC library `scripts/webrtc_build.py build --platform linux`
//! (or `macos`) made, and links both, when that library is here: `ASPEN_WEBRTC_DIR`, or
//! `target/webrtc/linux-x64` (`macos-arm64`) at the repository's root. Without it the crate builds
//! without WebRTC (`webrtc_linked` unset), so the workspace builds on any machine, and the app says
//! calls are not in this build; set `ASPEN_WEBRTC_REQUIRED` to make the library's absence an
//! error, as a release build must.
//!
//! The library is compiled with Chromium's clang against Chromium's libc++ (`std::__Cr`), which the
//! archive carries with its ABI library, so the shim is compiled against the same libc++ headers,
//! with the definitions the library's own sources were (`build.json`), by the system's clang.
//! Nothing of the system's C++ library is linked: the shim speaks C to Rust. The shim is
//! `shim/shim.cc` and its platform's part (`shim/platform.h`): `linux.cc`, or on macOS `mac.mm`,
//! Objective-C++ over WebRTC's Objective-C SDK.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo::rustc-check-cfg=cfg(webrtc_linked)");
    println!("cargo::rerun-if-env-changed=ASPEN_WEBRTC_DIR");
    println!("cargo::rerun-if-env-changed=ASPEN_WEBRTC_REQUIRED");
    for file in [
        "shim.h",
        "shim.cc",
        "platform.h",
        "beside.h",
        "linux.cc",
        "mac.mm",
    ] {
        println!("cargo::rerun-if-changed=shim/{file}");
    }
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    // The browser is the web build's WebRTC; this crate is empty there (`lib.rs`).
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32") {
        return;
    }
    let required = std::env::var_os("ASPEN_WEBRTC_REQUIRED").is_some();
    let Some(library) = library(&target_os) else {
        if required {
            panic!(
                "no WebRTC library for {target_os}: {}, or name it with ASPEN_WEBRTC_DIR",
                how_to_build(&target_os)
            );
        }
        println!(
            "cargo::warning=no WebRTC library for {target_os}; this build has no calls ({})",
            how_to_build(&target_os)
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
    let mac = target_os == "macos";
    let mut shim = cc::Build::new();
    shim.cpp(true)
        // The shim's C++ standard library is the one the archive carries.
        .cpp_link_stdlib(None)
        .compiler("clang++")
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
    if mac {
        // The Objective-C SDK's headers name one another from these, as its own build does.
        shim.include(include.join("sdk/objc"))
            .include(include.join("sdk/objc/base"));
    } else {
        // The portal's capturer is declared over GIO's types, and the shim drives GLib's main
        // context.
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
    if mac {
        // The SDK is written for automatic reference counting, and so is the platform's part.
        shim.file("shim/shim.cc")
            .file("shim/mac.mm")
            .flag("-fobjc-arc")
            .flag("-fno-objc-arc-exceptions");
    } else {
        shim.file("shim/shim.cc").file("shim/linux.cc");
    }
    shim.compile("aspen_webrtc_shim");
    println!(
        "cargo::rustc-link-search=native={}",
        library.join("lib").display()
    );
    println!("cargo::rustc-link-lib=static=webrtc");
    // An archive whose every object each executable must take, as `webrtc_build.py` packaged it
    // (the Objective-C SDK's, whose categories nothing refers to by symbol). rustc links it whole
    // into every executable depending on this crate. A Linux library packaged before the key was
    // written has none.
    let whole = match build.get("wholeArchives") {
        Some(names) => names.as_array().expect("wholeArchives is a list").clone(),
        None if !mac => Vec::new(),
        None => panic!("build.json names its wholeArchives; package the library again"),
    };
    for name in whole {
        let name = name.as_str().expect("an archive is named by text");
        println!("cargo::rustc-link-lib=static:+whole-archive={name}");
    }
    if mac {
        // What the library's targets link, as its build recorded them. A weak one (ScreenCaptureKit,
        // which macOS has from 12.3 where the bundle asks for 12.0) is named as the rest, since a
        // build script's linker arguments reach no crate depending on this one; every symbol of
        // it WebRTC and the shim use is marked available from a later macOS, which makes each a
        // weak import, and the linker loads a framework of weak imports alone weakly.
        for key in ["frameworks", "weakFrameworks"] {
            for name in build[key]
                .as_array()
                .unwrap_or_else(|| panic!("build.json names its {key}"))
            {
                let name = name.as_str().expect("a framework is named by text");
                println!("cargo::rustc-link-lib=framework={name}");
            }
        }
    } else {
        // WebRTC's typing detection asks X11 whether a key is down. A shared screen comes through
        // the desktop portal, reached over D-Bus by GIO, and its frames over PipeWire, which WebRTC
        // loads itself when a share starts, in shared memory or as DMA-BUFs it imports through GBM
        // and DRM.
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
    }
    println!("cargo::rustc-cfg=webrtc_linked");
}

/// How the library for `target_os` is built.
fn how_to_build(target_os: &str) -> &'static str {
    match target_os {
        "linux" => "build it with `scripts/webrtc_build.py build --platform linux`",
        "macos" => "build it with `scripts/webrtc_build.py build --platform macos`",
        _ => "`scripts/webrtc_build.py` builds it for Linux and macOS alone",
    }
}

/// The library built for `target_os`, if it is here: what `scripts/webrtc_build.py` packs for Linux
/// on x86-64 and macOS on arm64, the platforms it builds.
fn library(target_os: &str) -> Option<PathBuf> {
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let artifact = match (target_os, target_arch.as_str()) {
        ("linux", "x86_64") => "linux-x64",
        ("macos", "aarch64") => "macos-arm64",
        _ => return None,
    };
    let dir = match std::env::var_os("ASPEN_WEBRTC_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../target/webrtc")
            .join(artifact),
    };
    dir.join("build.json").is_file().then_some(dir)
}
