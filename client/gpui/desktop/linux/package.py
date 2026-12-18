#!/usr/bin/env python3
"""Builds the GPUI desktop app's Linux packages: a `.deb`, an `.rpm`, and a Flatpak, each holding the
same release build of `aspen-desktop` (installed as `aspen-gpui`), the helpers
`client/gpui/desktop/helpers.json` lists for Linux beside it, CEF in its binary distribution's
layout beside the browser helper, and the fallback faces in `fonts/`.

    python3 client/gpui/desktop/linux/package.py [--out DIR] [--branch stable|beta] [STEP ...]

The steps, run in this order, all of them when none is named:

    image    the Debian 12 image the binaries and the `.deb` and `.rpm` are made in (`Dockerfile`)
    build    in it, the release build, laid out as installed in `<out>/aspen-gpui/`
    deb      in it, `<out>/aspen-gpui_<version>_amd64.deb`
    rpm      in it, `<out>/aspen-gpui-<version>-1.x86_64.rpm`
    flatpak  on this machine, `<out>/flatpak/repo/` and `<out>/flatpak/Aspen-GPUI-<version>.flatpak`

`<out>` is `client/gpui/targets/packaging/linux` unless named, and the build's own target directory
is `client/gpui/targets/packaging/debian12`. The build needs, on this machine: Docker; `CEF_PATH`,
the directory the `cef` crate keeps CEF's binary distribution in (the build fills it when it is
empty); `ASPEN_WEBRTC_DIR` or `target/webrtc/linux-x64`, the WebRTC library
`scripts/webrtc_build.py build --platform linux` makes, since a package without calls is refused
(`ASPEN_WEBRTC_REQUIRED`); and `pnpm install` run in `client/`, for the fonts and the emoji data.
The Flatpak needs flatpak-builder and, installed from Flathub, the runtime, SDK, and base app
`com.aspen_chat.client.gpui.yml` names, the base app at the commit
`client/packages/desktop/sources.json` pins, as the Electron app's Flatpak does
(`client/docs/architecture/flatpak.md`). `ASPEN_FLATPAK_GPG_KEY` (and `ASPEN_FLATPAK_GPG_HOMEDIR`)
sign the Flatpak's repository and bundle as they sign the Electron app's.

`check.py` beside this checks what it makes.
"""

from __future__ import annotations

import argparse
import configparser
import datetime
import io
import json
import os
import shutil
import stat
import subprocess
import sys
import tomllib
import xml.etree.ElementTree as ElementTree
from pathlib import Path

HERE = Path(__file__).resolve().parent
DESKTOP = HERE.parent
WORKSPACE = DESKTOP.parent
CLIENT = WORKSPACE.parent
REPOSITORY = CLIENT.parent

DEFAULT_OUT = WORKSPACE / "targets/packaging/linux"
TARGET = WORKSPACE / "targets/packaging/debian12"
IMAGE = "gpui-packaging-build:debian12"
HELPERS = DESKTOP / "helpers.json"

# The app's id on the desktop (`APP_ID` in `client/gpui/desktop/src/main.rs`): the package's name,
# its executable's, its desktop entry's, and its icons'. `scripts/check_lockstep.py
# gpui-linux-packages` holds these to the app's own.
NAME = "aspen-gpui"
# What the desktop shows the app as (`APP_NAME` in `client/gpui/io/src/native_profile.rs`).
TITLE = "Aspen GPUI"
# The Flatpak's id, the app's identity (`set_app_identity` in `client/gpui/app/src/background.rs`),
# which names its desktop entry and icons inside the Flatpak and its AppStream component everywhere.
FLATPAK_ID = "com.aspen_chat.client.gpui"
# Where the Flatpak's bundle says its runtime is found, as the Electron app's says
# (`RUNTIME_REPO` in `client/packages/desktop/src/release/flatpakFiles.ts`).
RUNTIME_REPO = "https://dl.flathub.org/repo/flathub.flatpakrepo"
# Where the `.deb` and `.rpm` install the app.
PREFIX = f"/opt/{NAME}"
# The executable cargo builds, renamed `NAME` in the packages.
EXECUTABLE = "aspen-desktop"
BROWSER = "aspen-browser"

