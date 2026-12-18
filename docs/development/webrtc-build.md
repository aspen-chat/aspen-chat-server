# Building WebRTC for the call engine

The call engine (`voice_client`) runs on Google's WebRTC library in the mobile apps and in the GPUI
client's desktop build, built from Google's source at one pinned milestone with
`scripts/webrtc_build.py`, which drives Google's own build tools. Nothing links a prebuilt package:
what parses media from the network is source we chose, moved to a newer milestone on our own
schedule.

| What                 | Where                                                                      |
| -------------------- | -------------------------------------------------------------------------- |
| The pinned milestone | `WEBRTC_BRANCH` and `WEBRTC_MILESTONE` in `scripts/webrtc_build.py`        |
| iOS                  | Built on a Mac: `WebRTC.xcframework`, device arm64 and simulator arm64     |
| Android              | Built on Linux: `libwebrtc.aar`, `arm64-v8a`, `armeabi-v7a`, and `x86_64`  |
| The Linux desktop    | Built on Linux: `linux-x64/`, a static library, its headers, and its flags |
| The macOS desktop    | Built on a Mac: `macos-arm64/`, as Linux's, with the SDK's objects apart   |
| The checkout         | `~/webrtc-build` (`--root`), 30 GB and more, beside Google's `depot_tools` |
| The artifact         | `target/webrtc/` (`--out`)                                                 |

```
scripts/webrtc_build.py checkout          fetch, or move the checkout to the pinned branch
scripts/webrtc_build.py build --jobs 3    build this machine's phone platform
scripts/webrtc_build.py build --platform linux
                                          build the Linux desktop library
scripts/webrtc_build.py build --platform macos --jobs 3
                                          build the macOS desktop library (on a Mac)
scripts/webrtc_build.py package           pack the Android archive again from the last build
scripts/webrtc_build.py package --platform linux|macos
                                          pack a desktop library again from the last build
scripts/webrtc_build.py notices --platform linux|macos
                                          write the licences of a desktop library packaged already
scripts/webrtc_build.py status [--platform linux|macos]
```

A first `checkout` fetches the source and its dependency tree without history (about 25 minutes and
30 GB on a home connection); a later one, after the pin moves, fetches the new branch alone. Keep
the checkout between builds.

`--jobs` caps the compile jobs at once. Google's build runs one per core, and each heavy C++ file
takes up to 1.5 GB while it compiles, so a machine with 8 GB builds at 3: on an 8 GB M1 Mac both iOS
slices build in about 17 minutes that way, with free memory at the floor but swap left as it was. A
16 GB machine needs no cap.

## The Linux desktop library

`--platform linux` builds from the Android checkout, whose dependency tree holds the Linux host's as
well (its `.gclient` names `unix` beside `android`), in `src/out_linux`, with `LINUX_GN_ARGS`: a
release build without tests, tools, protobuf, or WebRTC's own Rust (whose standard library would
collide with the GPUI client's), with RTTI, and otherwise Google's configuration: Chromium's clang,
Debian's sysroot, and Chromium's libc++ in its own namespace (`std::__Cr`). It takes about a minute
and a half on 24 jobs here. `target/webrtc/linux-x64/` then holds:

- `lib/libwebrtc.a`: the library, with the objects of what a static library leaves to the executable
  added (`LINUX_OBJECT_DIRS`): libc++ and its ABI library, and the test audio device module whose
  tone the GPUI client's checks speak with. They are appended, never put in place of a member of the
  same name, since an archive names members by base name alone and libc++'s `random.o` would replace
  WebRTC's.
