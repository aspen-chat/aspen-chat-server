//! Decides whether this build links libobs, and where it does, generates the bindings the
//! helper uses and tells the linker where libobs is.
//!
//! libobs is linked on Windows and macOS, and on Linux only with the `libobs` feature (the
//! picture path, for developing it there); the code that needs it is behind `cfg(obs)`. On
//! Linux `pkg-config` finds libobs. On Windows and macOS it is the release the build ships,
//! fetched by `scripts/fetch-libobs.mjs`, found there unless `LIBOBS_INCLUDE_DIR` and
//! `LIBOBS_LIB_DIR` name another: on Windows `native/libobs` (headers in `include/`, `obs.lib`
//! beside them); on macOS `native/libobs-mac` (headers in `include/`, and for each
//! architecture, as Electron names them, the `Frameworks` holding `libobs.framework` and the
//! `PlugIns` holding OBS's modules).

use std::env;
use std::path::PathBuf;

/// Where an installed OBS Studio keeps its modules, under its library directory, and their data,
/// under its data directory, newest first: OBS Studio 33.0.3 keeps them in `obs-modules/core`,
/// 32.2.2 in `obs-plugins`.
const LINUX_MODULE_LAYOUTS: &[&str] = &["obs-modules/core", "obs-plugins"];

fn main() {
    println!("cargo:rustc-check-cfg=cfg(obs)");
    println!("cargo:rerun-if-changed=wrapper.h");
    println!("cargo:rerun-if-env-changed=LIBOBS_INCLUDE_DIR");
    println!("cargo:rerun-if-env-changed=LIBOBS_LIB_DIR");

    let target_os = env::var("CARGO_CFG_TARGET_OS").expect("target OS");
    if target_os == "linux" && env::var_os("CARGO_FEATURE_LIBOBS").is_none() {
        return;
    }
    println!("cargo:rustc-cfg=obs");

    let mut builder = bindgen::Builder::default()
        .header("wrapper.h")
        .allowlist_function("obs_.*|base_set_log_handler|os_gettime_ns")
        .allowlist_type("obs_.*|encoder_packet|vec2|video_.*|audio_.*|speaker_layout|log_handler_t")
        .allowlist_var("OBS_.*|VIDEO_.*|AUDIO_.*|SPEAKERS_.*|MODULE_.*|LOG_.*")
        .prepend_enum_name(false)
        .derive_default(true)
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()));

    let mut plugin_dir = None;
    let mut data_dir = None;
    // The directory under the data directory holding each module's data: Windows's bundled
    // libobs keeps it in `obs-plugins`, as OBS Studio's own Windows layout does; on macOS each
    // module's bundle holds its own.
    let mut module_data = None;
    let native = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("manifest dir")).join("..");
    if target_os == "windows" {
        // The libobs the build ships is what `scripts/fetch-libobs.mjs` put beside this crate,
        // unless the environment names another.
        let fetched = native.join("libobs");
        let include = env::var("LIBOBS_INCLUDE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| fetched.join("include"));
        let lib = env::var("LIBOBS_LIB_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| fetched.clone());
        if !lib.join("obs.lib").is_file() {
            panic!(
                "{} holds no obs.lib: run `pnpm fetch:libobs` in packages/desktop",
                lib.display()
            );
        }
        builder = builder.clang_arg(format!("-I{}", include.display()));
        println!("cargo:rustc-link-search=native={}", lib.display());
        println!("cargo:rustc-link-lib=obs");
    } else if target_os == "macos" {
        // `libobs.framework` from the OBS Studio release of this architecture, linked by its
        // `@rpath` install name. The packaged helper is `Contents/MacOS/aspen-capture`, with OBS's
        // frameworks in `Contents/Frameworks`, as OBS Studio's own executable has them, since
        // OBS's modules find their libraries at `@executable_path/../Frameworks`; in
        // development it is `native/aspen-capture`, beside `libobs-mac`.
        let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
            Ok("aarch64") => "arm64",
            Ok("x86_64") => "x64",
            other => panic!("no OBS Studio release for macOS on {other:?}"),
        };
        let fetched = native.join("libobs-mac");
        let include = env::var("LIBOBS_INCLUDE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| fetched.join("include"));
        let frameworks = env::var("LIBOBS_LIB_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| fetched.join(arch).join("Frameworks"));
        if !frameworks.join("libobs.framework").is_dir() {
            panic!(
                "{} holds no libobs.framework: run `pnpm fetch:libobs` in packages/desktop",
                frameworks.display()
            );
        }
        builder = builder
            .clang_arg(format!("-I{}", include.display()))
            .clang_arg(format!("-F{}", frameworks.display()));
        println!("cargo:rustc-link-search=framework={}", frameworks.display());
        println!("cargo:rustc-link-lib=framework=libobs");
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../Frameworks");
        println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/libobs-mac/{arch}/Frameworks");
        // A debug build (`cargo test`, `cargo run`) runs from `target/`, so it also names this
        // machine's copy; a release build, which is what ships, names no path of the machine it
        // was built on.
        if env::var("PROFILE").as_deref() == Ok("debug") {
            println!(
                "cargo:rustc-link-arg=-Wl,-rpath,{}",
                frameworks
                    .canonicalize()
                    .expect("libobs-mac's frameworks")
                    .display()
            );
        }
    } else {
        let libobs = pkg_config::Config::new()
            .probe("libobs")
            .expect("libobs development files: install OBS Studio, or set LIBOBS_INCLUDE_DIR and LIBOBS_LIB_DIR");
        // The headers include one another as `<obs.h>`, so their own directory is needed on
        // the search path whether the .pc file names it or its parent.
        for path in &libobs.include_paths {
            builder = builder.clang_arg(format!("-I{}", path.display()));
            builder = builder.clang_arg(format!("-I{}/obs", path.display()));
        }
        let includedir = pkg_config::get_variable("libobs", "includedir")
            .unwrap_or_else(|_| "/usr/include".into());
        builder = builder.clang_arg(format!("-I{includedir}/obs"));
        let prefix = pkg_config::get_variable("libobs", "prefix").unwrap_or_else(|_| "/usr".into());
        let libdir = pkg_config::get_variable("libobs", "libdir")
            .unwrap_or_else(|_| format!("{prefix}/lib"));
        let modules = LINUX_MODULE_LAYOUTS
            .iter()
            .find(|layout| PathBuf::from(&libdir).join(layout).is_dir())
            .unwrap_or_else(|| {
                panic!(
                    "{libdir} holds none of {LINUX_MODULE_LAYOUTS:?}: where are OBS Studio's modules?"
                )
            });
        plugin_dir = Some(format!("{libdir}/{modules}"));
        data_dir = Some(format!("{prefix}/share/obs"));
        module_data = Some(*modules);
    }
    // Where the plugins and their data are on this kind of system; overridable at runtime.
    println!(
        "cargo:rustc-env=OBS_DEFAULT_PLUGIN_DIR={}",
        plugin_dir.unwrap_or_default()
    );
    println!(
        "cargo:rustc-env=OBS_DEFAULT_DATA_DIR={}",
        data_dir.unwrap_or_default()
    );
    println!(
        "cargo:rustc-env=OBS_MODULE_DATA={}",
        module_data.unwrap_or("obs-plugins")
    );

    let bindings = builder.generate().expect("libobs bindings");
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    bindings
        .write_to_file(out.join("bindings.rs"))
        .expect("write bindings");
}
