#!/usr/bin/env python3
"""Builds the GPUI client's macOS app, `Aspen GPUI.app`: `aspen-desktop`, the browser helper
`aspen-browser`, and the capture helper `aspen-capture` by cargo, then the bundle around them,
which carries the app's identity, its icon, its claim on `aspen://` links, and OBS Studio's libobs.

    python3 client/gpui/desktop/macos/bundle.py [--release] [--runtime-shaders]

The bundle is written beside the executable, to `<target dir>/<debug|release>/Aspen GPUI.app`.
It is signed ad hoc, as every executable on Apple silicon must be, so its signature seals the
`Info.plist` but names no developer; a build to hand to others needs a Developer ID signature and
notarization, which this does not do. Such a signature takes the hardened runtime, under which
calls also need the microphone's and the camera's entitlements
(`com.apple.security.device.audio-input`, `…device.camera`), as the Electron app's
`build/entitlements.mac.plist` grants them; an ad hoc signature without the hardened runtime needs
none, and macOS asks the person with the `Info.plist`'s reasons either way.

CEF runs only from an app bundle on macOS, so the browser helper is one of its own inside the app's,
`Contents/Frameworks/aspen-browser.app`, where the app looks for it: its executable, and in its own
`Contents/Frameworks` CEF's framework, `Chromium Embedded Framework.framework`, from the
distribution the `cef-dll-sys` build used (`CEF_PATH`), with the helper apps Chromium starts its
subprocesses from, `aspen-browser Helper.app` and its `(GPU)`, `(Renderer)`, `(Plugin)`, and
`(Alerts)` variants, each running the helper's executable under its own name. None shows in the
Dock: the helper apps are background-only (`LSUIElement`), and the browser says so at run time. The
framework and the executables are copied as APFS clones (`cp -c`), which take no room until changed.
Each is signed ad hoc, from the inside out.

The capture helper (`client/packages/desktop/native/capture`, the Electron app's own, always built
for release, which names no path of the machine it was built on) is `Contents/MacOS/aspen-capture`,
beside the app's executable, where the app looks for it, and the libobs it links is OBS Studio's own
release for this Mac's architecture as `fetch-libobs.mjs --mac` lays it out
(`client/packages/desktop/native/libobs-mac/<arm64|x64>`), laid out as OBS Studio's own bundle and
the Electron app's have it: its libraries in `Contents/Frameworks` and its modules in
`Contents/PlugIns`, since OBS's modules find their libraries at `@executable_path/../Frameworks`.
Those files keep the OBS Project's signatures: they are copied with `ditto` and never signed again,
and the build fails unless each one in the bundle, once signed, is the one fetched, and unless the
bundled helper, asked quietly (raising no Screen Recording prompt), lists ScreenCaptureKit's capture
from them. Only the helper is signed here. A Developer ID signature would take the hardened runtime,
under which the helper could load another team's libraries only with
`com.apple.security.cs.disable-library-validation`, as the Electron app's
`build/entitlements.mac.plist` grants it; an ad hoc signature without the hardened runtime validates
no library. The bundle carries x264 and FFmpeg built with GPL options, whose sources the
distribution must offer, as the Electron app's dmg does (`docs/development/distribution.md`).

The fallback faces the app draws what its own faces lack with, and credits on its attributions
page, are in `Contents/Resources/fonts`, where the app looks for them in a bundle and the bundle's
signature seals them as resources (`../fallback_fonts.py`). Once the bundle is signed its app is
asked to read them (`--fonts`), and a face it would load that the bundle lacks fails the build.

Chromium's notices, the distribution's `CREDITS.html`, which the attributions page opens, are
among the app's resources as `Contents/Resources/LICENSES.chromium.html`; the bundled app's
`--chromium-notices` names where it looks for them, and the script fails unless they are there.

`--release` refuses a checkout whose commit a release tag names (`client-v<version>`) unless every
client package carries that version (`../release_tag.py`).

Runs on macOS alone, which has the `sips` and `iconutil` it draws the icon with. `--runtime-shaders`
builds where Xcode's Metal Toolchain is missing (the `runtime-shaders` feature).
"""

import argparse
import hashlib
import json
import os
import platform
import plistlib
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import fallback_fonts  # noqa: E402
import release_tag  # noqa: E402

