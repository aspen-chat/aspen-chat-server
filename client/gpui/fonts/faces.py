#!/usr/bin/env python3
"""Fetches the text and code faces the GPUI client bundles: Inclusive Sans and Intel One Mono,
whole and variable, from the google/fonts commit `manifest.json` names.

The TypeScript client bundles the same faces from Fontsource, cut into slices by script for
browsers to fetch one at a time. GPUI picks one face per family and takes whatever it lacks from
other families, so a slice drawn as the family draws most text in a fallback; it needs each face
whole. Fontsource builds its packages from google/fonts, and `aspen_gpui`'s test
`fonts::tests::the_faces_are_the_release_the_typescript_client_bundles` fails when the two name
different releases: bump `COMMIT` and run `fetch` then.

`fetch` downloads every file, checks it against the hashes the manifest names when the commit is
the manifest's, and writes the files and the manifest. Standard library only.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
MANIFEST = HERE / "manifest.json"

# The google/fonts commit the faces are fetched from.
COMMIT = "189a7fb1f8fa4bb14506848006e874175bbfc65f"

# Each face's directory in google/fonts, and the files taken from it.
FACES = {
    "inclusivesans": ["InclusiveSans[wght].ttf", "InclusiveSans-Italic[wght].ttf", "OFL.txt"],
    "intelonemono": ["IntelOneMono[wght].ttf", "IntelOneMono-Italic[wght].ttf", "OFL.txt"],
}


def fetch() -> None:
    known = json.loads(MANIFEST.read_text())["files"] if MANIFEST.exists() else {}
    same_commit = MANIFEST.exists() and json.loads(MANIFEST.read_text())["commit"] == COMMIT
    hashes: dict[str, str] = {}
    for directory, files in FACES.items():
        (HERE / directory).mkdir(exist_ok=True)
        for name in files:
            path = f"{directory}/{name}"
            url = f"https://raw.githubusercontent.com/google/fonts/{COMMIT}/ofl/{path}"
            with urllib.request.urlopen(url) as answer:
                data = answer.read()
            digest = hashlib.sha256(data).hexdigest()
            if same_commit and known.get(path) not in (None, digest):
                sys.exit(f"{path} at {COMMIT} hashes to {digest}, not the manifest's {known[path]}")
            (HERE / path).write_bytes(data)
            hashes[path] = digest
            print(f"{path} {digest}")
    manifest = {
        "comment": "Written by client/gpui/fonts/faces.py; do not edit.",
        "repository": "google/fonts",
        "commit": COMMIT,
        "files": hashes,
    }
    MANIFEST.write_text(json.dumps(manifest, indent=2) + "\n")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("command", choices=["fetch"])
    parser.parse_args()
    fetch()


if __name__ == "__main__":
    main()
