"""The fallback faces a desktop package carries for the GPUI app, which `aspen_gpui::fonts::bundled`
reads where the package lays them out (`packaged_directory` there): `fonts/` beside the executable
in the Linux packages (`linux/package.py`), `Contents/Resources/fonts` in the macOS app bundle
(`macos/bundle.py`). What is copied is what the build attributes (`--attributions`), and the copy is
checked by the build itself (`--fonts`), which reads the faces as the app does and names any it
cannot find, so a package cannot ship without a face the app would load.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

CLIENT = Path(__file__).resolve().parent.parent.parent
NODE_MODULES = CLIENT / "packages/app/node_modules"
EMOJI = CLIENT / "packages/app/fonts/noto-color-emoji"
# The attributions' name for the emoji face (`fallback_fonts` in
# `client/gpui/attributions/src/collect.rs`), which ships as `noto-color-emoji/`.
EMOJI_PACKAGE = "Noto Color Emoji"
# The variable naming the faces' directory, which the app reads ahead of the package's own
# (`FONTS_VARIABLE` in `bundled.rs`); the check runs without it.
FONTS_VARIABLE = "ASPEN_FONTS"


def attributions(executable: Path) -> dict:
    """What the built app attributes (`--attributions`)."""
    listed = subprocess.run([executable, "--attributions"], capture_output=True, check=True)
    return json.loads(listed.stdout)


def copy(executable: Path, fonts: Path) -> None:
    """Copies the fallback faces the app at `executable` attributes into `fonts`, in the layout
    `fonts::bundled` reads: each Fontsource package's stylesheets, WOFF2 files, manifest, and
    licence, and the emoji build."""
    app = next(part for part in attributions(executable)["parts"] if part["kind"] == "app")
    names = [package["name"] for package in app["packages"]]
    fontsource = [name for name in names if name.startswith("@fontsource")]
    if not fontsource or EMOJI_PACKAGE not in names:
        sys.exit(f"{executable} attributes no fallback faces; is it a Linux or macOS build?")
    for name in fontsource:
        source = NODE_MODULES / name
        if not (source / "index.css").is_file():
            sys.exit(f"{source} holds no stylesheet; run `pnpm install` in client/")
        destination = fonts / name
        (destination / "files").mkdir(parents=True)
        for file in source.iterdir():
            if file.suffix == ".css" or file.name in ("package.json", "LICENSE"):
                shutil.copy2(file, destination / file.name)
        for file in (source / "files").glob("*.woff2"):
            shutil.copy2(file, destination / "files" / file.name)
    emoji = fonts / "noto-color-emoji"
    emoji.mkdir()
    for file in ("manifest.json", "LICENSE", "noto-color-emoji.colrv1.woff2"):
        shutil.copy2(EMOJI / file, emoji / file)


def check(executable: Path, fonts: Path) -> int:
    """Exits naming what is wrong unless the app at `executable`, run as installed, reads every
    fallback face from `fonts` (rather than, say, the checkout it was built from); answers how many
    faces it read."""
    environment = {name: value for name, value in os.environ.items() if name != FONTS_VARIABLE}
    found = subprocess.run(
        [executable, "--fonts"], capture_output=True, text=True, env=environment
    )
    if found.returncode != 0:
        sys.exit(f"{executable} cannot read its fonts: {found.stderr.strip()}")
    answer = json.loads(found.stdout)
    expected = {"fontsource": fonts, "emoji": fonts / "noto-color-emoji"}
    for key, path in expected.items():
        if Path(answer[key]).resolve() != path.resolve():
            sys.exit(f"{executable} reads its fonts from {answer[key]}, not {path}")
    return answer["faces"]