DESKTOP = Path(__file__).resolve().parent.parent
WORKSPACE = DESKTOP.parent
CLIENT = WORKSPACE.parent
DESKTOP_PACKAGE = CLIENT / "packages/desktop"
# The capture helper's crate, a Cargo workspace of its own, and the OBS Studio release it links, as
# `fetch-libobs.mjs --mac` lays it out for each architecture.
CAPTURE = DESKTOP_PACKAGE / "native/capture"
LIBOBS = DESKTOP_PACKAGE / "native/libobs-mac"
# What the attributions list of OBS Studio's release, which must be the release fetched.
OBS_LIST = CLIENT / "packages/app/attributions/obs.json"
# The architectures OBS Studio releases for macOS, by `platform.machine()`, named as Electron and
# `fetch-libobs.mjs` name them.
OBS_ARCHITECTURES = {"arm64": "arm64", "x86_64": "x64"}
# The Electron app's macOS icon, which `client/scripts/export_icons.py` draws on macOS's grid.
ICON = CLIENT / "packages/desktop/build/icon-mac.png"
# The app's own languages, whose names the system's panels and menu items are shown in.
LOCALES = CLIENT / "packages/app/src/i18n/locales"

NAME = "Aspen GPUI"
# Decision 5's identity, as Apple spells it: a bundle identifier may hold a hyphen and no
# underscore, as the Electron app's `mac.appId` and the iOS app's are.
IDENTIFIER = "com.aspen-chat.client.gpui"
EXECUTABLE = "aspen-desktop"
BROWSER = "aspen-browser"
CAPTURE_HELPER = "aspen-capture"
# The capture kind ScreenCaptureKit's module (`mac-capture`) registers, which the bundled helper
# must list.
SCREEN_CAPTURE_KIND = "screen_capture"
# CEF's framework, and the helper apps its macOS layout names, each `<browser> <variant>.app`.
FRAMEWORK = "Chromium Embedded Framework.framework"
HELPERS = ("Helper", "Helper (GPU)", "Helper (Renderer)", "Helper (Plugin)", "Helper (Alerts)")
# Chromium's notices in CEF's distribution, and the name the app looks for them by among its
# resources (`aspen_attributions::CHROMIUM_NOTICES`).
CEF_NOTICES = "CREDITS.html"
CHROMIUM_NOTICES = "LICENSES.chromium.html"
# The oldest macOS the app runs on: Monterey, the Electron app's floor. The build targets it
# (`MACOSX_DEPLOYMENT_TARGET`) and the bundle says so (`LSMinimumSystemVersion`).
MINIMUM_MACOS = "12.0"
# What macOS shows when the app first asks for each, as the Electron app's `mac.extendInfo`
# (`client/packages/desktop/electron-builder.yml`) words it; `scripts/check_lockstep.py
# usage-descriptions` holds the two together.
USAGE_DESCRIPTIONS = {
    "NSMicrophoneUsageDescription": "Aspen uses the microphone in voice calls.",
    "NSCameraUsageDescription": "Aspen shows your camera to a call when you turn it on.",
    "NSScreenCaptureUsageDescription": "Aspen shares a screen or window with a call when you choose one.",
}
# The sizes an `.icns` holds, each at 1x and 2x.
ICON_SIZES = (16, 32, 128, 256, 512)


class Built:
    """What cargo built: the app's and the helper's executables, the app's version, and the CEF
    distribution the helper was built against."""

    def __init__(self, app: Path, browser: Path, version: str, cef: Path):
        self.app = app
        self.browser = browser
        self.version = version
        self.cef = cef


