#!/usr/bin/env python3
"""Checks the packages `package.py` made hold what they should: the desktop entry's claim on
`aspen://` and its `Exec`, the helpers and CEF beside the executable, the fonts, AppStream
metadata that validates and names the developer `package.py` does, an executable that starts
(`--version`), whose attributions list every crate each helper beside it is built from and
Chromium (`--attributions`), and which finds Chromium's notices where it looks for them
(`--chromium-notices`), and, for the `.deb` and `.rpm`, the maintainer `package.py` names and
dependencies that name nothing the package carries itself.

    python3 client/gpui/desktop/linux/check.py [--out DIR] [STEP ...]

The steps, all of them when none is named:

    deb      the `.deb`, unpacked in the build image, which has dpkg
    rpm      the `.rpm`, unpacked in the build image, which has rpm
    install  each installed in throwaway containers of the oldest releases the build is for and
             newer ones (`INSTALL_IMAGES`), where it must start, find Chromium's notices, and
             every library it links resolve
    flatpak  the bundle, installed for this user (`FLATPAK_USER_DIR` chooses the installation),
             and run with no display, no session bus, no sound, no PipeWire, and no network:
             `--version`, `--attributions`, `--chromium-notices`, each binary's libraries
             resolving in the runtime, and the capture helper answering; then the browser helper's
             own frame tests (`client/gpui/browser/tests/frames.rs`), built in the build image and
             run against the helper inside the Flatpak, on a session bus and in a runtime
             directory of their own (`dbus-run-session`), since zypak asks Flatpak's portal for
             Chromium's sandboxes

Nothing it runs opens a window or reaches the desktop session it is run from.
"""

from __future__ import annotations

import argparse
import configparser
import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ElementTree
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import package  # noqa: E402

# Where each package is installed to be run: the oldest release of each family the build's
# floor admits (Debian 12's glibc 2.36), and the newest.
INSTALL_IMAGES = {
    "deb": ("debian:12", "ubuntu:24.04", "debian:13"),
    "rpm": ("fedora:43",),
}
CHECKED_SCHEME = "x-scheme-handler/aspen"


class Findings:
    def __init__(self, what: str):
        self.what = what
        self.found: list[str] = []

    def expect(self, holds: bool, finding: str) -> None:
        if not holds:
            self.found.append(finding)

    def finish(self) -> None:
        if self.found:
            for finding in self.found:
                print(f"{self.what}: {finding}", file=sys.stderr)
            sys.exit(1)
        print(f"{self.what}: holds what it should")


def run(command: list, **kwargs) -> subprocess.CompletedProcess:
    return subprocess.run([str(part) for part in command], **kwargs)


def helper_crates(helper: dict) -> set[tuple[str, str]]:
    """Every crate `cargo tree` says the helper links on Linux, by name and version, but those of
    this repository other than the forks, as `aspen_attributions::collect` leaves them out."""
    workspace = package.REPOSITORY / helper["workspace"]
    tree = run(
        ["cargo", "tree", "--locked", "--offline", "--edges", "normal", "--prefix", "none"]
        + ["--format", "{p}", "--package", helper["package"], "--target", "x86_64-unknown-linux-gnu"]
        + ["--manifest-path", workspace / "Cargo.toml"],
        capture_output=True,
        text=True,
        cwd=package.WORKSPACE,
    )
    if tree.returncode != 0:
        sys.exit(f"cargo tree of {helper['package']}: {tree.stderr}")
    repository = package.REPOSITORY.resolve()
    forks = package.WORKSPACE / "forks"
    crates = set()
    for line in tree.stdout.splitlines():
        words = line.split(" ", 2)
        if len(words) < 2 or not words[1].startswith("v"):
            continue
        rest = words[2] if len(words) == 3 else ""
        if rest.startswith("(/"):
            path = Path(rest[1:].split(")", 1)[0]).resolve()
            if path.is_relative_to(repository) and not path.is_relative_to(forks):
                continue
        crates.add((words[0], words[1][1:]))
    return crates


# The libraries of WebRTC that decode, encode, and encrypt a call. `scripts/webrtc_build.py` holds
# the whole list to what the library was compiled from; that these are here says the app carries it.
WEBRTC_LIBRARIES = {
    "webrtc", "abseil-cpp", "boringssl", "dav1d", "libaom", "libsrtp", "libvpx", "libyuv", "opus"
}