- `include/`: the headers of the directories in `LINUX_HEADER_DIRS`, libc++'s among them.
- `build.json`: the milestone, the GN arguments, and the definitions, include directories, and flags
  `gn desc` gives for `//pc:peer_connection`, and as `captureDefines` the definitions the camera and
  screen capture modules (`CAPTURE_MODULES`) are compiled with beyond those (PipeWire's, GIO's, and
  X11's). A header read with other definitions lays its classes out differently, so whatever
  compiles against the library takes its definitions from here.
- `notices.json`: the licence of WebRTC and of every library built into it, which the GPUI client's
  build lists on its Open Source Attributions page. They are what WebRTC's own licence generator
  (`tools_webrtc/libs/generate_licenses.py`) gives for the targets, which names some the build only
  runs or might have linked (nasm, protobuf), and `FURTHER_NOTICES`, what it leaves out: code
  vendored inside a library it names, and PipeWire's headers. `write_notices` holds the list to the
  library: the archive must be this build's objects, byte for byte, and each third-party directory
  an object lies in or was compiled from a file of, by the build's own record of what it read, must
  be named, so a library a new milestone brings fails the packaging until its licence is listed.
  `package` writes it, and `notices` alone, without a build, for a library packaged before from the
  build still in the checkout.

The GPUI client's `aspen_client_webrtc` crate compiles its C shim against these with the system's
clang and links the archive (`client/docs/architecture/gpui-client.md`, Calls). The shim speaks C to
Rust, so nothing of libstdc++ is linked beside the archive's libc++. The archive leaves some system
libraries to the executable: X11, GIO and GLib (the screen portal's D-Bus), and GBM and DRM (a
shared screen's DMA-BUF frames), which the crate links, and PipeWire, which WebRTC loads itself when
a screen is shared. The shim reads GIO's headers, found by `pkg-config`, since the screen capturer's
are declared over its types.

## The macOS desktop library

`--platform macos` builds on a Mac from the iOS checkout, whose dependency tree holds macOS's as
well (`fetch webrtc_ios` writes `mac` beside `ios` in its `.gclient`), in `src/out_mac`, with
`MACOS_GN_ARGS`: Linux's choices (`DESKTOP_GN_ARGS`) for Apple silicon (`arm64`) and the oldest
macOS the GPUI client's bundle asks for (`mac_deployment_target`, `MINIMUM_MACOS` in
`client/gpui/desktop/macos/bundle.py`), with linker warnings not fatal, as on iOS. It takes about
six and a half minutes at three jobs on an 8 GB M1. Beyond what Linux's holds, it builds three
targets of WebRTC's Objective-C SDK: VideoToolbox's H.264 encoder and decoder factories
(`sdk:videotoolbox_objc`), the AVFoundation camera capturer (`sdk:videocapture_objc`), since
WebRTC's capture module has no camera on macOS, and the native API that makes their factories and
frames C++ ones (`sdk:native_api`). `target/webrtc/macos-arm64/` then holds what Linux's does, and:

- `lib/libwebrtc_objc.a`: every object of the SDK (`//sdk:` targets), both those the library depends
  on and those added, an archive linked whole. The SDK extends its own classes and Foundation's with
  Objective-C categories, which define no symbol anything refers to, so a linker leaves them out of
  an executable unless their archive is linked whole, and a method they add fails at run time as an
  unrecognized selector. The library's own copies stay in `libwebrtc.a`, never taken, since the
  whole archive defines everything they do; the packaging refuses a `libwebrtc.a` holding a category
  the whole archive lacks (`check_categories`, by `llvm-nm`).
- `build.json`'s `wholeArchives` (`["webrtc_objc"]`), the archives linked whole, and `frameworks`
  and `weakFrameworks`, the system frameworks the library links. ScreenCaptureKit is weak, since
  macOS 12 lacks it and WebRTC asks for it as it runs.

The crate links `libwebrtc_objc.a` with `static:+whole-archive`, and compiles the shim's macOS half
(`client/gpui/webrtc/shim/mac.mm`) as Objective-C++ with ARC.

## In continuous integration

`.github/workflows/ci.yml` builds the phones' artifacts in a job per platform, `webrtc-android` on
`ubuntu-24.04` and `webrtc-ios` on `macos-26`, which the Android and iOS jobs wait for and take them
from as the artifacts `webrtc-android` (`libwebrtc.aar`) and `webrtc-ios` (`WebRTC.xcframework` as
`webrtc-ios.tar.gz`, since an artifact keeps no file modes), the Linux desktop library in
`webrtc-linux` on `ubuntu-24.04` (`linux-x64/` as `webrtc-linux.tar.gz`), which the GPUI client's
Linux packages (`gpui-linux-packages`) are built with, and the macOS desktop library in
`webrtc-macos` on `macos-26` (`macos-arm64/` as `webrtc-macos.tar.gz`), which no job takes yet. The
GPUI client's lint and test jobs build without WebRTC, on Linux as on macOS. Each job first fetches
the build from Aspen's own store of them (`.github/actions/webrtc-cache`): the Cloudflare R2 bucket
`aspen-webrtc`, which anyone reads at `https://webrtc-cache.aspen-chat.com/`, keyed
`webrtc/<platform>/<WEBRTC_BRANCH>-<hash of this script and its patches>/<file>`. A fetch takes
seconds; only a key the store lacks is built, which happens when the pin, the script, or a patch has
changed. What `main` builds, `webrtc-publish` stores, the one job holding the bucket's write
credentials, through the `r2-webrtc-cache` environment, which only `main` may use. A pull request,
from a fork too, reads the store and never writes it. The store is kept outside the Actions cache,
whose 10 GB the Rust caches share and which evicts what has gone unused. The checkout is never
stored:

| Platform | Runner                                                    | The checkout                                                                                                                                 | The build                                                                         |
| -------- | --------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------- |
| Android  | 4 cores, 16 GB, root disk ~20 GB free, `/mnt` ~66 GB free | 40 GB without history, 1.4 GB of `depot_tools`, 2 GB of output: on `/mnt` (`--root /mnt/webrtc-build`), after a check that it has 50 GB free | 4.7 minutes on 32 cores here; the runner's four are allowed 150 for the whole job |
| Linux    | as Android's                                              | The Android checkout, fetched again in the job, on `/mnt` likewise                                                                           | a minute and a half on 24 jobs here; 150 for the job                              |
| iOS      | 3 cores (M1), 7 GB, ~170 GB free                          | About 30 GB, in `~/webrtc-build`                                                                                                             | `--jobs 3`, as on an 8 GB M1 (about 17 minutes); 150 for the job                  |
| macOS    | 3 cores (M1), 7 GB, ~170 GB free                          | The iOS checkout, fetched again in the job                                                                                                   | `--jobs 3`, as on an 8 GB M1 (about 7 minutes); 150 for the job                   |

A pull request that moves the pin builds on its own runners on every run; the first run on `main`
after it merges builds once more and stores the result, and every run after fetches it.

## What we change in Google's source

`scripts/webrtc_patches/` holds our changes to the source, each a unified diff against the pinned
milestone with the reason at its head, applied to the checkout after every sync and before every
build (`PATCHES` in the script; one already applied is left alone). The store's keys hash them with
the script, so a change rebuilds both artifacts.

- `android-audio-record-factory.patch`: `JavaAudioDeviceModule.Builder.setAudioRecordFactory`, which
  makes the `AudioRecord` the module records from in place of one of its own audio source. A WebRTC
  factory has one audio capture for every connection it makes, so a share's sound on Android is the
  capture of a second factory, and what it records is what other apps play
  (`AudioPlaybackCaptureConfiguration`), which only an `AudioRecord.Builder` can be configured for
  and the module's own `AudioRecord` never is (`client/docs/architecture/android-builds.md`, Sharing
  the screen).

