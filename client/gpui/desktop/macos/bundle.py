#!/usr/bin/env python3
"""Builds the GPUI client's macOS app, `Aspen GPUI.app`: `aspen-desktop` by cargo, then the
bundle around it, which carries the app's identity, its icon, and its claim on `aspen://` links.

    python3 client/gpui/desktop/macos/bundle.py [--release] [--runtime-shaders]

The bundle is written beside the executable, to `<target dir>/<debug|release>/Aspen GPUI.app`.
It is signed ad hoc, as every executable on Apple silicon must be, so its signature seals the
`Info.plist` but names no developer; a build to hand to others needs a Developer ID signature and
notarization, which this does not do. Such a signature takes the hardened runtime, under which
calls also need the microphone's and the camera's entitlements
(`com.apple.security.device.audio-input`, `…device.camera`), as the Electron app's
`build/entitlements.mac.plist` grants them; an ad hoc signature without the hardened runtime needs
none, and macOS asks the person with the `Info.plist`'s reasons either way.

Runs on macOS alone, which has the `sips` and `iconutil` it draws the icon with. `--runtime-shaders`
builds where Xcode's Metal Toolchain is missing (the `runtime-shaders` feature).
"""

import argparse
import json
import os
import plistlib
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

DESKTOP = Path(__file__).resolve().parent.parent
WORKSPACE = DESKTOP.parent
CLIENT = WORKSPACE.parent
# The Electron app's macOS icon, which `client/scripts/export_icons.py` draws on macOS's grid.
ICON = CLIENT / "packages/desktop/build/icon-mac.png"
# The app's own languages, whose names the system's panels and menu items are shown in.
LOCALES = CLIENT / "packages/app/src/i18n/locales"

NAME = "Aspen GPUI"
# Decision 5's identity, as Apple spells it: a bundle identifier may hold a hyphen and no
# underscore, as the Electron app's `mac.appId` and the iOS app's are.
IDENTIFIER = "com.aspen-chat.client.gpui"
EXECUTABLE = "aspen-desktop"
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


def build(release: bool, runtime_shaders: bool) -> tuple[Path, str]:
    """Builds `aspen-desktop` and answers where cargo wrote it, and its version."""
    command = ["cargo", "build", "--locked", "-p", "aspen-desktop", "--bin", EXECUTABLE]
    command += ["--message-format", "json-render-diagnostics"]
    if release:
        command.append("--release")
    if runtime_shaders:
        command += ["--features", "runtime-shaders"]
    env = {**os.environ, "MACOSX_DEPLOYMENT_TARGET": MINIMUM_MACOS}
    built = subprocess.run(
        command, cwd=WORKSPACE, env=env, stdout=subprocess.PIPE, text=True, check=True
    )
    for line in built.stdout.splitlines():
        message = json.loads(line)
        if (
            message.get("reason") == "compiler-artifact"
            and message["target"]["name"] == EXECUTABLE
            and message.get("executable")
        ):
            # `path+file:///…/desktop#aspen-desktop@0.1.0`, or `…#0.1.0` when the directory is
            # named as the package is.
            version = message["package_id"].rsplit("#", 1)[1].rsplit("@", 1)[-1]
            return Path(message["executable"]), version
    sys.exit(f"cargo built no {EXECUTABLE}")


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


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--runtime-shaders", action="store_true")
    args = parser.parse_args()
    if sys.platform != "darwin":
        sys.exit("the macOS app is built on macOS")
    executable, version = build(args.release, args.runtime_shaders)
    bundle = executable.parent / f"{NAME}.app"
    shutil.rmtree(bundle, ignore_errors=True)
    contents = bundle / "Contents"
    (contents / "MacOS").mkdir(parents=True)
    (contents / "Resources").mkdir()
    shutil.copy2(executable, contents / "MacOS" / EXECUTABLE)
    with open(contents / "Info.plist", "wb") as plist:
        plistlib.dump(info(version), plist)
    (contents / "PkgInfo").write_text("APPL????")
    icon(contents / "Resources/AppIcon.icns")
    subprocess.run(["codesign", "--force", "--sign", "-", bundle], check=True)
    print(bundle)


if __name__ == "__main__":
    main()