def check_attributions(findings: Findings, listed: dict) -> None:
    check_webrtc(findings, listed)
    desktop = {
        (entry["name"], entry["version"] or "")
        for part in listed["parts"]
        if part["kind"] == "desktop"
        for entry in part["packages"]
    }
    for helper in package.linux_helpers():
        crates = helper_crates(helper)
        findings.expect(bool(crates), f"cargo tree finds no crate {helper['package']} is built from")
        missing = sorted(crates - desktop)
        findings.expect(
            not missing, f"the attributions leave out crates {helper['executable']} is built from: {missing}"
        )
    findings.expect(
        any(name == "zypak" for name, _ in desktop), "the attributions do not name the Flatpak's zypak"
    )
    findings.expect(
        any(
            entry["name"] == "Chromium" and entry.get("chromium") is True
            for part in listed["parts"]
            if part["kind"] == "desktop"
            for entry in part["packages"]
        ),
        "the attributions do not name Chromium with its notices",
    )


def check_webrtc(findings: Findings, listed: dict) -> None:
    """WebRTC, which every package's app links, and what is built into it, each with its licence."""
    app = {
        entry["name"]
        for part in listed["parts"]
        if part["kind"] == "app"
        for entry in part["packages"]
        if entry["texts"]
    }
    missing = sorted(WEBRTC_LIBRARIES - app)
    findings.expect(not missing, f"the attributions leave out what WebRTC is built from: {missing}")


def check_notices(findings: Findings, answered: subprocess.CompletedProcess, exists) -> None:
    """The file the app's `--chromium-notices` answered with, which `exists` says is there."""
    findings.expect(answered.returncode == 0, f"--chromium-notices failed: {answered.stderr}")
    if answered.returncode != 0:
        return
    path = answered.stdout.strip()
    findings.expect(
        Path(path).name == package.CHROMIUM_NOTICES,
        f"the app looks for Chromium's notices at {path}, not as {package.CHROMIUM_NOTICES}",
    )
    findings.expect(exists(path), f"Chromium's notices are not at {path}, where the app looks for them")


def check_version(findings: Findings, output: str) -> None:
    raw = json.loads((package.CLIENT / "package.json").read_text())["version"]
    findings.expect(
        output.startswith(f"{package.NAME} {raw} ("), f"--version answered {output!r}, not this build's version"
    )


def read_entry(path: Path) -> configparser.SectionProxy:
    parser = configparser.ConfigParser(interpolation=None, strict=True)
    parser.optionxform = str
    parser.read_string(path.read_text())
    return parser["Desktop Entry"]


def check_beside(findings: Findings, app: Path, listed: dict, with_sandbox: bool) -> None:
    """The helpers, CEF, and fonts beside the executable at `app/aspen-gpui`."""
    for helper in package.linux_helpers():
        path = app / helper["executable"]
        findings.expect(path.is_file() and os.access(path, os.X_OK), f"{path} is not an executable")
    for file in package.CEF_FILES:
        if file == "chrome-sandbox" and not with_sandbox:
            findings.expect(not (app / file).exists(), f"{app / file} is shipped where it cannot run")
            continue
        findings.expect((app / file).is_file(), f"CEF's {file} is not beside the browser helper")
    for directory in package.CEF_DIRECTORIES:
        findings.expect(any((app / directory).glob("*")), f"CEF's {directory}/ is not beside the helper")
    app_part = next(part for part in listed["parts"] if part["kind"] == "app")
    fontsource = [entry["name"] for entry in app_part["packages"] if entry["name"].startswith("@fontsource")]
    findings.expect(bool(fontsource), "the attributions name no fallback faces")
    for name in fontsource:
        faces = app / "fonts" / name
        findings.expect((faces / "index.css").is_file(), f"{faces} holds no stylesheet")
        findings.expect(any((faces / "files").glob("*.woff2")), f"{faces}/files holds no face")
        findings.expect((faces / "LICENSE").is_file(), f"{faces} holds no licence")
    emoji = app / "fonts/noto-color-emoji"
    for file in ("manifest.json", "noto-color-emoji.colrv1.woff2", "LICENSE"):
        findings.expect((emoji / file).is_file(), f"{emoji / file} is missing")
    for elf in package.elf_files(app):
        sections = subprocess.run(
            ["readelf", "--section-headers", "--wide", elf], check=True, capture_output=True, text=True
        ).stdout
        # Each section's row is `[ n] name type …`; the header row's name is `Name`.
        rows = (line.split("]", 1)[1].split() for line in sections.splitlines() if line.lstrip().startswith("["))
        names = {row[0] for row in rows if row}
        findings.expect(not any(name.startswith(".debug_") for name in names), f"{elf} carries debug information")


