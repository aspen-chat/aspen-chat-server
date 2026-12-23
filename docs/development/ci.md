# Continuous integration

What each workflow in `.github/workflows/` runs, and how a workflow pins what it uses. How each
build reaches people is in [Distribution](distribution.md).

## `ci.yml`

`.github/workflows/ci.yml` runs on every push to `main`, every pull request, and every `client-v*`
tag, from which it also publishes the signed Windows installer and its update feed
(`publish-windows`) and the Flatpak to Aspen's Flatpak repository (`publish-flatpak`;
[Desktop updates](../../client/docs/architecture/desktop-updates.md)). A tag `v*` runs the whole
workflow and then publishes the two Ultra Lite packages and their `SHA256SUMS` as the tag's GitHub
release (`release`).

### The server

- `cargo fmt --check`, `cargo clippy -- -D warnings` (clippy warnings fail the build), and the
  workspace tests on x86-64, against a migrated PostgreSQL, with the fonts SVG previews' text is
  drawn in built once from the client's packages (`svg-fonts`) for them, the smoke checks, and Ultra
  Lite's packages.
- Before those tests, every migration applied one at a time and reverted one at a time, each down
  checked to leave the schema as it was before its up (`scripts/check_migrations.py`;
  [Checks](checks.md#migrations)), and `server/schema/src/schema.rs` compared with what
  `diesel print-schema` makes of the migrated database, by the Diesel CLI the job pins to the
  workspace's Diesel release.
- The debug servers, built once in a job of their own (`servers`), which writes the API, event, and
  signalling schemas the client, Android, Windows, macOS, iOS, and Flatpak jobs wait for, and which
  every job that runs those servers unpacks (`.github/actions/debug-servers`) rather than building
  them again.
- The workspace's tests, in the dev profile, in a `debian:bookworm` container on GitHub's arm64
  runner, against a migrated PostgreSQL too.
- The baseline build script on x86-64 for both architectures, and `scripts/smoke_servers.py` against
  both builds, the ARM one on an arm64 runner, each kept as an artifact
  ([Builds for other machines](builds-for-other-machines.md)).
- `scripts/check_permissions.py`, `scripts/check_nats_memory.py` with `scripts/check_mana.py` and
  `scripts/check_nats_cluster.py`, and `scripts/check_calls.py` run against the debug servers, each
  on a runner of its own, the first split across three (`--shard`) and building and installing the
  example plugins, the last calling between Chromium and Firefox through Playwright
  ([Checks](checks.md)).
- `scripts/dev_federation.py up --start-services`, `check`, and `scripts/dev_push.py` against the
  debug servers.
- Ultra Lite's debug build run through the permissions and calls checks too (`--ul`), and through
  `scripts/smoke_servers.py`, `scripts/check_mana.py`, and `scripts/check_ul_export.py` in a job of
  their own, with the bundled PostgreSQL built once (`ul-postgres`) and unpacked where
  `package_ul.py` builds it (`.github/actions/ul-postgres`).
- Ultra Lite packaged for both architectures from the baseline builds and the built web client
  (`web-client`), each package run through `scripts/check_ul.py` on a runner of its architecture and
  kept as an artifact.
- Both images built, each server started in its own.
- `scripts/check_lockstep.py` (`lockstep`): every place that must say what another does, the rules
  its docstring lists.
- The AWS configuration's `tofu test`.

### Plugins

- The example plugins' format, lints, tests, and builds for `wasm32-wasip2` (`plugins/word_filter`,
  `plugins/forum`, `plugins/calendar`, and `plugins/blackjack`, each a workspace of its own), whose
  copies of `views/bridge.js` must be the same.

### The client and the apps

- The client's format (`pnpm format:check`), typecheck, lint, and tests, with its browser tests on
  Chromium (a desktop and a phone) split across six runners. Its unit tests run the vectors in
  `spec/` that the GPUI client's tests run too: `spec/store/` with `spec/store_templates.json`,
  `spec/markup/`, and `spec/spoiler_vectors.json`.
- The GPUI client (`client/gpui`, `gpui-client`), a workspace of its own: `cargo fmt --check`,
  `cargo clippy -- -D warnings` on Linux and for `wasm32-unknown-unknown` (every crate but
  `aspen-desktop` and the browser helper `aspen-browser`, without the tests, whose dependencies do
  not build there), and its tests, then each fork's tests from the fork's own directory with the
  client's lockfile copied in (`client/gpui/forks/README.md`), gpui-component's over a checkout of
  gpui-kit (`client/gpui/forks/kit-tests.sh`), fetched at the commit `forks/gpui-kit.commit` names
  and cached by it, and `gpui_renderer_wgpu`'s text system linted without its renderer, as the Apple
  platform builds it, since no job builds the client for iOS. Its API crate is generated from the
  `openapi.yaml` the `servers` job writes; its core is built from the emoji picker's data, and its
  tests and text checks draw from the faces the TypeScript client ships, as the desktop app does on
  Linux: the Fontsource packages, which `pnpm install --ignore-scripts` lays out in `client/`, and
  the emoji face in `client/packages/app/fonts/noto-color-emoji/`. GPUI's Linux platform needs
  fontconfig, FreeType, and xkbcommon with its X11 half, and its text checks draw what those faces
  leave to the system from the Noto faces (`fonts-noto-core`, `fonts-noto-cjk`,
  `fonts-noto-color-emoji`) and DejaVu Sans, and its spell checker's tests load Enchant and
  Hunspell, all of which the job installs with apt. The text checks' comparison with Chromium's
  pixels (`client/gpui/scripts/text_pixels.mjs`) is not run: GPUI's offscreen renderer needs a
  Vulkan adapter, which a runner has only through Mesa's software one, and it has not been run
  there. The browser helper links CEF: its build downloads CEF's binary distribution into
  `CEF_PATH`, which the job caches by the `cef` release `client/gpui/browser/Cargo.toml` pins, and
  builds CEF's C++ wrapper with CMake and Ninja; apt installs Ninja and the libraries `libcef.so`
  links, and the job lets unprivileged processes make user namespaces
  (`kernel.apparmor_restrict_unprivileged_userns=0`), which Ubuntu 24.04 forbids and Chromium's
  sandbox, under which the helper's tests run, needs. The desktop app's build script lists the
  crates of the capture helper it ships from that helper's own workspace, offline, so the job
  fetches that workspace's crates first (`cargo fetch --locked`).
- The GPUI client's Linux packages (`gpui-linux-packages`): `client/gpui/desktop/linux/package.py`
  builds the desktop app and its helpers in release, with calls, in the Debian 12 image of
  `client/gpui/desktop/linux/Dockerfile` (with the WebRTC library `webrtc-linux` made, and
  `ASPEN_WEBRTC_REQUIRED` set, so a build without it fails), makes a `.deb` and an `.rpm` in that
  image, and makes a Flatpak bundle on the runner with flatpak-builder, on the runtime and base app
  the Electron app's Flatpak uses, the base app at the commit `sources.json` pins. Then
  `client/gpui/desktop/linux/check.py` checks each package's files, desktop entry, metadata, and
  attributions, installs the `.deb` and `.rpm` in Debian, Ubuntu, and Fedora containers, where the
  app must start with every library found, and runs the Flatpak with no display, sound, or network,
  then the browser helper's frame tests against the helper inside it, with the network. The packages
  are kept as an artifact, unsigned ([Distribution](distribution.md)). Its Rust cache is the release
  build's target directory, `client/gpui/targets/packaging/debian12`.
- The GPUI client for macOS (`gpui-macos`), on `macos-26`: `cargo clippy -- -D warnings` and its
  library, binary, and integration tests (its text checks among them), built without debug
  information to fit a Mac runner's disk; the doc tests are `gpui-client`'s, and the drivers are
  linted, not linked. Then the macOS platform fork's tests (`gpui_platform_macos`, which open real
  windows), AccessKit's macOS adapter fork's (`accesskit_macos`), and the Apple fork's of how Core
  Text paints colour fonts (`gpui_platform_apple`'s `colr`), the app bundle
  `client/gpui/desktop/macos/bundle.py` assembles, unsigned, with the capture helper and the OBS
  Studio release `fetch-libobs.mjs --mac` fetches, which fails when the app inside cannot read every
  fallback face from the bundle (`--fonts`), when a file of OBS's in it is not the one fetched, or
  when the helper inside, asked quietly, lists no ScreenCaptureKit capture from it, the app's text
  checks again with `ASPEN_FONTS` naming the bundle's faces, so they draw with what the bundle
  ships, and the browser helper's frame tests against the helper inside it (`ASPEN_BROWSER`), since
  CEF on macOS loads its framework and helper apps from an app bundle's layout. Every build there
  compiles its Metal shaders at run time, as the gpui-component fork's dev-dependencies ask, the
  bundle's too, so the job needs no Metal Toolchain, which Xcode leaves to a download of its own.
- The GPUI client's Android APK (`gpui-android`), built by `client/gpui/android/build.py` for
  `x86_64` and `arm64-v8a` without debug information, with the NDK that script names (installed by
  the runner's `sdkmanager`) and cargo-ndk, and kept as an artifact. It is the only build of the
  Android platform fork for Android, since `aspen-android` is empty on Linux.
- Google's WebRTC built from source for Android and the GPUI client's Linux desktop on
  `ubuntu-24.04` and for iOS and the GPUI client's macOS desktop on `macos-26` by
  `scripts/webrtc_build.py` at the milestone it pins, in a job per platform (`webrtc-android`,
  `webrtc-linux`, `webrtc-ios`, `webrtc-macos`), which the Android, iOS, and GPUI Linux packages'
  jobs wait for, each fetched from Aspen's store of them in R2 (`aspen-webrtc`), keyed by that
  milestone and the script's text, built only when the store lacks it, stored by `webrtc-publish`
  from `main` alone, and kept as artifacts ([WebRTC builds](webrtc-build.md)). No job takes the
  macOS library yet; the GPUI client's lint and test jobs build without WebRTC, and only its Linux
  packages are built with it.
- The call engine (`voice_client/`) built on them for every target the apps ship by the two
  `call_engine.py` scripts, its Kotlin bindings checked on the JVM
  (`voice_client/bindings-check/kotlin.sh`) and its Swift bindings on the Mac (`swift.sh`).
- The Android app's build with the engine in, its unit tests, the APK checked to carry the engine
  and WebRTC for each ABI and kept as an artifact, and its device tests on an emulator
  ([Android builds](../../client/docs/architecture/android-builds.md)).
- The engine proved in a call on an emulator against a deployment of its own, run on the debug
  servers (`scripts/check_mobile_call.py --platform android`, in `android-call`), while the iOS half
  of that check needs Docker beside the simulator and is run from a development machine.
- The desktop app's Flatpak, built with `package:flatpak`, installed, and its capture helper asked
  what it can capture inside the sandbox.
- On macOS, the capture helper's lints and tests, the iOS app built for the simulator with the
  engine in and the extension's Web Push check, and on a pull request an unsigned dmg, while `main`
  builds signed dmgs, sent to Apple's notary service without waiting, and an App Store build for
  TestFlight from the `apple-signing` environment
  ([Apple builds](../../client/docs/architecture/apple-builds.md)).

### Runners and caches

Lints, tests, and checks run on runners of their own, so a run takes about as long as its longest
job, and Rust caches, and the bundled PostgreSQL's build, are saved from `main` alone: the
repository's caches share 10 GB, and every pull request reads `main`'s. Every job runs the toolchain
`rust-toolchain.toml` pins (`scripts/check_lockstep.py rust-toolchain` refuses a build that names
another), which lists the `wasm32-wasip2` target the example plugins need, so rustup installs both
wherever the repository is built. The GPUI client builds with the newer toolchain
`client/gpui/rust-toolchain.toml` pins, with `wasm32-unknown-unknown`, which
`rustup toolchain install` reads in that directory; its job's Rust cache asks rustc its version from
there too, so rustup does not install the servers' toolchain beside it.

## Other workflows

- `.github/workflows/images.yml` publishes both images to the GitHub Container Registry
  (`ghcr.io/aspen-chat/aspen-api` and `aspen-voice`) for x86-64 and 64-bit ARM, each built on a
  runner of its architecture: every push to `main` as `main` and its commit's first twelve
  characters, and every tag `v*` as itself. The AWS configuration runs them by tag. Their layers are
  kept between runs in the same registry (`aspen-image-cache`, a tag per architecture), which CI's
  `images` job reads, never in the Actions cache.
- `.github/workflows/emoji-font.yml` runs every week: when `googlefonts/noto-emoji` has changed its
  fonts, it rebuilds the client's bundled emoji fonts with `client/scripts/noto_emoji.py update` and
  opens a pull request (see [Fonts](../../client/docs/architecture/fonts.md)). Its pull requests
  start CI only when the repository has an `EMOJI_FONT_TOKEN` secret; the workflow file says why.
- `.github/workflows/notarized-dmg.yml` runs every half hour: once Apple's notary service has
  accepted the newest dmgs `main` built, it staples their tickets and keeps them as an artifact
  ([Apple builds](../../client/docs/architecture/apple-builds.md)).

## Pinning actions and versions

The version of every action a workflow uses (`uses: actions/checkout@v7`), and of anything else a
workflow pins (a runner image, a Node.js or Java release), is looked up when it is written or
changed, never recalled: `gh api repos/<owner>/<action>/releases/latest --jq .tag_name` names the
newest release, and `runs.using` in that tag's `action.yml` the Node.js it runs on. Actions release
majors several times a year and GitHub retires the Node.js runtimes under the old ones, so a version
written from memory is usually behind and soon warns on every run. Read the release notes of each
major version a bump crosses for what it breaks, and prefer a step the repository's own scripts can
do to an action that has stopped being released.

An action from anyone but GitHub (not under `actions/`) is pinned by the commit its release tag
names (`scripts/check_lockstep.py pinned-actions` refuses one that is not), with the tag beside it
as a comment (`uses: pnpm/action-setup@<commit> # v6.1.0`), since its owner can move a tag to other
code that then runs with the job's secrets: `gh api repos/<owner>/<action>/git/ref/tags/<tag>` names
the commit, or an annotated tag to follow to it with `git/tags/<sha>`.