# CEF's files the browser helper loads from beside itself (`client/docs/architecture/
# gpui-client.md`, The browser), as the `cef` crate's build copies them from CEF's binary
# distribution beside every binary it builds: its library, its resources and the V8 snapshot, the
# software Vulkan it draws with headless and that driver's manifest, the Vulkan loader, and the
# set-uid sandbox for machines without unprivileged user namespaces.
CEF_FILES = (
    "libcef.so",
    "chrome_100_percent.pak",
    "chrome_200_percent.pak",
    "resources.pak",
    "icudtl.dat",
    "v8_context_snapshot.bin",
    "libvk_swiftshader.so",
    "vk_swiftshader_icd.json",
    "libvulkan.so.1",
    "chrome-sandbox",
)
CEF_DIRECTORIES = ("locales",)
# Chromium's notices, CEF's `CREDITS.html`, which the attributions page opens, beside the executable
# under the name the app looks for (`aspen_attributions::CHROMIUM_NOTICES`, which the app's
# `--chromium-notices` answers with and `check.py` reads).
CEF_NOTICES = "CREDITS.html"
CHROMIUM_NOTICES = "LICENSES.chromium.html"
# The libraries the package carries itself, which no dependency provides.
SHIPPED_LIBRARIES = ("libcef.so", "libvk_swiftshader.so", "libvulkan.so.1")

# The Electron app's desktop entry and AppStream metadata, which this app's are made from: the
# same words, categories, and claim on `aspen://` (decision 16: the claim is packaging's).
ELECTRON_FLATPAK = CLIENT / "packages/desktop/flatpak"
ELECTRON_DESKTOP_ENTRY = ELECTRON_FLATPAK / "com.aspen_chat.client.desktop"
ELECTRON_METAINFO = ELECTRON_FLATPAK / "com.aspen_chat.client.metainfo.xml.in"
SOURCES = CLIENT / "packages/desktop/sources.json"
# The icons `client/scripts/export_icons.py` draws, which the Electron app's packages carry too.
ICONS = CLIENT / "packages/desktop/build/icons"
ICON_SIZES = (16, 24, 32, 48, 64, 128, 256, 512)
SVG_ICON = CLIENT / "brand/aspen-icon.svg"
NODE_MODULES = CLIENT / "packages/app/node_modules"
EMOJI = CLIENT / "packages/app/fonts/noto-color-emoji"
# The attributions' name for the emoji face (`fallback_fonts` in
# `client/gpui/attributions/src/collect.rs`), which ships as `fonts/noto-color-emoji/`.
EMOJI_PACKAGE = "Noto Color Emoji"
FLATPAK_MANIFEST = HERE / f"{FLATPAK_ID}.yml"
BRANCHES = ("stable", "beta")

DESCRIPTION = "Text, voice, and video chat for communities"
MAINTAINER = "The Aspen contributors <https://github.com/aspen-chat/aspen-chat-server/issues>"
HOMEPAGE = "https://github.com/aspen-chat/aspen-chat-server"


def run(command: list, **kwargs) -> subprocess.CompletedProcess:
    print("$ " + " ".join(str(part) for part in command), flush=True)
    return subprocess.run([str(part) for part in command], check=True, **kwargs)


def version() -> str:
    """The client's version, which `about::VERSION` reads too, as the `.deb` and `.rpm` spell it:
    a prerelease's hyphen becomes a tilde, which both order before the release."""
    return json.loads((CLIENT / "package.json").read_text())["version"].replace("-", "~")


def linux_helpers() -> list[dict]:
    return [
        helper
        for helper in json.loads(HELPERS.read_text())["helpers"]
        if "linux" in helper["systems"]
    ]