def flatpak_exec(command: str, branch: str) -> list[str]:
    """The `Exec` Flatpak writes into the desktop entry it exports for an entry running `command`
    with `%U`: `flatpak run`, with the links forwarded between `@@u` and `@@`."""
    return [
        "/usr/bin/flatpak", "run", f"--branch={branch}", "--arch=x86_64", f"--command={command}",
        "--file-forwarding", package.FLATPAK_ID, "@@u", "%U", "@@",
    ]


def check_entry(findings: Findings, path: Path, exec_args: list[str], icon: str) -> None:
    findings.expect(path.is_file(), f"{path} is missing")
    if not path.is_file():
        return
    entry = read_entry(path)
    mime_types = [kind for kind in entry.get("MimeType", "").split(";") if kind]
    findings.expect(CHECKED_SCHEME in mime_types, f"{path} does not claim {CHECKED_SCHEME}: {mime_types}")
    findings.expect(
        shlex.split(entry.get("Exec", "")) == exec_args,
        f"{path} runs {entry.get('Exec')!r}, not {shlex.join(exec_args)!r}",
    )
    findings.expect(entry.get("Icon") == icon, f"{path} names the icon {entry.get('Icon')!r}, not {icon}")
    findings.expect(entry.get("StartupWMClass") == icon, f"{path}'s StartupWMClass is not {icon}")


def check_developer(findings: Findings, metainfo: Path) -> None:
    """The AppStream metadata at `metainfo` names `package.py`'s developer."""
    developer = ElementTree.parse(metainfo).getroot().find("developer")
    named = None if developer is None else (developer.get("id"), developer.findtext("name"))
    findings.expect(
        named == (package.DEVELOPER_ID, package.VENDOR),
        f"{metainfo.name} names its developer {named}, not {(package.DEVELOPER_ID, package.VENDOR)}",
    )


def check_installed_tree(findings: Findings, root: Path) -> None:
    """What the `.deb` and `.rpm` install, unpacked under `root`, checked in the build image."""
    app = root / package.PREFIX.lstrip("/")
    executable = app / package.NAME
    findings.expect(executable.is_file(), f"{executable} is missing")
    link = root / "usr/bin" / package.NAME
    findings.expect(
        link.is_symlink() and os.readlink(link) == f"{package.PREFIX}/{package.NAME}",
        f"{link} does not lead to {package.PREFIX}/{package.NAME}",
    )
    entry = root / "usr/share/applications" / f"{package.NAME}.desktop"
    check_entry(findings, entry, [f"{package.PREFIX}/{package.NAME}", "%U"], package.NAME)
    validated = run(["desktop-file-validate", entry], capture_output=True, text=True)
    findings.expect(validated.returncode == 0, f"desktop-file-validate: {validated.stdout}{validated.stderr}")
    metainfo = root / "usr/share/metainfo" / f"{package.FLATPAK_ID}.metainfo.xml"
    validated = run(["appstreamcli", "validate", "--no-net", metainfo], capture_output=True, text=True)
    findings.expect(validated.returncode == 0, f"appstreamcli validate: {validated.stdout}{validated.stderr}")
    check_developer(findings, metainfo)
    for size in package.ICON_SIZES:
        icon = root / f"usr/share/icons/hicolor/{size}x{size}/apps/{package.NAME}.png"
        findings.expect(icon.is_file(), f"{icon} is missing")
    version = run([executable, "--version"], capture_output=True, text=True)
    findings.expect(version.returncode == 0, f"--version failed: {version.stderr}")
    check_version(findings, version.stdout)
    listed = json.loads(run([executable, "--attributions"], capture_output=True, check=True).stdout)
    check_attributions(findings, listed)
    notices = run([executable, "--chromium-notices"], capture_output=True, text=True)
    check_notices(findings, notices, lambda path: Path(path).resolve().is_relative_to(app.resolve()) and Path(path).is_file())
    check_beside(findings, app, listed, with_sandbox=True)
    findings.expect((app / "apparmor-profile").is_file(), "the browser helper's AppArmor profile is missing")


