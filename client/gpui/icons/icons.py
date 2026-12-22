#!/usr/bin/env python3
"""Fetches the Phosphor icons the GPUI client draws: every icon the TypeScript client imports from
`@phosphor-icons/react`, and those only this client draws (`OWN`), in all six weights, from the
phosphor-icons/core commit the installed release of that package was built from.

`@phosphor-icons/react` keeps phosphor-icons/core as a submodule, and its icons are that commit's
SVGs. `fetch` reads the installed package's version (`pnpm install` in `client/` first), asks
GitHub which core commit its tag holds, downloads each SVG and core's licence, and refuses to write
anything unless every SVG's elements are the ones the installed package draws for that icon and
weight, rendered by React. Files are checked against the hashes the manifest names when the commit
is the manifest's.

It also writes into the manifest which icons the TypeScript client mirrors in right-to-left text
(`rtl:-scale-x-100` on the icon's element) and which it draws itself (`packages/app/src/icons/`;
their SVGs, in `drawn/`, are written by `client/scripts/headphones_slash.py`). `aspen_gpui`'s
build script makes `icons::Icon` from the manifest, and its tests fail when the TypeScript client's
icons, mirrors, or release differ from it: run `fetch` then. Standard library only.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import hashlib
import json
import re
import subprocess
import sys
import urllib.request
import xml.etree.ElementTree as ElementTree
from pathlib import Path

HERE = Path(__file__).resolve().parent
MANIFEST = HERE / "manifest.json"
PHOSPHOR = HERE / "phosphor"
DRAWN = HERE / "drawn"
APP = HERE.parent.parent / "packages" / "app"
SOURCES = APP / "src"
PACKAGE = "@phosphor-icons/react"

# Phosphor's weights, lightest first. Core keeps each in a directory of its name, its files
# suffixed with it, but for regular's.
WEIGHTS = ("thin", "light", "regular", "bold", "fill", "duotone")

# The icons only the GPUI client draws, by their React names less `Icon`, and where.
OWN = {
    "PersonArmsSpread": "Settings' Accessibility section",
    # The emoji picker's categories, drawn as `emoji-picker-react`'s category buttons draw them.
    "Bus": "the emoji picker's travel & places",
    "Cat": "the emoji picker's animals & nature",
    "Hamburger": "the emoji picker's food & drink",
    "MusicNotes": "the emoji picker's symbols",
    "SmileySticker": "the emoji picker's community emoji",
    "TennisBall": "the emoji picker's activities",
    "TShirt": "the emoji picker's objects",
}

IMPORT = re.compile(r'import\s+(?:type\s+)?\{([^}]*)\}\s*from\s*"@phosphor-icons/react"')
MIRROR = "rtl:-scale-x-100"
TAG = re.compile(r"<([A-Za-z][A-Za-z0-9.]*)")


def file_name(name: str, weight: str) -> str:
    return f"{name}.svg" if weight == "regular" else f"{name}-{weight}.svg"


def kebab(pascal: str) -> str:
    """Phosphor's name for an icon from its React name less `Icon`: `ArrowBendUpLeft` is
    `arrow-bend-up-left`."""
    return re.sub(r"(?<!^)(?=[A-Z])", "-", pascal).lower()


def typescript_files() -> list[Path]:
    return sorted(p for p in SOURCES.rglob("*") if p.suffix in (".ts", ".tsx") and p.is_file())


def imported_icons() -> list[str]:
    """Every icon the TypeScript client imports from Phosphor, by its React name less `Icon`."""
    icons: set[str] = set()
    for path in typescript_files():
        text = path.read_text()
        imports = IMPORT.findall(text)
        if text.count(f'"{PACKAGE}"') != len(imports):
            sys.exit(f"{path} imports {PACKAGE} in a form this script does not read")
        for specifiers in imports:
            for specifier in specifiers.split(","):
                specifier = specifier.strip()
                if not specifier or specifier.startswith("type "):
                    continue
                name = specifier.split(" as ")[0].strip()
                # The rest of what the package exports (`IconBase`) is not an icon.
                if name.endswith("Icon"):
                    icons.add(name.removesuffix("Icon"))
    return sorted(icons)


def drawn_icons() -> list[str]:
    """The icons the TypeScript client draws itself, by their React names less `Icon`."""
    return sorted(p.stem.removesuffix("Icon") for p in (SOURCES / "icons").glob("*Icon.tsx"))


def mirrored_icons(known: set[str]) -> list[str]:
    """The icons the TypeScript client mirrors in right-to-left text. The class is on the element
    it mirrors, so the last element opened before it is the icon; an element that is neither one of
    the icons nor the app's own inline SVG is an input this script does not know."""
    mirrored: set[str] = set()
    for path in typescript_files():
        text = path.read_text()
        for found in re.finditer(re.escape(MIRROR), text):
            tags = TAG.findall(text, 0, found.start())
            tag = tags[-1] if tags else ""
            if tag == "svg":
                continue
            name = tag.removesuffix("Icon")
            if not tag.endswith("Icon") or name not in known:
                sys.exit(f"{path} mirrors <{tag}>, which is none of the icons")
            mirrored.add(name)
    return sorted(mirrored)