def build_date() -> datetime.date:
    """The day the build is of: `SOURCE_DATE_EPOCH`'s, so a rebuild says the same, or today."""
    epoch = os.environ.get("SOURCE_DATE_EPOCH")
    if epoch is not None:
        return datetime.datetime.fromtimestamp(int(epoch), datetime.UTC).date()
    return datetime.date.today()


# --- in the image -----------------------------------------------------------------------------


def image() -> None:
    toolchain = tomllib.loads((WORKSPACE / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    run(["docker", "build", "--build-arg", f"RUST_TOOLCHAIN={toolchain}", "-t", IMAGE, HERE])


def webrtc_dir() -> Path:
    named = os.environ.get("ASPEN_WEBRTC_DIR")
    directory = Path(named) if named else REPOSITORY / "target/webrtc/linux-x64"
    if not (directory / "build.json").is_file():
        sys.exit(
            f"no WebRTC library at {directory}: build it with `scripts/webrtc_build.py build "
            "--platform linux`, or name it with ASPEN_WEBRTC_DIR; a package without calls is not made"
        )
    return directory.resolve()


def build_commit() -> dict[str, str]:
    """What the build says it is of (`aspen_attributions::build_info`), read here, since the
    checkout's git directory may lie outside what the image is given (a worktree's does)."""
    known = {
        name: os.environ[name]
        for name in ("ASPEN_BUILD_COMMIT", "ASPEN_BUILD_MODIFIED")
        if name in os.environ
    }
    if "ASPEN_BUILD_COMMIT" not in known:
        commit = subprocess.run(
            ["git", "rev-parse", "HEAD"], cwd=REPOSITORY, capture_output=True, text=True, check=True
        ).stdout.strip()
        known["ASPEN_BUILD_COMMIT"] = commit
    if "ASPEN_BUILD_MODIFIED" not in known:
        status = subprocess.run(
            ["git", "status", "--porcelain", "--untracked-files=no"],
            cwd=REPOSITORY,
            capture_output=True,
            text=True,
            check=True,
        ).stdout
        known["ASPEN_BUILD_MODIFIED"] = "true" if status.strip() else "false"
    return known


def as_this_user() -> list[str]:
    """The `docker run` options that make what the container writes this user's. Rootless Docker
    maps the container's root to this user and every other id to one of theirs, so there it runs
    as root; a system daemon maps ids as they are, so there it runs as this user's ids."""
    security = subprocess.run(
        ["docker", "info", "--format", "{{json .SecurityOptions}}"],
        check=True, capture_output=True, text=True,
    ).stdout
    for option in json.loads(security):
        fields = dict(field.split("=", 1) for field in option.split(","))
        if fields.get("name") == "rootless":
            return []
    return ["--user", f"{os.getuid()}:{os.getgid()}"]


def in_image(script: Path, arguments: list, out: Path, building: bool = False) -> None:
    """Runs `script` (this or `check.py`) with `arguments` in the image, as this user, with the
    checkout, Cargo's home, CEF, and `out` at the paths they have here, and for `building` the
    WebRTC library and the commit the build is of."""
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    cef = os.environ.get("CEF_PATH")
    if not cef:
        sys.exit("CEF_PATH names no directory for CEF's binary distribution")
    cef_path = Path(cef).resolve()
    cef_path.mkdir(parents=True, exist_ok=True)
    out.mkdir(parents=True, exist_ok=True)
    TARGET.mkdir(parents=True, exist_ok=True)
    home = TARGET / "home"
    home.mkdir(exist_ok=True)
    mounts = {REPOSITORY, cargo_home / "registry", cargo_home / "git", cef_path, out, TARGET}
    environment = {
        "CARGO_HOME": cargo_home,
        "CARGO_TARGET_DIR": TARGET,
        "CEF_PATH": cef_path,
        "HOME": home,
    }
    if jobs := os.environ.get("CARGO_BUILD_JOBS"):
        environment["CARGO_BUILD_JOBS"] = jobs
    read_only = set()
    if building:
        webrtc = webrtc_dir()
        read_only.add(webrtc)
        environment |= {"ASPEN_WEBRTC_DIR": webrtc, "ASPEN_WEBRTC_REQUIRED": "1", **build_commit()}
    for directory in (cargo_home / "registry", cargo_home / "git"):
        directory.mkdir(parents=True, exist_ok=True)
    command = ["docker", "run", "--rm", "--name", f"gpui-packaging-{os.getpid()}"]
    command += [*as_this_user(), "--workdir", WORKSPACE]
    for path in sorted(mounts):
        command += ["--volume", f"{path}:{path}"]
    for path in sorted(read_only):
        command += ["--volume", f"{path}:{path}:ro"]
    for name, value in environment.items():
        command += ["--env", f"{name}={value}"]
    command += [IMAGE, "python3", script, "--out", out, "--inside", *arguments]
    run(command)


def cargo_build(manifest: Path, packages: list[str], binaries: list[str]) -> dict[str, Path]:
    """Builds `binaries` of `packages` of the workspace at `manifest`, release, and answers where
    cargo wrote each."""
    command = ["cargo", "build", "--release", "--locked", "--manifest-path", manifest]
    command += ["--message-format", "json-render-diagnostics"]
    for package in packages:
        command += ["--package", package]
    for binary in binaries:
        command += ["--bin", binary]
    built = run(command, stdout=subprocess.PIPE, text=True)
    found = {}
    for line in built.stdout.splitlines():
        message = json.loads(line)
        if message.get("reason") == "compiler-artifact" and message.get("executable"):
            name = message["target"]["name"]
            if name in binaries:
                found[name] = Path(message["executable"])
    missing = set(binaries) - found.keys()
    if missing:
        sys.exit(f"cargo built no {', '.join(sorted(missing))}")
    return found


def attributions(executable: Path) -> dict:
    """What the built app attributes (`--attributions`)."""
    listed = subprocess.run([executable, "--attributions"], capture_output=True, check=True)
    return json.loads(listed.stdout)


def copy_fonts(listed: dict, fonts: Path) -> None:
    """The fallback faces the app attributes, in the layout `fonts::bundled` reads beside the
    executable: each Fontsource package's stylesheets, WOFF2 files, manifest, and licence, and the
    emoji build. What is shipped is what the build lists, so the two cannot differ."""
    app = next(part for part in listed["parts"] if part["kind"] == "app")
    names = [package["name"] for package in app["packages"]]
    fontsource = [name for name in names if name.startswith("@fontsource")]
    if not fontsource or EMOJI_PACKAGE not in names:
        sys.exit("the build attributes no fallback faces; is it a Linux build?")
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


def build(out: Path) -> None:
    """The release build, laid out in `<out>/aspen-gpui/` as the packages install it."""
    gpui_helpers = [h for h in linux_helpers() if (REPOSITORY / h["workspace"]).resolve() == WORKSPACE]
    other_helpers = [h for h in linux_helpers() if h not in gpui_helpers]
    built = cargo_build(
        WORKSPACE / "Cargo.toml",
        ["aspen-desktop", *(h["package"] for h in gpui_helpers)],
        [EXECUTABLE, *(h["executable"] for h in gpui_helpers)],
    )
    for helper in other_helpers:
        built |= cargo_build(
            REPOSITORY / helper["workspace"] / "Cargo.toml", [helper["package"]], [helper["executable"]]
        )
    layout = out / NAME
    shutil.rmtree(layout, ignore_errors=True)
    layout.mkdir(parents=True)
    shutil.copy2(built[EXECUTABLE], layout / NAME)
    for helper in linux_helpers():
        shutil.copy2(built[helper["executable"]], layout / helper["executable"])
    # The `cef` crate's build leaves CEF's files beside every binary it builds.
    cef = built[BROWSER].parent
    for file in CEF_FILES:
        shutil.copy2(cef / file, layout / file)
    for directory in CEF_DIRECTORIES:
        shutil.copytree(cef / directory, layout / directory)
    shutil.copy2(cef / CEF_NOTICES, layout / CHROMIUM_NOTICES)
    shutil.copy2(REPOSITORY / "LICENSE", layout / "LICENSE")
    # CEF's binary distribution keeps libcef.so's debug information (over a gigabyte of it), and
    # the release profile keeps the binaries' symbols; the packages ship neither, as Debian's
    # dh_strip leaves a package.
    run(["strip", "--strip-unneeded", "--remove-section=.comment", "--remove-section=.note",
         *elf_files(layout)])
    copy_fonts(attributions(layout / NAME), layout / "fonts")
    print(f"laid out in {layout}")


# --- what the packages hold beside the app ----------------------------------------------------


def desktop_entry(exec_path: str, icon: str) -> str:
    """The Electron app's desktop entry with this app's name, executable, and icon."""
    parser = configparser.ConfigParser(interpolation=None, strict=True)
    parser.optionxform = str
    parser.read_string(ELECTRON_DESKTOP_ENTRY.read_text())
    if parser.sections() != ["Desktop Entry"]:
        sys.exit(f"{ELECTRON_DESKTOP_ENTRY} holds more than its one group")
    entry = parser["Desktop Entry"]
    entry["Name"] = TITLE
    entry["Exec"] = f"{exec_path} %U"
    entry["Icon"] = icon
    entry["StartupWMClass"] = icon
    written = io.StringIO()
    parser.write(written, space_around_delimiters=False)
    return written.getvalue().rstrip("\n") + "\n"


def metainfo(launchable: str) -> bytes:
    """The Electron app's AppStream metadata as this app's, with the release being built."""
    text = (
        ELECTRON_METAINFO.read_text()
        .replace("@VERSION@", version())
        .replace("@DATE@", build_date().isoformat())
    )
    root = ElementTree.fromstring(text)
    for tag, value in (("id", FLATPAK_ID), ("name", TITLE), ("launchable", launchable)):
        element = root.find(tag)
        if element is None:
            sys.exit(f"{ELECTRON_METAINFO} has no <{tag}>")
        element.text = value
    ElementTree.indent(root)
    return b'<?xml version="1.0" encoding="UTF-8"?>\n' + ElementTree.tostring(root, encoding="utf-8") + b"\n"


def install_icons(share: Path, name: str) -> None:
    for size in ICON_SIZES:
        directory = share / f"icons/hicolor/{size}x{size}/apps"
        directory.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ICONS / f"{size}x{size}.png", directory / f"{name}.png")
    scalable = share / "icons/hicolor/scalable/apps"
    scalable.mkdir(parents=True, exist_ok=True)
    shutil.copy2(SVG_ICON, scalable / f"{name}.svg")


# Chromium's sandbox needs unprivileged user namespaces, or `chrome-sandbox` set-uid root where the
# kernel has none, and on Ubuntu 23.10 and later, whose AppArmor keeps them from programs without
# a profile allowing them, a profile for the browser helper. The scripts do what electron-builder's
# Linux packages do for the Electron app (`templates/linux/after-install.tpl` and
# `after-remove.tpl` in app-builder-lib), for the helper, which is the process Chromium runs in.
APPARMOR_PROFILE = f"""abi <abi/4.0>,
include <tunables/global>

profile {NAME}-browser {PREFIX}/{BROWSER} flags=(unconfined) {{
  userns,

  # Site-specific additions and overrides. See local/README for details.
  include if exists <local/{NAME}-browser>
}}
"""

AFTER_INSTALL = f"""#!/bin/sh
set -e

# Chromium's sandbox: chrome-sandbox set-uid root only where the kernel makes no user namespaces.
if [ -L /proc/self/ns/user ] && unshare --user true 2>/dev/null; then
    chmod 0755 '{PREFIX}/chrome-sandbox' || true
else
    chmod 4755 '{PREFIX}/chrome-sandbox' || true
fi

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications || true
fi

# The browser helper's AppArmor profile, where AppArmor is on and reads profiles of ABI 4.0
# (Ubuntu 24.04 and later); older releases let the helper make user namespaces without one.
if apparmor_status --enabled >/dev/null 2>&1; then
    if apparmor_parser --skip-kernel-load --debug '{PREFIX}/apparmor-profile' >/dev/null 2>&1; then
        cp -f '{PREFIX}/apparmor-profile' '/etc/apparmor.d/{NAME}-browser'
        # Loading a profile means nothing in a chroot, where images for other machines are made.
        if ! {{ [ -x /usr/bin/ischroot ] && /usr/bin/ischroot; }} && command -v apparmor_parser >/dev/null 2>&1; then
            apparmor_parser --replace --write-cache --skip-read-cache '/etc/apparmor.d/{NAME}-browser' || true
        fi
    fi
fi
"""

# Run on removal alone: an upgrade keeps the profile the new version's install script replaces.
AFTER_REMOVE = f"""#!/bin/sh
set -e

if [ -f '/etc/apparmor.d/{NAME}-browser' ]; then
    if apparmor_status --enabled >/dev/null 2>&1 \\
        && ! {{ [ -x /usr/bin/ischroot ] && /usr/bin/ischroot; }} \\
        && command -v apparmor_parser >/dev/null 2>&1; then
        apparmor_parser --remove '/etc/apparmor.d/{NAME}-browser' || true
    fi
    rm -f '/etc/apparmor.d/{NAME}-browser'
fi
"""


def installed_tree(out: Path, root: Path) -> None:
    """What the `.deb` and `.rpm` install, under `root`."""
    shutil.rmtree(root, ignore_errors=True)
    shutil.copytree(out / NAME, root / PREFIX.lstrip("/"), symlinks=True)
    (root / PREFIX.lstrip("/") / "apparmor-profile").write_text(APPARMOR_PROFILE)
    (root / "usr/bin").mkdir(parents=True)
    (root / "usr/bin" / NAME).symlink_to(f"{PREFIX}/{NAME}")
    share = root / "usr/share"
    (share / "applications").mkdir(parents=True)
    (share / "applications" / f"{NAME}.desktop").write_text(desktop_entry(f"{PREFIX}/{NAME}", NAME))
    (share / "metainfo").mkdir()
    (share / "metainfo" / f"{FLATPAK_ID}.metainfo.xml").write_bytes(metainfo(f"{NAME}.desktop"))
    install_icons(share, NAME)
    # Packaging sets the sandbox's mode as it installs; it ships as any executable does.
    for path in root.rglob("*"):
        if path.is_symlink():
            continue
        mode = path.stat().st_mode
        executable = path.is_dir() or mode & stat.S_IXUSR
        path.chmod(0o755 if executable else 0o644)


def elf_files(root: Path) -> list[Path]:
    found = []
    for path in sorted(root.rglob("*")):
        if path.is_file() and not path.is_symlink():
            with path.open("rb") as file:
                if file.read(4) == b"\x7fELF":
                    found.append(path)
    return found


# --- the .deb ---------------------------------------------------------------------------------


def deb(out: Path) -> None:
    work = out / "deb"
    shutil.rmtree(work, ignore_errors=True)
    # dpkg-shlibdeps reads a source package's `debian/control` and takes the libraries of a
    # package built from it, in `debian/<package>/` (found by its `DEBIAN/`), for that package's
    # own.
    root = work / "debian" / NAME
    installed_tree(out, root)
    control = root / "DEBIAN"
    control.mkdir()
    (work / "debian/control").write_text(
        f"Source: {NAME}\nMaintainer: {MAINTAINER}\n\nPackage: {NAME}\nArchitecture: amd64\n"
        f"Description: {DESCRIPTION}\n"
    )
    shlibs = run(
        [
            "dpkg-shlibdeps",
            "-O",
            f"-l{root / PREFIX.lstrip('/')}",
            *(f"-e{path}" for path in elf_files(root)),
        ],
        cwd=work,
        stdout=subprocess.PIPE,
        text=True,
    ).stdout
    depends = next(
        (line.split("=", 1)[1] for line in shlibs.splitlines() if line.startswith("shlibs:Depends=")), ""
    )
    if not depends:
        sys.exit("dpkg-shlibdeps found nothing the app depends on")
    doc = root / "usr/share/doc" / NAME
    doc.mkdir(parents=True)
    shutil.copy2(REPOSITORY / "LICENSE", doc / "copyright")
    size = sum(path.stat().st_size for path in root.rglob("*") if path.is_file() and not path.is_symlink())
    (control / "control").write_text(
        f"Package: {NAME}\nVersion: {version()}\nArchitecture: amd64\nMaintainer: {MAINTAINER}\n"
        f"Installed-Size: {(size + 1023) // 1024}\nDepends: {depends}\nSection: net\n"
        f"Priority: optional\nHomepage: {HOMEPAGE}\nDescription: {DESCRIPTION}\n"
        f" {TITLE}, the GPUI build of Aspen's desktop app: free and open source chat for\n"
        " communities, which anyone may host.\n"
    )
    (control / "postinst").write_text(AFTER_INSTALL)
    (control / "postrm").write_text(
        AFTER_REMOVE.replace("set -e\n", 'set -e\n\n[ "$1" = remove ] || [ "$1" = purge ] || exit 0\n', 1)
    )
    for script in ("postinst", "postrm"):
        (control / script).chmod(0o755)
    package = out / f"{NAME}_{version()}_amd64.deb"
    run(["fakeroot", "dpkg-deb", "--build", "-Zxz", root, package])
    print(f"the .deb is {package}")


# --- the .rpm ---------------------------------------------------------------------------------


def rpm(out: Path) -> None:
    work = out / "rpm"
    shutil.rmtree(work, ignore_errors=True)
    root = work / "root"
    installed_tree(out, root)
    shipped = "|".join(library.replace(".", r"\.") for library in SHIPPED_LIBRARIES)
    # The app's directory whole, and each file it adds elsewhere, never the directories it shares.
    files = "\n".join(
        [PREFIX]
        + sorted(
            f"/{path.relative_to(root)}"
            for path in (root / "usr").rglob("*")
            if path.is_symlink() or path.is_file()
        )
    )
    spec = f"""Name: {NAME}
Version: {version()}
Release: 1
Summary: {DESCRIPTION}
License: MPL-2.0
URL: {HOMEPAGE}
# Each file is installed as the release build made it, and the libraries the package carries
# provide nothing to other packages and are required from none.
%global __os_install_post %{{nil}}
%global debug_package %{{nil}}
%global _build_id_links none
%global __provides_exclude_from ^{PREFIX}/.*$
%global __requires_exclude ^({shipped})(\\(.*\\))?$

%description
{TITLE}, the GPUI build of Aspen's desktop app: free and open source chat for communities,
which anyone may host.

%install
cp -a {root}/. %{{buildroot}}/

%post
{AFTER_INSTALL.split(chr(10), 1)[1]}
%postun
[ "$1" -eq 0 ] || exit 0
{AFTER_REMOVE.split(chr(10), 1)[1]}
%files
{files}
"""
    (work / f"{NAME}.spec").write_text(spec)
    run(
        [
            "rpmbuild",
            "-bb",
            "--target",
            "x86_64",
            "--define",
            f"_topdir {work / 'top'}",
            "--define",
            f"_rpmdir {out}",
            "--define",
            "_build_name_fmt %%{NAME}-%%{VERSION}-%%{RELEASE}.%%{ARCH}.rpm",
            work / f"{NAME}.spec",
        ]
    )
    print(f"the .rpm is {out / f'{NAME}-{version()}-1.x86_64.rpm'}")


# --- the Flatpak ------------------------------------------------------------------------------


def flatpak(out: Path, branch: str) -> None:
    """The Flatpak, from the same layout: the manifest is copied beside what it installs, which
    its sources name by their paths there."""
    work = out / "flatpak"
    shutil.rmtree(work / "sources", ignore_errors=True)
    sources = work / "sources"
    sources.mkdir(parents=True)
    shutil.copytree(out / NAME, sources / NAME, symlinks=True)
    shutil.copy2(FLATPAK_MANIFEST, sources / FLATPAK_MANIFEST.name)
    for script in ("aspen-gpui.sh", "aspen-browser.sh"):
        shutil.copy2(HERE / "flatpak" / script, sources / script)
    (sources / f"{FLATPAK_ID}.desktop").write_text(desktop_entry(NAME, FLATPAK_ID))
    (sources / f"{FLATPAK_ID}.metainfo.xml").write_bytes(metainfo(f"{FLATPAK_ID}.desktop"))
    icons = sources / "share"
    install_icons(icons, FLATPAK_ID)
    builder = (
        ["flatpak-builder"]
        if shutil.which("flatpak-builder")
        else ["flatpak", "run", "org.flatpak.Builder"]
    )
    key = os.environ.get("ASPEN_FLATPAK_GPG_KEY")
    homedir = os.environ.get("ASPEN_FLATPAK_GPG_HOMEDIR")
    signing = [] if key is None else [f"--gpg-sign={key}", *([f"--gpg-homedir={homedir}"] if homedir else [])]
    repo = work / "repo"
    shutil.rmtree(repo, ignore_errors=True)
    run(
        [
            *builder,
            "--force-clean",
            f"--state-dir={work / 'state'}",
            f"--repo={repo}",
            f"--default-branch={branch}",
            *signing,
            work / "build",
            sources / FLATPAK_MANIFEST.name,
        ]
    )
    # flatpak-builder builds on whatever base app is installed and records which; the one pinned
    # is the one whose zypak the attributions name.
    pinned = json.loads(SOURCES.read_text())["flatpak"]["version"]
    built = json.loads((work / "build/files/manifest.json").read_text())
    if built.get("base-commit") != pinned:
        base = f"{built.get('base')}//{built.get('base-version')}"
        sys.exit(
            f"this was built on {base} at {built.get('base-commit')}, not at {pinned}, which "
            f"{SOURCES.relative_to(REPOSITORY)} pins: install the pinned commit "
            f"(flatpak update --commit={pinned} {base})"
        )
    bundle = work / f"Aspen-GPUI-{version()}.flatpak"
    run(["flatpak", "build-bundle", f"--runtime-repo={RUNTIME_REPO}", *signing, repo, bundle, FLATPAK_ID, branch])
    print(f"the repository is {repo}\nthe bundle is {bundle}")


STEPS = ("image", "build", "deb", "rpm", "flatpak")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT)
    parser.add_argument("--branch", choices=BRANCHES, default="stable")
    # What runs in the image, as `in_image` starts it.
    parser.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("steps", nargs="*", metavar="STEP", help=", ".join(STEPS))
    args = parser.parse_args()
    unknown = [step for step in args.steps if step not in STEPS]
    if unknown:
        parser.error(f"no step named {', '.join(unknown)}; the steps are {', '.join(STEPS)}")
    out = args.out.resolve()
    steps = args.steps or list(STEPS)
    if args.inside:
        for step in steps:
            {"build": build, "deb": deb, "rpm": rpm}[step](out)
        return
    if sys.platform != "linux":
        sys.exit("the Linux packages are built on Linux")
    for step in STEPS:
        if step not in steps:
            continue
        if step == "image":
            image()
        elif step == "build":
            in_image(Path(__file__).resolve(), ["build"], out, building=True)
        elif step in ("deb", "rpm"):
            in_image(Path(__file__).resolve(), [step], out)
        else:
            flatpak(out, args.branch)


if __name__ == "__main__":
    main()