def shipped_library(dependency: str) -> bool:
    return any(dependency.startswith(library) for library in package.SHIPPED_LIBRARIES)


def check_deb(out: Path) -> None:
    deb = out / f"{package.NAME}_{package.version()}_amd64.deb"
    findings = Findings(deb.name)
    depends = run(["dpkg-deb", "--field", deb, "Depends"], capture_output=True, text=True, check=True).stdout
    findings.expect("libc6" in depends, f"Depends names no C library: {depends!r}")
    recommends = run(["dpkg-deb", "--field", deb, "Recommends"], capture_output=True, text=True, check=True).stdout
    findings.expect(recommends.strip() == package.DEB_RECOMMENDS, f"its Recommends is {recommends.strip()!r}")
    maintainer = run(["dpkg-deb", "--field", deb, "Maintainer"], capture_output=True, text=True, check=True).stdout
    findings.expect(maintainer.strip() == package.MAINTAINER, f"its Maintainer is {maintainer.strip()!r}")
    scripts = run(["dpkg-deb", "--ctrl-tarfile", deb], capture_output=True, check=True).stdout
    listing = run(["tar", "-t"], input=scripts, capture_output=True, check=True).stdout.decode()
    for script in ("./postinst", "./postrm"):
        findings.expect(script in listing.split(), f"the .deb has no {script[2:]}")
    with tempfile.TemporaryDirectory(dir=out) as scratch:
        run(["dpkg-deb", "--extract", deb, scratch], check=True)
        check_installed_tree(findings, Path(scratch))
    findings.finish()


def check_rpm(out: Path) -> None:
    rpm = out / f"{package.NAME}-{package.version()}-1.x86_64.rpm"
    findings = Findings(rpm.name)
    query = lambda *what: run(["rpm", "-qp", *what, rpm], capture_output=True, text=True, check=True).stdout  # noqa: E731
    requires = query("--requires").split("\n")
    findings.expect(any(line.startswith("libc.so.6") for line in requires), f"it requires no C library: {requires}")
    recommends = query("--recommends").split("\n")
    findings.expect(package.RPM_RECOMMENDS in recommends, f"it recommends no spell checker: {recommends}")
    for line in requires:
        findings.expect(not shipped_library(line), f"it requires {line}, which it carries itself")
    for line in query("--provides").split("\n"):
        findings.expect(not shipped_library(line), f"it provides {line}, which is its own alone")
    made_by = query("--queryformat", "%{PACKAGER}\n%{VENDOR}")
    findings.expect(
        made_by == f"{package.MAINTAINER}\n{package.VENDOR}", f"its Packager and Vendor are {made_by!r}"
    )
    scripts = query("--scripts")
    findings.expect("postinstall scriptlet" in scripts, "the .rpm has no script run after installing")
    with tempfile.TemporaryDirectory(dir=out) as scratch:
        payload = run(["rpm2cpio", rpm], capture_output=True, check=True).stdout
        run(["cpio", "-idm", "--quiet"], input=payload, cwd=scratch, check=True)
        check_installed_tree(findings, Path(scratch))
    findings.finish()


def check_install(out: Path) -> None:
    """Each package installed with its dependencies in a container of each release, then the app
    started for its version and every binary's libraries resolved, nothing on the host installed."""
    files = {
        "deb": out / f"{package.NAME}_{package.version()}_amd64.deb",
        "rpm": out / f"{package.NAME}-{package.version()}-1.x86_64.rpm",
    }
    install = {
        "deb": "apt-get update -qq && apt-get install -y -qq /packages/{file} >/dev/null",
        "rpm": "dnf install -y -q /packages/{file} >/dev/null",
    }
    binaries = [package.NAME, *(h["executable"] for h in package.linux_helpers()), *package.SHIPPED_LIBRARIES]
    resolve = " ".join(f"{package.PREFIX}/{binary}" for binary in binaries)
    failed = False
    for kind, images in INSTALL_IMAGES.items():
        for image in images:
            script = (
                "set -e; " + install[kind].format(file=files[kind].name) + f"; {package.NAME} --version; "
                f'notices="$({package.NAME} --chromium-notices)"; '
                '[ -f "$notices" ] || { echo "Chromium\'s notices are not at $notices"; exit 1; }; '
                f'unresolved="$(ldd {resolve} | grep "not found" || true)"; '
                '[ -z "$unresolved" ] || { echo "unresolved libraries: $unresolved"; exit 1; }'
            )
            container = f"gpui-packaging-install-{os.getpid()}"
            result = run(
                ["docker", "run", "--rm", "--name", container, "--volume", f"{out}:/packages:ro"]
                + [image, "sh", "-c", script],
                capture_output=True,
                text=True,
            )
            if result.returncode == 0:
                print(f"{files[kind].name} on {image}: installed, and {result.stdout.strip()}")
            else:
                failed = True
                print(f"{files[kind].name} on {image}: {result.stdout}{result.stderr}", file=sys.stderr)
    if failed:
        sys.exit(1)