def build(release: bool, runtime_shaders: bool) -> Built:
    """Builds `aspen-desktop` and `aspen-browser`, and answers what cargo wrote."""
    command = ["cargo", "build", "--locked", "-p", "aspen-desktop", "--bin", EXECUTABLE]
    command += ["-p", BROWSER, "--bin", BROWSER]
    command += ["--message-format", "json-render-diagnostics"]
    if release:
        command.append("--release")
    if runtime_shaders:
        command += ["--features", "runtime-shaders"]
    env = {**os.environ, "MACOSX_DEPLOYMENT_TARGET": MINIMUM_MACOS}
    built = subprocess.run(
        command, cwd=WORKSPACE, env=env, stdout=subprocess.PIPE, text=True, check=True
    )
    executables: dict[str, Path] = {}
    version = None
    cef = None
    for line in built.stdout.splitlines():
        message = json.loads(line)
        reason = message.get("reason")
        if (
            reason == "compiler-artifact"
            and message["target"]["name"] in (EXECUTABLE, BROWSER)
            and message.get("executable")
        ):
            executables[message["target"]["name"]] = Path(message["executable"])
            if message["target"]["name"] == EXECUTABLE:
                # `path+file:///…/desktop#aspen-desktop@0.1.0`, or `…#0.1.0` when the directory
                # is named as the package is.
                version = message["package_id"].rsplit("#", 1)[1].rsplit("@", 1)[-1]
        elif reason == "build-script-executed" and "#cef-dll-sys@" in message["package_id"]:
            # The distribution `cef-dll-sys` links against is the one directory it names to the
            # linker that holds CEF's framework.
            for linked in message["linked_paths"]:
                kind, _, path = linked.partition("=")
                if kind == "native" and (Path(path) / FRAMEWORK).is_dir():
                    cef = Path(path)
    for name in (EXECUTABLE, BROWSER):
        if name not in executables:
            sys.exit(f"cargo built no {name}")
    if cef is None:
        sys.exit(f"cargo named no CEF distribution holding {FRAMEWORK}")
    return Built(executables[EXECUTABLE], executables[BROWSER], version, cef)


def build_capture_helper() -> Path:
    """Builds the capture helper for release, for this Mac's architecture, and answers where cargo
    wrote it."""
    command = ["cargo", "build", "--locked", "--release", "--bin", CAPTURE_HELPER]
    command += ["--message-format", "json-render-diagnostics"]
    env = {**os.environ, "MACOSX_DEPLOYMENT_TARGET": MINIMUM_MACOS}
    built = subprocess.run(
        command, cwd=CAPTURE, env=env, stdout=subprocess.PIPE, text=True, check=True
    )
    for line in built.stdout.splitlines():
        message = json.loads(line)
        if (
            message.get("reason") == "compiler-artifact"
            and message["target"]["name"] == CAPTURE_HELPER
            and message.get("executable")
        ):
            return Path(message["executable"])
    sys.exit(f"cargo built no {CAPTURE_HELPER}")


def info(version: str) -> dict:
    return {
        "CFBundleDevelopmentRegion": "en",
        "CFBundleDisplayName": NAME,
        "CFBundleExecutable": EXECUTABLE,
        "CFBundleIconFile": "AppIcon",
        "CFBundleIdentifier": IDENTIFIER,
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleLocalizations": sorted(path.stem for path in LOCALES.glob("*.json")),
        "CFBundleName": NAME,
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version,
        # Decision 16: the claim on `aspen://` is packaging's. Launch Services hands each link to
        # the app as an Apple event, starting it first when it is not running.
        "CFBundleURLTypes": [
            {"CFBundleURLName": IDENTIFIER, "CFBundleURLSchemes": ["aspen"]},
        ],
        "LSApplicationCategoryType": "public.app-category.social-networking",
        "LSMinimumSystemVersion": MINIMUM_MACOS,
        "NSHighResolutionCapable": True,
        "NSPrincipalClass": "NSApplication",
        "NSSupportsAutomaticGraphicsSwitching": True,
        **USAGE_DESCRIPTIONS,
    }


def helper_info(name: str, identifier: str, version: str, helper: bool) -> dict:
    """The `Info.plist` of the browser's app bundle or, where `helper`, one of its helper apps,
    as CEF's own templates (`cefsimple`'s `Info.plist` and `helper-Info.plist`) have them."""
    info = {
        "CFBundleDevelopmentRegion": "en",
        "CFBundleDisplayName": name,
        "CFBundleExecutable": name,
        "CFBundleIdentifier": identifier,
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleName": name,
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version,
        "LSMinimumSystemVersion": MINIMUM_MACOS,
        "NSSupportsAutomaticGraphicsSwitching": True,
    }
    if helper:
        # CEF tells its subprocesses from the browser by this key alone: a process whose bundle
        # has it finds CEF's framework five levels up, the browser in its own bundle's
        # `Contents/Frameworks`. The browser keeps out of the Dock by its activation policy
        # (`client/gpui/browser/src/mac.rs`).
        info["LSUIElement"] = True
    return info


