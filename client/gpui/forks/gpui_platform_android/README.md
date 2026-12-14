# pgpui

pgpui is Pled's fork of [GPUI](https://github.com/zed-industries/gpui), the GPU-accelerated UI framework from Zed Industries. We keep it for Pled Harness and Pled IDE, and publish it so that other Rust applications can use the same build.

The fork is independent. It keeps upstream's history and was cut from GPUI 0.3.0 plus upstream commits up to `92da6992`; after that, upstream compatibility is not a goal, and changes are not sent back.

## What differs from upstream

- **Package names.** Every package has the `pgpui` prefix (`gpui` is `pgpui`, `gpui_platform_linux` is `pgpui-platform-linux`, and so on). Library names did not change, so the code still says `use gpui::*;`. Versions are `0.3.0-pled.N`: the upstream release they derive from, plus our revision.
- **Android.** `pgpui-platform-android` (library `gpui_android`) is a platform backend on `GameActivity`, rendering with wgpu: touch input, the soft keyboard and IME, window insets, the system clipboard, the back key. `pgpui-platform` selects it for `target_os = "android"`. A runnable app is in `crates/gpui_platform_android/examples/hello`.
- **Linux without hard dependencies on the display libraries.** libxcb, libxkbcommon and libxkbcommon-x11 are loaded with `dlopen`, so a binary that only sometimes opens a window starts on a server without them. `pgpui-xkbcommon` (`third_party/xkbcommon`) is the patched xkbcommon binding that does it; `gpui_platform::check_display_libraries()` returns what is missing as an error instead of a panic. A missing libwayland-client is an error too.
- **`no-system-fonts` feature** on `pgpui-platform` and `pgpui-platform-linux`: only fonts registered with `TextSystem::add_fonts` are used, with no fontconfig scan and no fallback to installed fonts (a missing glyph is drawn as tofu). It keeps font files out of memory for apps that embed their fonts.
- **Less memory in the wgpu renderer.** A Vulkan-only instance is tried first, so Mesa does not initialize EGL and map its GL stack when Vulkan is used; device memory is sub-allocated in 4 to 8 MiB blocks.
- **Cheaper frames.** The element arena trims capacity that stayed unused and keeps no drop metadata for values without destructors; wrapped lines keep one decoration run inline.
- **Fixes.** Wayland key and modifier events that arrive before a keymap are ignored instead of panicking. The Apple build script follows the target OS, not the host, so Apple targets can be checked from Linux. The Secret Service label is `pled-credentials`.

## Using pgpui

Depend on the packages by git until they are on crates.io. The dependency key decides the crate name in your code, so keep the library names:

```toml
[dependencies]
gpui = { git = "https://github.com/tridtsatx/pgpui", package = "pgpui", default-features = false }
gpui_platform = { git = "https://github.com/tridtsatx/pgpui", package = "pgpui-platform", default-features = false, features = ["wayland", "x11"] }
```

Pick the platform features per target in your own manifest (`wayland`, `x11`, `no-system-fonts` on Linux; `font-kit`, `runtime_shaders` on macOS; nothing on Android and the web). Then `gpui_platform::application()` gives the application for the current target. For a checkout next to your project, use `path = "../pgpui/crates/gpui"` instead of `git`.

On Linux, pgpui's dispatcher limits foreground work to about 10 ms per event-loop dispatch, then polls input and display events before resuming. No `calloop` patch is needed. The budget is checked between tasks, so a single long task can still delay input.

For EGL, add the following optional patch to your root `Cargo.toml`. Cargo ignores `[patch]` sections of dependencies.

```toml
[patch.crates-io]
# Linux and other EGL users: returns an error instead of panicking when an EGL call
# fails but eglGetError reports EGL_SUCCESS, which some drivers do. Not upstream.
khronos-egl = { git = "https://github.com/zed-industries/khronos-egl", rev = "42214b36347b108fd9630ca6254b96dde59e04fe" }
```

## Docs and examples

The upstream guides are in [`docs/src`](docs/src) as Markdown, and the runnable examples are in [`crates/gpui/examples`](crates/gpui/examples) (`cargo run -p pgpui --example hello_world`). The build guide is in [`docs/src/installation.md`](docs/src/installation.md). The API reference for the upstream release is on [docs.rs/gpui](https://docs.rs/gpui).

## License

pgpui is licensed under [Apache-2.0](LICENSE-APACHE), as GPUI is. It is built on the work of Zed Industries and the GPUI contributors; the original copyright notices stay with the code.

`third_party/xkbcommon` is a patched copy of [xkbcommon-rs](https://github.com/rust-x-bindings/xkbcommon-rs) and keeps its own MIT license in `third_party/xkbcommon/LICENSE`. Bundled fonts have their own licenses in [crates/gpui/test_fonts/fonts](crates/gpui/test_fonts/fonts). The [SVG example artwork](crates/gpui/examples/svg/dragon.svg) is from [Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Dragon_clip_art.svg) and is licensed under [CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/). The color-channel fixture is adapted from [Lucide Grip](https://lucide.dev/icons/grip); see its [license notice](crates/gpui/examples/image/color.svg.LICENSE).