# What everything is run with in the Flatpak: none of the session's display, sound, or PipeWire, so
# nothing it runs can reach the desktop it is checked from.
FLATPAK_RUN = [
    "flatpak",
    "run",
    "--user",
    "--nosocket=wayland",
    "--nosocket=x11",
    "--nosocket=fallback-x11",
    "--nosocket=pulseaudio",
    "--nosocket=session-bus",
    "--nofilesystem=xdg-run/pipewire-0",
]
# The browser helper's frame tests, as the image builds them into `<out>`.
FRAMES = "browser-frames"


def build_frames(out: Path) -> None:
    """In the image: the browser helper's frame tests, to run against an installed helper."""
    built = run(
        ["cargo", "test", "--release", "--locked", "--no-run", "--message-format", "json-render-diagnostics"]
        + ["--manifest-path", package.WORKSPACE / "Cargo.toml", "--package", package.BROWSER]
        + ["--test", "frames"],
        stdout=subprocess.PIPE,
        text=True,
        check=True,
    )
    executables = [
        message["executable"]
        for message in map(json.loads, built.stdout.splitlines())
        if message.get("reason") == "compiler-artifact"
        and message["target"]["name"] == "frames"
        and message.get("executable")
    ]
    if len(executables) != 1:
        sys.exit(f"cargo built {len(executables)} frame tests, not one")
    shutil.copy2(executables[0], out / FRAMES)


def check_pages(findings: Findings, out: Path, environment: dict[str, str]) -> None:
    """The browser helper draws pages inside the Flatpak, as the app starts it there: Chromium's
    processes in the sandboxes zypak asks the portal for. The pages are the tests' own, served on
    this machine's loopback, so the helper keeps the network."""
    package.in_image(Path(__file__).resolve(), ["frames"], out)
    helper = out / "flatpak-browser.sh"
    command = [*FLATPAK_RUN, "--command=/app/bin/aspen-browser", package.FLATPAK_ID]
    helper.write_text(f'#!/bin/sh\nexec {shlex.join(command)} "$@"\n')
    helper.chmod(0o755)
    # The bus starts a document portal, which mounts its files in the runtime directory: one of its
    # own, so it does not cover the desktop session's.
    with tempfile.TemporaryDirectory(prefix="aspen-check-", ignore_cleanup_errors=True) as runtime:
        drawn = run(
            ["dbus-run-session", "--", out / FRAMES],
            env={**environment, "ASPEN_BROWSER": str(helper), "XDG_RUNTIME_DIR": runtime},
            capture_output=True,
            text=True,
        )
    findings.expect(
        drawn.returncode == 0, f"the browser helper draws no page:\n{drawn.stdout}{drawn.stderr}"
    )


