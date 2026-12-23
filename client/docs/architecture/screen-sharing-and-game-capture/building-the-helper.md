# Building the helper

The helper is built by `pnpm build:native` in `packages/desktop` (`scripts/build-native.mjs`). On
Linux and macOS that can run while a shell is open. On macOS it builds for Apple Silicon and Intel
and joins them into one universal binary with `lipo`, adding both Rust targets with rustup first.

## What each platform needs

| Platform | Links libobs                           | Build needs                                                                    |
| -------- | -------------------------------------- | ------------------------------------------------------------------------------ |
| Windows  | Always (`src/obs/`, behind `cfg(obs)`) | The bundled libobs from `pnpm fetch:libobs`, and LLVM's libclang (both below). |
| macOS    | Always                                 | The bundled libobs from `pnpm fetch:libobs` on a Mac, and Xcode's toolchain.   |
| Linux    | Only with the `libobs` feature         | PipeWire's and libopus's development files. No libobs.                         |

The `libobs` feature on Linux is for developing the picture path there.

Every platform's build takes its WebRTC from str0m, built without its default features and with
`rust-crypto`, so its DTLS and SRTP are Rust alone and need neither OpenSSL nor a C toolchain for
crypto (see [the helper's connection](helper.md#its-connection)).

## The bundled libobs

On Windows and macOS the libobs is the build's own: `pnpm fetch:libobs` (`scripts/fetch-libobs.mjs`)
lays the OBS Project's release, pinned by version and SHA-256, out beside the helper's crate
(gitignored), and the helper's build script finds it there unless `LIBOBS_INCLUDE_DIR` and
`LIBOBS_LIB_DIR` name another. The fetch takes this machine's platform's, or the one `--windows` or
`--mac` names.

**Its files are exactly as the OBS Project signed them.** On Windows, anti-cheat systems whitelist
the injected game hook by that signature; on macOS, the app's signature leaves them alone, so the
OBS Project's stands, as it does in OBS Studio's own bundle. `scripts/check-libobs.mjs` fails a
package in which any of them is missing or differs from the fetched file, or which lacks a module
the helper loads (`WINDOWS_MODULES` and `MAC_MODULES` in the helper's `obs/startup.rs`, which the
script reads).

## Windows

bindgen reads libobs's headers through LLVM's `libclang.dll` (`winget install LLVM.LLVM`); set
`LIBCLANG_PATH` to LLVM's `bin` when it is not on the `PATH`, as CI does.

`native/libobs` holds, where the helper's build script finds them:

- `obs.dll` and the libraries it and the modules need;
- the eight modules the helper loads, the NVIDIA, Intel, and AMD encoders' among them, and
  `obs-filters` for its HDR tone mapping filter;
- their data, with the hook's files;
- headers from the same tag's source;
- `obs.lib`, written from `obs.dll`'s exports (MSVC's `lib` or LLVM's `llvm-dlltool`).

Beside it, in `native/`, go the three test programs the GPU encoder modules run as they load
(`obs-nvenc-test.exe`, `obs-qsv-test.exe`, `obs-amf-test.exe`): libobs looks for them beside the
executable that loaded it, which is the helper (`native/aspen-capture.exe` in development).

Then:

- The installer ships that directory as the `libobs` resource and the test programs beside the
  helper (`electron-builder.yml`), checked by `check-libobs.mjs` as electron-builder's `afterPack`
  hook. The fetch script keeps a list of its own of what to take from the release.
- The shell starts the helper with its libraries on the `PATH`, and names its modules and data in
  every request (`bundledWindowsLibobs` in `gameCapture.ts`).
- CI packages the Windows installer that way.

## macOS

The fetch mounts the release's dmg for each architecture, as Electron names them (`arm64`, `x64`),
so it runs on a Mac, and copies from its `OBS.app` with `ditto`, which keeps each file's signature
and symbolic links. `native/libobs-mac` holds:

- for each architecture, `PlugIns` with the modules the helper loads on macOS (`MAC_MODULES`, read
  from its `obs/startup.rs`), each a bundle holding its data too: `mac-capture`, `mac-videotoolbox`,
  `obs-x264`, and `obs-ffmpeg`;
- for each architecture, `Frameworks` with `libobs.framework`, its OpenGL graphics module, and every
  library of OBS's they load through their rpath (FFmpeg's, x264, mbedTLS, SRT, and RIST), followed
  until none is new;
- headers from the same tag's source, with SIMD Everywhere's at the version OBS's macOS dependencies
  pin, which the headers include on every compiler but MSVC.

Then:

- The helper links `libobs.framework` by its `@rpath` install name, and carries as its rpath
  `@executable_path/../Frameworks`, where the app has it, and `libobs-mac/<arch>/Frameworks` beside
  itself, where `native/aspen-capture` finds it in development; a debug build (`cargo test`,
  `cargo run`) also names the fetched directory itself.
- Each dmg carries its own architecture's OBS files laid out as OBS Studio's bundle has them, since
  OBS's modules find their libraries at `@executable_path/../Frameworks`: the helper in
  `Contents/MacOS`, OBS's libraries in `Contents/Frameworks`, and its modules in `Contents/PlugIns`
  (`mac.extraFiles` in `electron-builder.yml`). electron-builder is told not to sign them
  (`mac.signIgnore`), and the helper takes them under `disable-library-validation`
  (`build/entitlements.mac.plist`), since their signature is not the app's team's. Nor is it told to
  sign the app's own executable on its own: the bundle's signature, made last, signs it, and signing
  it first would fail while the helper beside it is unsigned, since `@electron/osx-sign` orders the
  files of one directory as the file system lists them. What it signs, it signs through
  `scripts/sign-mac.mjs` (`mac.sign`), which gives a signature of its own only to a file whose first
  bytes are a Mach-O or universal header, reached by its own path rather than through a link: the
  bundles and frameworks around everything else seal it, and osx-sign alone would sign every file
  that is not text, some several times over. `check-libobs.mjs` compares OBS's files with the
  fetched files as electron-builder's `afterPack` hook, and `check-libobs-signed.mjs` again as its
  `afterSign` hook, once it has signed what it signs.
- The shell names the modules' directory in every request (`bundledMacPlugins` in `gameCapture.ts`);
  each module bundle holds its own data.

## The `libobs` feature on Linux

With the `libobs` feature, the helper needs libobs's development files, which `pkg-config` finds. It
loads the installed OBS Studio's modules, from whichever of its layouts the release has
(`LINUX_MODULE_LAYOUTS` in `build.rs`): OBS Studio 33.0.3 keeps them in `<libdir>/obs-modules/core`
with their data in `share/obs/obs-modules/core`, 32.2.2 in `<libdir>/obs-plugins` and
`share/obs/obs-plugins`. libobs draws through OpenGL on the session's display, Wayland's when
`WAYLAND_DISPLAY` names one and X11's otherwise, so a check without a desktop of its own runs the
helper under a nested compositor.