def installed_version() -> str:
    package = APP / "node_modules" / PACKAGE / "package.json"
    if not package.exists():
        sys.exit(f"{package} is missing. Run `pnpm install` in client/.")
    return json.loads(package.read_text())["version"]


def core_commit(version: str) -> str:
    """The phosphor-icons/core commit `@phosphor-icons/react`'s tag of `version` holds."""
    url = f"https://api.github.com/repos/phosphor-icons/react/contents/core?ref=v{version}"
    with urllib.request.urlopen(url) as answer:
        entry = json.load(answer)
    if entry.get("type") != "submodule":
        sys.exit(f"{PACKAGE} v{version} holds no core submodule")
    return entry["sha"]


def download(url: str) -> bytes:
    with urllib.request.urlopen(url) as answer:
        return answer.read()


def rendered(icons: list[str]) -> dict[str, dict[str, str]]:
    """Each icon in each weight, as the installed package draws it."""
    script = """
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import * as phosphor from "@phosphor-icons/react/dist/ssr";
const [icons, weights] = JSON.parse(process.argv[1]);
console.log(JSON.stringify(Object.fromEntries(icons.map((icon) => [icon, Object.fromEntries(
  weights.map((weight) => [weight,
    renderToStaticMarkup(createElement(phosphor[`${icon}Icon`], { weight }))]))]))));
"""
    result = subprocess.run(
        ["node", "--input-type=module", "-e", script, json.dumps([icons, WEIGHTS])],
        cwd=APP,
        check=True,
        capture_output=True,
        text=True,
    )
    return json.loads(result.stdout)


def drawing(svg: str | bytes) -> list[tuple[str, list[tuple[str, str]]]]:
    """What an SVG draws: each element inside its root, with its attributes."""
    root = ElementTree.fromstring(svg)
    return [(element.tag, sorted(element.attrib.items())) for element in root.iter() if element is not root]


def fetch() -> None:
    imported = imported_icons()
    shared = sorted(OWN.keys() & set(imported))
    if shared:
        sys.exit(f"The TypeScript client imports {', '.join(shared)} too: drop it from OWN")
    icons = sorted([*imported, *OWN])
    drawn = drawn_icons()
    mirrored = mirrored_icons(set(icons) | set(drawn))
    for name in drawn:
        for weight in WEIGHTS:
            path = DRAWN / weight / file_name(kebab(name), weight)
            if not path.exists():
                sys.exit(f"{path} is missing. Run client/scripts/headphones_slash.py.")
    version = installed_version()
    commit = core_commit(version)
    previous = json.loads(MANIFEST.read_text()) if MANIFEST.exists() else {}
    known = previous.get("files", {}) if previous.get("commit") == commit else {}

    base = f"https://raw.githubusercontent.com/phosphor-icons/core/{commit}"
    wanted = {"LICENSE": f"{base}/LICENSE"}
    for name in icons:
        for weight in WEIGHTS:
            file = file_name(kebab(name), weight)
            wanted[f"phosphor/{weight}/{file}"] = f"{base}/assets/{weight}/{file}"
    with concurrent.futures.ThreadPoolExecutor(max_workers=16) as pool:
        data = dict(zip(wanted, pool.map(download, wanted.values())))

    react = rendered(icons)
    for name in icons:
        for weight in WEIGHTS:
            path = f"phosphor/{weight}/{file_name(kebab(name), weight)}"
            if drawing(data[path]) != drawing(react[name][weight]):
                sys.exit(f"{path} at core {commit} is not what {PACKAGE} {version} draws")

    hashes: dict[str, str] = {}
    for path, content in sorted(data.items()):
        digest = hashlib.sha256(content).hexdigest()
        if known.get(path) not in (None, digest):
            sys.exit(f"{path} at {commit} hashes to {digest}, not the manifest's {known[path]}")
        hashes[path] = digest
    for stale in PHOSPHOR.rglob("*.svg") if PHOSPHOR.exists() else []:
        if stale.relative_to(HERE).as_posix() not in data:
            stale.unlink()
    for path, content in data.items():
        (HERE / path).parent.mkdir(parents=True, exist_ok=True)
        (HERE / path).write_bytes(content)
    manifest = {
        "comment": "Written by client/gpui/icons/icons.py; do not edit.",
        "package": PACKAGE,
        "version": version,
        "repository": "phosphor-icons/core",
        "commit": commit,
        "icons": [kebab(name) for name in icons],
        "own": [kebab(name) for name in sorted(OWN)],
        "drawn": [kebab(name) for name in drawn],
        "mirroredInRtl": [kebab(name) for name in mirrored],
        "files": hashes,
    }
    MANIFEST.write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"{len(icons)} icons and {len(drawn)} drawn, from core {commit} ({PACKAGE} {version})")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("command", choices=["fetch"])
    parser.parse_args()
    fetch()


if __name__ == "__main__":
    main()
