# Distributing Aspen

How each build of Aspen reaches people and stays up to date. Most of this is a plan: the **Built**
column of each table, and [What exists](#what-exists), say what is in the tree today. Change this
file when a decision changes or a part of it is built.

Aspen is published by **Bitcrafters LLC**, which signs the builds, holds the repository signing key,
owns the domain the files are served from, and runs the push relay (`spec/push.md`).

## The rule

Each platform updates Aspen through its own mechanism wherever it has one. Where Aspen updates
itself, people can turn that off, and once it is off the app never contacts the update server.

## Channels

Every channel has a **stable** and a **beta** track. A beta is a release candidate of the next
stable version, published to the same places under the names below.

### Linux desktop

The Linux builds never update themselves.

| Build                  | How it updates                                                                                                                                                                  | Beta              | Built                           |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------- | ------------------------------- |
| `.deb` and `.rpm`      | Installing one adds Aspen's signed APT or DNF repository, as Chrome's packages do, unless `/etc/default/aspen` says not to; the operating system's updates then carry new ones. | a `beta` suite    | `.deb` only, with no repository |
| `aspen-bin` on the AUR | The AUR helper, from a package Aspen maintains.                                                                                                                                 | `aspen-beta-bin`  | no                              |
| Flatpak                | `flatpak update`, from Aspen's own GPG-signed repository, added with a `.flatpakrepo` file or installed with a `.flatpakref`.                                                   | the `beta` branch | all of it, x86_64 only          |
| `.tar.gz`              | It does not; a person downloads the next one.                                                                                                                                   | a beta archive    | no                              |

The Flatpak's runtime comes from Flathub; Aspen itself is not published there. Its repository keeps
each branch's 10 newest commits, so `flatpak update --commit=` can go back to any of them
(`client/docs/architecture/desktop-updates.md`).

### Windows

| Build                 | How it updates                                              | Beta               | Built               |
| --------------------- | ----------------------------------------------------------- | ------------------ | ------------------- |
| Signed NSIS installer | [Aspen's updater](#aspens-updater), from Aspen's own site.  | the `beta` feed    | all of it, x64 only |
| winget                | `winget upgrade`; the listing points at the same installer. | a separate listing | no                  |

An MSI is made only if businesses ask for one. Releasing it, the downloads site, and its updater are
in `client/docs/architecture/desktop-updates.md`.

### macOS

| Build                      | How it updates                                                                  | Beta            | Built                        |
| -------------------------- | ------------------------------------------------------------------------------- | --------------- | ---------------------------- |
| Developer ID notarized dmg | [Aspen's updater](#aspens-updater).                                             | the `beta` feed | signed, notarized dmgs in CI |
| Homebrew cask              | The app itself: the cask is marked `auto_updates`, so Homebrew leaves it alone. | `aspen@beta`    | no                           |

electron-updater installs from a `zip` on macOS, so the mac target gains one beside each dmg. A Mac
App Store build may be added later; none is planned now.

### Android

| Build                              | How it updates                                                                                              | Beta                        | Built                                       |
| ---------------------------------- | ----------------------------------------------------------------------------------------------------------- | --------------------------- | ------------------------------------------- |
| Google Play                        | Play. Push through Firebase and Bitcrafters' relay.                                                         | the open testing track      | an unsigned APK in CI (`android-builds.md`) |
| F-Droid, without Google's services | F-Droid, from its main repository and from Aspen's own on R2. Push through UnifiedPush. Built reproducibly. | Aspen's own repository only | no                                          |

The two need build flavours, `play` and `foss`, the second without Firebase. Release signing keys
come once Aspen's Google Play Console account is set up.

### iOS

The App Store, with TestFlight for the beta, once what [The stores](#the-stores) lists is built.

### The GPUI client's browser

The GPUI desktop client (`client/gpui`, not yet published) shows players and plugins' views through
its browser helper, `aspen-browser`, which links CEF (`client/docs/architecture/gpui-client.md`, The
browser). Each desktop build ships the helper beside the app's executable with CEF's files beside
the helper, in the layout CEF's binary distribution has: on Linux `libcef.so`, the `.pak` files,
`icudtl.dat`, `v8_context_snapshot.bin`, `libvk_swiftshader.so` with its ICD, `libvulkan.so.1`, and
`locales/` (the helper finds `libcef.so` through its run path, `$ORIGIN`), and `chrome-sandbox`
set-uid root where unprivileged user namespaces are off, or the helper cannot run sandboxed; on
Windows the same files as DLLs beside the executables; on macOS the helper as an app bundle of its
own inside the app's, `Contents/Frameworks/aspen-browser.app`, with
`Chromium Embedded Framework.framework` and CEF's helper apps (`aspen-browser Helper.app` and its
`(GPU)`, `(Renderer)`, `(Plugin)`, and `(Alerts)` variants) in its own `Contents/Frameworks`, which
`client/gpui/desktop/macos/bundle.py` lays out and signs. CEF's framework needs macOS 13, so on
macOS 12 the helper does not start and the app shows its pages' notice instead. CEF's standard build
is shipped, which plays no H.264. Chromium's notices, CEF's `CREDITS.html`, ship as
`LICENSES.chromium.html`, the name the attributions page gives them, beside the app's executable on
Linux and in `Contents/Resources` on macOS.

### The GPUI client's capture helper

The GPUI desktop client's Linux and macOS builds ship the Electron shell's capture helper,
`aspen-capture` (`client/packages/desktop/native/capture`, built in its own workspace as
`pnpm build:native` builds it), beside the app's executable, where the app looks for it
(`client/docs/architecture/gpui-client.md`, Calls). On Linux it links PipeWire and libopus and no
libobs; without it the app shares screens without a game's sound. The Linux packages carry it. The
macOS bundle carries it in `Contents/MacOS`, built for the Mac's own architecture, with OBS Studio's
release for that architecture (`fetch-libobs.mjs --mac`) laid out as the Electron app's dmg has it,
its libraries in `Contents/Frameworks` and its modules in `Contents/PlugIns`, unsigned again and
checked byte for byte (`client/gpui/desktop/macos/bundle.py`); a release of it must offer the
sources of the copyleft libraries it ships, x264 and FFmpeg among them, as the dmgs' must. The
attributions page lists the helper's crates (`client/gpui/desktop/helpers.json` names each helper a
build ships, which the packaging and the attributions both read).

### The GPUI client's fonts

On Linux, FreeBSD, and macOS the GPUI desktop client falls back to the faces the TypeScript client
ships, read from their files (`client/docs/architecture/gpui-client.md`, The fonts), and does not
start without them. A Linux build ships them in `fonts/` beside the app's executable, and the macOS
bundle in `Contents/Resources/fonts`, where its signature seals them as resources: the Fontsource
packages `client/packages/app/fallbackFonts.json` names, and Noto Sans, laid out as
`client/packages/app/node_modules` holds them (`fonts/@fontsource-variable/noto-sans/index.css` and
its `files/`), and `client/packages/app/fonts/noto-color-emoji/` as `fonts/noto-color-emoji/`. The
app reads each package's stylesheets and `files/*.woff2` and the emoji build's `manifest.json` and
COLRv1 WOFF2; each `LICENSE` ships with them. `ASPEN_FONTS` names another directory laid out the
same way, and without one an app outside a package reads them from the checkout it was built from.
`client/gpui/desktop/fallback_fonts.py` copies what the build attributes, for both `package.py` and
`bundle.py`, and then asks the packaged app to read them (`--fonts`), which fails the packaging when
the app would load a face the package lacks or would read them from anywhere else. CI's macOS job
runs the app's text checks again with `ASPEN_FONTS` naming the bundle's, so they draw with the faces
the bundle ships. The attributions page lists them, with their OFL-1.1 licence, in every build that
draws them: the app and its build script read the one decision (`draws_fallback_fonts` in
`client/gpui/attributions/src/lib.rs`), and the app's text checks hold it to the platform's text
system.

### The GPUI client's Linux packages

`client/gpui/desktop/linux/package.py` makes the GPUI desktop client's Linux packages, x86_64 only,
and `check.py` beside it checks them; CI builds and checks both on every run (`ci.yml`'s
`gpui-linux-packages`) and keeps them as an artifact. Nothing is signed or published yet: no tag
releases them and no repository holds them.

| Package                                     | Installs                                                                                                                                                                                                         |
| ------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `aspen-gpui` `.deb`                         | `/opt/aspen-gpui`, `/usr/bin/aspen-gpui`, the desktop entry, the AppStream metadata, and the icons; its dependencies are `dpkg-shlibdeps`'s, from the binaries, and it recommends Enchant, which checks spelling |
| `aspen-gpui` `.rpm`                         | the same files; its dependencies are rpmbuild's, from the binaries' sonames, and it recommends Enchant                                                                                                           |
| `com.aspen_chat.client.gpui` Flatpak bundle | `/app/aspen-gpui`, from the Electron app's runtime and base app (`desktop/linux/com.aspen_chat.client.gpui.yml`)                                                                                                 |

Each installs beside the Electron app without clashing: its own names, directory, desktop entry
(`aspen-gpui.desktop`, `com.aspen_chat.client.gpui.desktop` in the Flatpak), and icon name. The
desktop entry and the AppStream metadata are made from the Electron app's
(`client/packages/desktop/flatpak/`), with the GPUI client's name, id, and executable, so the two
apps describe Aspen alike. The entry claims `aspen://` (`MimeType=x-scheme-handler/aspen;`); the app
never claims it at run time. `/opt/aspen-gpui` holds the executable, the helpers
([browser](#the-gpui-clients-browser) and [capture](#the-gpui-clients-capture-helper)), CEF's files,
Chromium's notices, and the [fonts](#the-gpui-clients-fonts). OpenH264 is never shipped.

The binaries are built in a Debian 12 container (`desktop/linux/Dockerfile`, with clang and lld from
apt.llvm.org for the WebRTC library's C++), so they need glibc 2.36 and run on Debian 12, Ubuntu
24.04, Fedora 37, and newer, the same floor as the servers' baseline builds
(`scripts/baseline_build.py`). `check.py` installs the `.deb` on Debian 12 and 13 and Ubuntu 24.04
and the `.rpm` on Fedora 43, each in a throwaway container, where the app must start with every
library found. The binaries and CEF's libraries ship without their symbols and debug information, as
Debian's `dh_strip` leaves a package. A package build needs the WebRTC library (`ASPEN_WEBRTC_DIR`,
built by CI's `webrtc-linux`); one without it fails rather than build an app without calls.

The `.deb` and `.rpm` make `chrome-sandbox` set-uid root only where the kernel gives unprivileged
processes no user namespaces, and install an AppArmor profile for the browser helper where AppArmor
restricts them (Ubuntu 24.04), as the Electron app's packages do for it. In the Flatpak the browser
helper runs through zypak, taken from the base app at the commit `sources.json` pins, which keeps
Chromium's sandbox inside Flatpak's, and which `check.py` has draw pages; the attributions page of a
Linux build lists zypak. The app's window and tray name `$FLATPAK_ID` inside the Flatpak and
`aspen-gpui` elsewhere, matching the desktop entry each installs.

### Servers

| What                                                     | Where                                                  | Built                                 |
| -------------------------------------------------------- | ------------------------------------------------------ | ------------------------------------- |
| `aspen-api` and `aspen-voice`, for x86-64 and 64-bit ARM | GHCR, tagged by version and `beta`, signed with cosign | the images, unsigned (`images.yml`)   |
| `aspen-ul`, Ultra Lite, for x86-64 and 64-bit ARM        | each tag `v*`'s GitHub release, with `SHA256SUMS`      | both, unsigned (`ci.yml`'s `release`) |

Servers never update themselves. Each server's dashboard says when a newer version is released, on
by default, from a `releases.json` on Aspen's own domain, so checking reveals nothing to GitHub.

## Aspen's updater

The Windows installer and the macOS dmg update themselves with `electron-updater`, from static feeds
Aspen publishes (`latest.yml` and `beta.yml`, and their mac counterparts).

- It downloads a new version in the background, installs it when the app quits, and tells the person
  one is waiting.
- Settings chooses stable or beta, and can turn updating off.
- Administrators can turn it off for everyone on a machine: `HKLM\Software\Policies\Aspen` on
  Windows, and a configuration profile for `com.aspen-chat.client` on macOS. The installer takes a
  flag that does the same (`/DISABLEUPDATES` on Windows).
- A check sends only what the request itself shows: the address it comes from and the version
  asking.

Built on Windows: all of it. Staged rollout, a percentage in each feed so a release reaches everyone
over days, is not built and may come later.

## Hosting

Installers, update feeds, `releases.json`, and the APT, DNF, Flatpak, and F-Droid repositories are
static files in Cloudflare R2, at `downloads.aspen-chat.com` behind its CDN (the bucket
`aspen-downloads`). GitHub Releases mirrors the installers. The source of the copyleft libraries an
installer ships is kept there beside it (`sources/`). Feeds carry no blockmaps: R2 charges nothing
for what it serves, so differential downloads save nobody money.

Publishing writes files that never change (installers, packages, repository objects) first and the
metadata that names them (feeds, repository indexes) last, so nobody is pointed at a file not there
yet, and one publish runs at a time.

## Signing

| What                               | Key                                                                          |
| ---------------------------------- | ---------------------------------------------------------------------------- |
| APT, DNF, and Flatpak repositories | Bitcrafters' GPG key, kept offline; CI signs with a subkey given as a secret |
| Windows installer                  | Azure Trusted Signing (`electron-builder.signed.mjs`, `signing.json`)        |
| macOS dmg and App Store builds     | Apple Developer ID and distribution certificates (`apple-builds.md`)         |
| Android                            | Play app signing for Play; Aspen's own key for F-Droid                       |
| Server images                      | cosign                                                                       |

The Windows build is signed by BitCrafters LLC from its first release. An installed copy takes
updates only from the publishers `signing.json` lists, so moving to another publisher takes one
release that lists both, signed by the old, before any signed by the new.

The Apple builds are signed today by Jacob Kiesel as an individual (Apple team `L2GS25U79G`), and
move to Bitcrafters. A new Apple team changes the Team ID, and an installed app cannot update to one
signed by another team; people would reinstall once. Moving before the first public dmg avoids that.

The libobs files shipped on Windows and macOS are the OBS Project's own signed releases and are
never re-signed (`scripts/check-libobs.mjs`); on macOS the helper takes them under
`disable-library-validation`.

## The stores

What publishing in the App Store and Google Play rests on. Google Play also waits on Aspen's Play
Console account, which its signing keys come with.

- **18+ only.** Every client asks for its person's age before anything else of Aspen shows
  (`client/docs/architecture/age-gate.md`). The mobile apps first ask the operating system for an
  age range (Declared Age Range on iOS, Play Age Signals on Android); a range starting below 18
  closes the app, and its age is never stored. Where the device gives none, and in the web client
  and desktop app, the person is asked "Are you 18 or older?": a "No" closes the app for three days.
  The sign-in and create-account screens say that Aspen has no child safety features and that
  children and minors should not use it.
- **The app's privacy policy** is Bitcrafters', published on its domain and linked from the store
  listings. It makes the promise Mastodon's iOS app policy makes, in words of its own: the app
  collects nothing, and the deployments it connects to are covered by their own policies:

  > The Aspen app, published by Bitcrafters LLC, does not collect or process any personal
  > information about the people who use it.
  >
  > The app connects to Aspen deployments run by others, which may collect and process personal
  > information. This policy does not cover them: each deployment publishes a Privacy Policy of its
  > own, which you can read in the app or on that deployment's website.

  The app itself has no terms of use; each deployment's are its own.

- **Each deployment's own Privacy Policy and Terms of Use**, written by its administrators in the
  dashboard and linked from the sign-in page's footer. Aspen gives no default for either; a
  deployment without one shows "This deployment has not published a Privacy Policy." or "This
  deployment has not published Terms of Use." where it would be.

- **Uploads in the background.** The mobile apps go on sending a message's files with the app in the
  background (`client/docs/architecture/sending-while-uploading.md`). On Android that is a
  foreground service of type `dataSync`, a use Google Play has each app declare and describe in the
  Play Console before it is published. iOS asks for nothing: a background `URLSession` needs no
  entitlement or background mode.

Both stores also need what Aspen lacks: deleting one's account in the app, a contact link, a
deployment and account for the stores' reviewers, and calls that keep running in the background.

## Not used

- **Flathub**: its policies do not fit how Aspen is built and released.
- **MSIX and the Microsoft Store**: people do not value them, and they restrict the app too much.
- **AppImage**: it needs FUSE 2, and Ubuntu's restriction on user namespaces breaks it.
- **update.electronjs.org**: it needs Squirrel.Windows and GitHub Releases, has no staged rollout,
  and puts a third party in the update path.
- **A Linux build that updates itself.**

## What exists

- The `.deb`, the Flatpak (`client/docs/architecture/flatpak.md`), the Windows installer and its
  signing, and the macOS dmgs with their signing and notarization, all built in CI. electron-builder
  also builds an AppImage, which is not published.
- Releasing the Windows installer from a `client-v` tag to R2, with its update feeds,
  `releases.json`, the source archives, and a GitHub Release, and the Windows app's updater
  (`client/docs/architecture/desktop-updates.md`).
- Releasing the Flatpak from the same tag to Aspen's signed Flatpak repository on R2, with its
  `.flatpakrepo` and `.flatpakref` files and a signed bundle that updates from the repository.
- The server images, published to GHCR on every push to `main` and every tag (`images.yml`).
- Ultra Lite's packages, built and checked under systemd on every CI run, and published with a tag's
  GitHub release once the whole run passes (`ci.yml`).
- Android `versionCode` from the CI run number (`android-builds.md`).
- The site, kept in a repository of its own, whose download page can read `releases.json`.
- The GPUI desktop client's `.deb`, `.rpm`, and Flatpak bundle, built and checked in CI, unsigned
  and unpublished ([The GPUI client's Linux packages](#the-gpui-clients-linux-packages)).

Only the Windows installer and the Flatpak are published to R2. The macOS dmgs carry the OBS
Project's libraries as the Windows installer does, and a release of them must publish the source
archives beside them likewise (`desktop-updates.md`). No APT, DNF, or F-Droid repository exists, the
macOS app has no updater, the dashboard has no update notice, and Android has neither flavour nor
release signing.