def clone(source: Path, destination: Path) -> None:
    """Copies `source` to `destination` as an APFS clone, which shares the source's blocks."""
    subprocess.run(["cp", "-cR", source, destination], check=True)


def sign(path: Path) -> None:
    subprocess.run(["codesign", "--force", "--sign", "-", path], check=True)


def app_bundle(path: Path, executable: Path, name: str, info: dict) -> None:
    """Lays out an app bundle at `path` running a clone of `executable` as `name`."""
    contents = path / "Contents"
    (contents / "MacOS").mkdir(parents=True)
    clone(executable, contents / "MacOS" / name)
    with open(contents / "Info.plist", "wb") as plist:
        plistlib.dump(info, plist)
    (contents / "PkgInfo").write_text("APPL????")


def browser(frameworks: Path, built: Built) -> None:
    """Lays out the browser's app bundle in `frameworks` (the app's `Contents/Frameworks`), signed
    from the inside out: CEF's framework and its libraries, each helper app, then the bundle."""
    bundle = frameworks / f"{BROWSER}.app"
    app_bundle(
        bundle,
        built.browser,
        BROWSER,
        helper_info(BROWSER, f"{IDENTIFIER}.browser", built.version, helper=False),
    )
    own = bundle / "Contents/Frameworks"
    own.mkdir()
    framework = own / FRAMEWORK
    clone(built.cef / FRAMEWORK, framework)
    for library in sorted((framework / "Libraries").glob("*.dylib")):
        sign(library)
    sign(framework)
    for helper in HELPERS:
        name = f"{BROWSER} {helper}"
        # `com.aspen-chat.client.gpui.browser.helper`, `….helper.gpu`, and so on, as CEF's
        # templates name their helpers.
        suffix = helper.lower().replace("(", "").replace(")", "").replace(" ", ".")
        path = own / f"{name}.app"
        app_bundle(
            path,
            built.browser,
            name,
            helper_info(name, f"{IDENTIFIER}.browser.{suffix}", built.version, helper=True),
        )
        sign(path)
    sign(bundle)


def fetched_obs() -> Path:
    """OBS Studio's release for this Mac's architecture, as `fetch-libobs.mjs --mac` laid it out."""
    machine = platform.machine()
    arch = OBS_ARCHITECTURES.get(machine)
    if arch is None:
        sys.exit(f"OBS Studio has no macOS release for {machine}")
    fetched = LIBOBS / arch
    if not (fetched / "Frameworks/libobs.framework").is_dir():
        sys.exit(
            f"{fetched} holds no libobs: run `node packages/desktop/scripts/fetch-libobs.mjs --mac`"
            " in client/"
        )
    release = (LIBOBS / "VERSION").read_text().strip()
    listed = json.loads(OBS_LIST.read_text())["version"]
    if release != listed:
        sys.exit(
            f"{LIBOBS} holds OBS Studio {release}, but {OBS_LIST} attributes {listed}: fetch again"
        )
    return fetched


def obs(contents: Path, fetched: Path) -> None:
    """Lays OBS's libraries and modules into the bundle's `Frameworks` and `PlugIns`, as fetched."""
    for directory in ("Frameworks", "PlugIns"):
        subprocess.run(["ditto", fetched / directory, contents / directory], check=True)


def fingerprint(path: Path) -> str:
    """What one entry is, to compare a copy with its original by: where a symbolic link points (a
    framework's `Versions/Current`), or a file's contents."""
    if path.is_symlink():
        return f"link:{os.readlink(path)}"
    return hashlib.sha256(path.read_bytes()).hexdigest()


def check_obs(contents: Path, fetched: Path) -> int:
    """Fails unless every file of OBS's fetched release is in the bundle as fetched, so each keeps
    the OBS Project's signature; answers how many there are."""
    entries = 0
    for directory in ("Frameworks", "PlugIns"):
        for original in sorted((fetched / directory).rglob("*")):
            if original.is_dir() and not original.is_symlink():
                continue
            entry = original.relative_to(fetched)
            copy = contents / entry
            if not (copy.exists() or copy.is_symlink()):
                sys.exit(f"the bundle lacks OBS's {entry}")
            if fingerprint(copy) != fingerprint(original):
                sys.exit(f"the bundle's {entry} is not the one fetched: something rewrote it")
            entries += 1
    return entries