## Moving the pin

A milestone is a `branch-heads/N` branch of Google's repository, N being the Chromium branch of that
milestone: `webrtc_branch` in `https://chromiumdash.appspot.com/fetch_milestones?mstone=M`. Change
the two constants, read Google's release notes for every milestone crossed, run `checkout` and
`build` on both platforms (rewriting any patch that no longer applies), and run the call engine's
device checks before the apps take the new artifacts.

## What the script does to Google's tools

- On Android, it packs the archive again after Google's `build_aar.py` (`package` does this step
  alone), adding the Java classes that archive leaves out. The Java API's native methods are
  declared on classes jni_zero generates: `org.webrtc.*Jni`, one per class with natives, and `J.N`,
  the one class whose natives the library exports under hashed names. Google's `dist_jar` takes its
  direct dependencies alone, so the `*Jni` classes are left out of `classes.jar`, and `J.N` is
  generated for each application that links the library (`jni_zero.py generate-final`, which the
  build runs for Google's own example apps and no one else), so an app linking the archive as it
  comes fails on its first native method with `NoClassDefFoundError`. The script takes the `*Jni`
  classes from the jars the build compiled them into, runs the generator for `J.N` with the command
  the build wrote for the library's own registration target (whose flags must be the build's, since
  the library exports what they say), compiles it against the archive's classes with the checkout's
  JDK, and adds both to `classes.jar`. Its scratch files are `target/webrtc/android-jni/`.

- It puts `depot_tools`' own Python first on the path. macOS's `/usr/bin/python3` is a shim that
  resolves through Xcode's developer directory, and the Chromium toolchain's linker driver runs
  `python3` with that directory pointed at a linked SDK, where the shim fails to find anything.
- With `--jobs`, the iOS build script is edited for the one build and restored after: it runs
  Google's build driver, `siso`, with no way to say how many jobs, and the cap is `-local_jobs`. The
  Android script takes the switch itself.
- Every build starts from nothing. Build state kept between builds names the Xcode SDK it was made
  with, and an Xcode update between builds removes that SDK.
- On iOS and macOS, linker warnings are not fatal. The build's host tools are linked with clang's
  default library path `/usr/local/lib` among the search paths, which the macOS SDK does not have;
  lld warns of the missing directory, which nothing needs.
