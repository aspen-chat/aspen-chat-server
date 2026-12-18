#!/usr/bin/env python3
"""Builds the GPUI client's web page into a directory: the app compiled to WebAssembly, bound to
the page by wasm-bindgen; `index.html`; `start.js`, which loads it; `failure.js`, which says so when
it cannot, with its words in every language of the catalogue; what the app fetches when it needs it,
under `assets/` (the fonts, the attributions); `view-fonts.css`, by which plugins' views draw in the
app's fonts; and the link-preview picture a deployment serving the page requires.

    python3 client/gpui/web/build.py [--release] [--automation] [--out DIR]

DIR is `web` in cargo's target directory unless given. `--automation` exports what the driver in
`drive/` reads; a build that ships leaves it out.

wasm-bindgen's command must be the version of the `wasm-bindgen` crate in `client/gpui/Cargo.lock`
(`cargo install wasm-bindgen-cli --version <it> --locked`), since the two write one format.
"""

import argparse
import json
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

WEB = Path(__file__).resolve().parent
WORKSPACE = WEB.parent
LOCALES = WORKSPACE.parent / "packages" / "app" / "src" / "i18n" / "locales"
TARGET = "wasm32-unknown-unknown"
# The crates whose build scripts list files to serve: the app, its fonts, and the page's own, the
# attributions.
SERVING = {"app", "web"}


def locked_version(name: str) -> str:
    lock = tomllib.loads((WORKSPACE / "Cargo.lock").read_text())
    versions = {p["version"] for p in lock["package"] if p["name"] == name}
    if len(versions) != 1:
        sys.exit(f"Cargo.lock holds {sorted(versions)} of {name}; expected exactly one")
    return versions.pop()


def target_directory() -> Path:
    """Where cargo builds, as `CARGO_TARGET_DIR` or the configuration may have moved it."""
    metadata = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        cwd=WORKSPACE,
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    return Path(json.loads(metadata)["target_directory"])


def failure_words() -> str:
    """`failure.js`'s words, which it needs before the app has run: those of each translation, in
    English where one lacks them, by its tag."""
    catalogues = {
        path.stem: json.loads(path.read_text(encoding="utf-8")) for path in LOCALES.glob("*.json")
    }
    english = catalogues["en"]
    words = {
        tag: {
            **english["failure"],
            **catalogue.get("failure", {}),
            "reload": catalogue.get("newRelease", {}).get(
                "reload", english["newRelease"]["reload"]
            ),
        }
        for tag, catalogue in sorted(catalogues.items())
    }
    return f"export const WORDS = {json.dumps(words, ensure_ascii=False, indent=2)};\n"


def listed_files(build: list[str]) -> dict[str, str]:
    """Runs the build, and answers the files served beside the app: what each is a copy of, by its
    path from the page's root, as the build scripts of the workspace's crates listed them
    (`app/build/served.rs`)."""
    messages = subprocess.run(
        [*build, "--message-format", "json-render-diagnostics"],
        cwd=WORKSPACE,
        stdout=subprocess.PIPE,
        text=True,
        check=True,
    ).stdout
    files: dict[str, str] = {}
    listing = set()
    for line in messages.splitlines():
        message = json.loads(line)
        if message["reason"] != "build-script-executed":
            continue
        for crate in SERVING:
            if message["package_id"].startswith(f"path+{(WORKSPACE / crate).as_uri()}#"):
                files |= json.loads((Path(message["out_dir"]) / "served.json").read_text())
                listing.add(crate)
    if listing != SERVING:
        sys.exit(f"cargo said nothing of the build scripts of {sorted(SERVING - listing)}")
    return files


def lay_out(files: dict[str, str], out: Path) -> None:
    """Copies each file to its path in `out`, and removes what an earlier build left in `assets/`,
    where a file's name says what it holds, so one already there is not copied again."""
    assets = out / "assets"
    for left in assets.rglob("*"):
        if left.is_file() and left.relative_to(out).as_posix() not in files:
            left.unlink()
    for path, source in files.items():
        to = out / path
        if not (to.is_relative_to(assets) and to.exists()):
            to.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, to)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--automation", action="store_true")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    target = target_directory()
    out = args.out or target / "web"

    wanted = locked_version("wasm-bindgen")
    found = subprocess.run(
        ["wasm-bindgen", "--version"], capture_output=True, text=True, check=True
    ).stdout.split()
    if found != ["wasm-bindgen", wanted]:
        sys.exit(
            f"wasm-bindgen says {' '.join(found)!r}; Cargo.lock has {wanted}: "
            f"cargo install wasm-bindgen-cli --version {wanted} --locked"
        )

    # Cargo's development profile builds into `debug`.
    profile = "web-release" if args.release else "debug"
    build = ["cargo", "build", "-p", "aspen-web", "--target", TARGET]
    if args.release:
        build += ["--profile", profile]
    if args.automation:
        build += ["--features", "automation"]
    files = listed_files(build)

    out.mkdir(parents=True, exist_ok=True)
    lay_out(files, out)
    module = target / TARGET / profile / "aspen_web.wasm"
    subprocess.run(
        [
            "wasm-bindgen",
            "--target",
            "web",
            "--no-typescript",
            # The functions' names, a fifth of the module, which only a debugger shows.
            *(["--remove-name-section"] if args.release else []),
            "--out-dir",
            str(out),
            str(module),
        ],
        check=True,
    )
    for page in ("index.html", "start.js", "failure.js"):
        shutil.copy(WEB / page, out / page)
    (out / "failure_words.js").write_text(failure_words(), encoding="utf-8")
    # The picture a deployment's link previews name, which a server serving this page requires.
    shutil.copy(WORKSPACE.parent / "packages" / "app" / "public" / "open-graph.png", out)
    print(f"built {out}")


if __name__ == "__main__":
    main()