def check_flatpak(out: Path) -> None:
    bundle = out / "flatpak" / f"Aspen-GPUI-{package.version()}.flatpak"
    findings = Findings(bundle.name)
    environment = {
        name: value
        for name, value in os.environ.items()
        if name not in ("WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS")
    }
    run(
        ["flatpak", "install", "--user", "--noninteractive", "--reinstall", bundle],
        env=environment,
        check=True,
    )

    def inside(command: str, *arguments: str, stdin: str | None = None) -> subprocess.CompletedProcess:
        return run(
            [*FLATPAK_RUN, "--unshare=network", f"--command={command}", package.FLATPAK_ID, *arguments],
            env=environment,
            input=stdin,
            capture_output=True,
            text=True,
        )

    app = "/app/aspen-gpui"
    version = inside(f"{app}/{package.NAME}", "--version")
    findings.expect(version.returncode == 0, f"--version failed: {version.stderr}")
    check_version(findings, version.stdout)
    listed = inside(f"{app}/{package.NAME}", "--attributions")
    findings.expect(listed.returncode == 0, f"--attributions failed: {listed.stderr}")
    if listed.returncode == 0:
        check_attributions(findings, json.loads(listed.stdout))
    notices = inside(f"{app}/{package.NAME}", "--chromium-notices")
    check_notices(findings, notices, lambda path: inside("test", "-f", path).returncode == 0)
    binaries = [package.NAME, *(h["executable"] for h in package.linux_helpers()), *package.SHIPPED_LIBRARIES]
    for binary in binaries:
        linked = inside("ldd", f"{app}/{binary}")
        findings.expect(linked.returncode == 0, f"ldd {binary}: {linked.stderr}")
        unresolved = [line.strip() for line in linked.stdout.splitlines() if "not found" in line]
        findings.expect(not unresolved, f"{binary} links what the runtime lacks: {unresolved}")
    zypak = inside("sh", "-c", "command -v zypak-wrapper")
    findings.expect(zypak.returncode == 0, "zypak-wrapper is not on the Flatpak's PATH")
    # The capture helper answering inside the sandbox, as the Electron app's Flatpak is checked.
    kinds = inside(f"{app}/aspen-capture", stdin=json.dumps({"type": "kinds", "id": 1}) + "\n")
    replies = []
    for line in kinds.stdout.splitlines():
        try:
            replies.append(json.loads(line))
        except json.JSONDecodeError:
            pass
    findings.expect(
        any(isinstance(reply, dict) and reply.get("type") == "kinds" and reply.get("id") == 1 for reply in replies),
        f"the capture helper answered {kinds.stdout!r} {kinds.stderr!r}",
    )
    check_pages(findings, out, environment)

    def info(option: str) -> str:
        return run(
            ["flatpak", "info", "--user", option, package.FLATPAK_ID],
            env=environment,
            capture_output=True,
            text=True,
            check=True,
        ).stdout.strip()

    location = info("--show-location")
    # A ref is `app/<id>/<arch>/<branch>`.
    _, _, _, branch = info("--show-ref").split("/")
    files = Path(location) / "files"
    entry = f"share/applications/{package.FLATPAK_ID}.desktop"
    check_entry(findings, files / entry, [package.NAME, "%U"], package.FLATPAK_ID)
    check_entry(findings, Path(location) / "export" / entry, flatpak_exec(package.NAME, branch), package.FLATPAK_ID)
    check_developer(findings, files / f"share/metainfo/{package.FLATPAK_ID}.metainfo.xml")
    if listed.returncode == 0:
        check_beside(findings, files / "aspen-gpui", json.loads(listed.stdout), with_sandbox=False)
    kept = sorted(path.name for path in (files / "lib").iterdir())
    findings.expect(
        all(name.startswith("libzypak-") for name in kept), f"the base app leaves more than zypak in /app/lib: {kept}"
    )
    findings.finish()


STEPS = ("deb", "rpm", "install", "flatpak")
# What runs in the build image: the packages' own checks, and the browser's tests being built.
INSIDE = ("deb", "rpm", "frames")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--out", type=Path, default=package.DEFAULT_OUT)
    parser.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("steps", nargs="*", metavar="STEP", help=", ".join(STEPS))
    args = parser.parse_args()
    unknown = [step for step in args.steps if step not in (INSIDE if args.inside else STEPS)]
    if unknown:
        parser.error(f"no step named {', '.join(unknown)}; the steps are {', '.join(STEPS)}")
    out = args.out.resolve()
    steps = args.steps or list(STEPS)
    if args.inside:
        for step in steps:
            {"deb": check_deb, "rpm": check_rpm, "frames": build_frames}[step](out)
        return
    for step in STEPS:
        if step not in steps:
            continue
        if step in ("deb", "rpm"):
            package.in_image(Path(__file__).resolve(), [step], out)
        elif step == "install":
            check_install(out)
        else:
            check_flatpak(out)


if __name__ == "__main__":
    main()
