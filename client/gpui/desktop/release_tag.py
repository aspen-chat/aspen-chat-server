"""The check each release build of the GPUI client runs before it builds (`linux/package.py`, and
`macos/bundle.py --release`): a commit a release tag names (`client-v<version>`) carries that
version. The rule is the Electron app's, whose release runs the same check
(`client/packages/desktop/src/release/version.ts`), and needs its Node.
"""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

CLIENT = Path(__file__).resolve().parent.parent.parent


def check() -> None:
    """Exits unless every release tag on the checkout's commit names the version every client
    package carries. A commit with no such tag is no release, and passes."""
    tags = subprocess.run(
        ["git", "tag", "--points-at", "HEAD", "--list", "client-v*"],
        cwd=CLIENT, capture_output=True, text=True, check=True,
    ).stdout.split()
    script = CLIENT / "packages/desktop/src/release/version.ts"
    for tag in tags:
        if subprocess.run(["node", str(script), "check", tag]).returncode != 0:
            sys.exit(f"{tag} does not name the version this commit carries")
