#!/usr/bin/env python3
"""Builds the GPUI client's web page into a directory: the app compiled to WebAssembly, bound to
the page by wasm-bindgen, `index.html`, `start.js`, which loads it, and the link-preview picture
a deployment serving the page requires.

    python3 client/gpui/web/build.py [--release] [--out DIR]

wasm-bindgen's command must be the version of the `wasm-bindgen` crate in `client/gpui/Cargo.lock`
(`cargo install wasm-bindgen-cli --version <it> --locked`), since the two write one format.
"""

import argparse
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

WEB = Path(__file__).resolve().parent
WORKSPACE = WEB.parent
TARGET = "wasm32-unknown-unknown"


def locked_version(name: str) -> str:
    lock = tomllib.loads((WORKSPACE / "Cargo.lock").read_text())
    versions = {p["version"] for p in lock["package"] if p["name"] == name}
    if len(versions) != 1:
        sys.exit(f"Cargo.lock holds {sorted(versions)} of {name}; expected exactly one")
    return versions.pop()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--out", type=Path, default=WORKSPACE / "target" / "web")
    args = parser.parse_args()

    wanted = locked_version("wasm-bindgen")
    found = subprocess.run(
        ["wasm-bindgen", "--version"], capture_output=True, text=True, check=True
    ).stdout.split()
    if found != ["wasm-bindgen", wanted]:
        sys.exit(
            f"wasm-bindgen says {' '.join(found)!r}; Cargo.lock has {wanted}: "
            f"cargo install wasm-bindgen-cli --version {wanted} --locked"
        )

    profile = "release" if args.release else "debug"
    build = ["cargo", "build", "-p", "aspen-web", "--target", TARGET]
    if args.release:
        build.append("--release")
    subprocess.run(build, cwd=WORKSPACE, check=True)

    args.out.mkdir(parents=True, exist_ok=True)
    module = WORKSPACE / "target" / TARGET / profile / "aspen_web.wasm"
    subprocess.run(
        [
            "wasm-bindgen",
            "--target",
            "web",
            "--no-typescript",
            "--out-dir",
            str(args.out),
            str(module),
        ],
        check=True,
    )
    for page in ("index.html", "start.js"):
        shutil.copy(WEB / page, args.out / page)
    # The picture a deployment's link previews name, which a server serving this page requires.
    shutil.copy(WORKSPACE.parent / "packages" / "app" / "public" / "open-graph.png", args.out)
    print(f"built {args.out}")


if __name__ == "__main__":
    main()