def check_capture(helper: Path, plugins: Path) -> None:
    """Fails unless the bundled capture helper loads OBS from the bundle and lists
    ScreenCaptureKit's capture. The listing is quiet, so it asks nothing of Screen Recording."""
    request = {"type": "kinds", "id": 1, "quiet": True, "pluginDir": str(plugins)}
    answered = subprocess.run(
        [helper],
        input=json.dumps(request) + "\n",
        stdout=subprocess.PIPE,
        text=True,
        timeout=120,
        check=True,
    )
    replies = [json.loads(line) for line in answered.stdout.splitlines() if line.strip()]
    reply = next((reply for reply in replies if reply.get("id") == 1), None)
    if reply is None or reply.get("type") != "kinds":
        sys.exit(f"the bundled capture helper did not list what it captures: {answered.stdout}")
    if not reply.get("pictures"):
        sys.exit("the bundled capture helper captures no pictures: it was built without libobs")
    if not any(kind.get("kind") == SCREEN_CAPTURE_KIND for kind in reply.get("kinds", [])):
        sys.exit(f"the bundled capture helper lists no {SCREEN_CAPTURE_KIND}: {reply}")


def icon(out: Path) -> None:
    with tempfile.TemporaryDirectory() as scratch:
        iconset = Path(scratch) / "AppIcon.iconset"
        iconset.mkdir()
        for size in ICON_SIZES:
            for scale, suffix in ((1, ""), (2, "@2x")):
                pixels = str(size * scale)
                name = iconset / f"icon_{size}x{size}{suffix}.png"
                subprocess.run(
                    ["sips", "-z", pixels, pixels, ICON, "--out", name],
                    stdout=subprocess.DEVNULL,
                    check=True,
                )
        subprocess.run(["iconutil", "-c", "icns", iconset, "-o", out], check=True)


def check_notices(executable: Path, bundle: Path) -> None:
    """Fails unless the bundled app finds Chromium's notices inside the bundle, where it looks."""
    answered = subprocess.run(
        [executable, "--chromium-notices"], stdout=subprocess.PIPE, text=True, check=True
    )
    path = Path(answered.stdout.strip())
    if not (path.is_file() and path.resolve().is_relative_to(bundle.resolve())):
        sys.exit(f"the app looks for Chromium's notices at {path}, which the bundle does not hold")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--runtime-shaders", action="store_true")
    args = parser.parse_args()
    if sys.platform != "darwin":
        sys.exit("the macOS app is built on macOS")
    if args.release:
        release_tag.check()
    fetched = fetched_obs()
    built = build(args.release, args.runtime_shaders)
    capture = build_capture_helper()
    bundle = built.app.parent / f"{NAME}.app"
    shutil.rmtree(bundle, ignore_errors=True)
    contents = bundle / "Contents"
    (contents / "MacOS").mkdir(parents=True)
    (contents / "Resources").mkdir()
    (contents / "Frameworks").mkdir()
    executable = contents / "MacOS" / EXECUTABLE
    shutil.copy2(built.app, executable)
    with open(contents / "Info.plist", "wb") as plist:
        plistlib.dump(info(built.version), plist)
    (contents / "PkgInfo").write_text("APPL????")
    icon(contents / "Resources/AppIcon.icns")
    fonts = contents / "Resources/fonts"
    fallback_fonts.copy(executable, fonts)
    shutil.copy2(built.cef / CEF_NOTICES, contents / "Resources" / CHROMIUM_NOTICES)
    browser(contents / "Frameworks", built)
    obs(contents, fetched)
    capture_helper = contents / "MacOS" / CAPTURE_HELPER
    shutil.copy2(capture, capture_helper)
    sign(capture_helper)
    sign(bundle)
    subprocess.run(["codesign", "--verify", "--deep", "--strict", bundle], check=True)
    obs_files = check_obs(contents, fetched)
    faces = fallback_fonts.check(executable, fonts)
    check_notices(executable, bundle)
    check_capture(capture_helper, contents / "PlugIns")
    print(f"{bundle} ({faces} fallback faces, {obs_files} of OBS's files)")


if __name__ == "__main__":
    main()
